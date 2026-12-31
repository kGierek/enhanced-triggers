//! Detection of the player's footsteps, for haptics/feet.rs. The title provides haptics for a jump and a landing, but
//! not for walking or running (observed over 45 minutes of its mixer output). The positions of the player's feet are
//! therefore tracked per frame from the script, and each footfall is reported.
//!
//! A foot counts as down once it rests on the ground after being lifted and moved. Where the contact can be predicted
//! from the deceleration and the fall speed of the foot, it is reported slightly in advance: at 30 frames per second it
//! would otherwise be felt too late.
//!
//! Stairs are detected from the height difference between consecutive footfalls.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use crate::ammo::PLAYER_PED_ID;
use crate::cardio::Machine;
use crate::footing::{Frame, Moments};
use crate::ground::Footing;
use crate::haptics::body::Stride;
use crate::haptics::feet::{Gait, JOG, SNEAK, SPRINT, Stair, Step, WADES, WALK, Wade};
use crate::vh::Api;

type Place = [f32; 3];

/// Speed of the player over the ground (m/s, `f32` bits); 0 while it is not measured.
static PACE: AtomicU32 = AtomicU32::new(0);

pub(crate) fn pace() -> f32 {
    f32::from_bits(PACE.load(Relaxed))
}

#[cfg(test)]
pub(crate) fn as_if_at(pace: f32) {
    PACE.store(pace.to_bits(), Relaxed);
}

/// Heavy steps of a player who has left a moving vehicle or a parachute and stays on their feet: minimum speed at the
/// first contact (m/s), speed below which the steps are normal again (m/s), and maximum duration (s).
const CARRIED: f32 = 4.0;
const SLOWED: f32 = 2.5;
const AFTER: f64 = 2.5;
/// Speeds (m/s) of the weakest and of the strongest first contact, and of the weakest and of the strongest step after
/// it. The latter also decreases with the time since the exit, down to the weakest one after [`AFTER`].
const LANDS: [f32; 2] = [CARRIED, 15.0];
const RUNS: [f32; 2] = [SLOWED, 8.0];

/// Detects these steps.
struct Momentum {
    /// The player is in a vehicle or under a parachute, or was until the previous frame.
    carried: bool,
    /// Time at which that ended (s), the highest speed of the player since then (m/s), and whether they have touched
    /// the ground.
    since: Option<f64>,
    fastest: f32,
    landed: bool,
}

impl Momentum {
    const NEW: Self = Self { carried: false, since: None, fastest: 0.0, landed: false };

    /// Called each frame on foot. `carried`: under a parachute; `speed`: horizontal speed of the player relative to the
    /// ground (m/s).
    fn step(&mut self, now: f64, carried: bool, speed: f32) {
        if std::mem::replace(&mut self.carried, carried) && !carried {
            (self.since, self.fastest, self.landed) = (Some(now), 0.0, false);
        }
        self.fastest = self.fastest.max(speed);
    }

    /// Evaluates a footfall at this speed. Returns whether it is the first contact, and its severity (0 to 1). None: a
    /// normal step.
    fn lands(&mut self, now: f64, speed: f32) -> Option<(bool, f32)> {
        let ago = now - self.since?;
        if ago > AFTER || speed < if self.landed { SLOWED } else { CARRIED } {
            self.since = None;
            return None;
        }
        let part = |speed: f32, [least, most]: [f32; 2]| ((speed - least) / (most - least)).clamp(0.0, 1.0);
        let first = !std::mem::replace(&mut self.landed, true);
        Some((first, if first { part(self.fastest, LANDS) } else { part(speed, RUNS).min(1.0 - (ago / AFTER) as f32) }))
    }
}

/// Difference between two positions or two velocities.
fn less(a: Place, b: Place) -> Place {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Horizontal speed.
fn along(v: Place) -> f32 {
    v[0].hypot(v[1])
}

/// Reason why a footfall is not reported.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum Why {
    /// The foot barely moved: the player shifts weight from one leg to the other.
    Small,
    /// The same foot has just come down.
    Soon,
    /// The foot stopped far above the ground.
    High,
    /// Player state as reported by the title: see [`ASKED`].
    Ragdoll,
    Falls,
    Air,
    Jumps,
    Climbs,
    Vaults,
    Fights,
    Swims,
    /// The camera is not controlled by the player: a scene without haptics.
    Scene,
    Parachute,
    Exercise,
}
const WHYS: usize = Why::Exercise as usize + 1;
const NAMES: [&str; WHYS] = [
    "small", "too soon", "too high", "ragdoll", "falling", "in the air", "jumping", "climbing", "vaulting", "fighting", "swimming", "a scene", "parachute", "exercise",
];

/// Minimum time over which a speed is measured (s): over a shorter time, a small tremor of a foot has too much
/// influence.
const SPAN: f32 = 0.016;
/// Number of frames kept: sufficient for twice [`SPAN`] at 240 frames per second.
const PAST: usize = 16;
/// Minimum time between two contacts of the same foot, and between a contact and the next lift (s).
const AGAIN: f32 = 0.15;
const RESTS: f32 = 0.08;
/// Minimum distance (m) and minimum peak speed (m/s) of the movement of a foot before a step.
const FAR: f32 = 0.12;
const FAST: f32 = 0.6;
/// Height above the usual height of a contact (m) from which a foot is not on the ground: more than the height of a
/// stair.
const HIGH: f32 = 0.38;
/// A frame longer than this (s) gives no usable information about the movement of the feet.
const LONG: f32 = 0.15;
/// Speed increase between two frames (m/s) and distance moved in between (m) that indicate a player teleport.
const TAKEN: f32 = 20.0;
const TAKEN_BY: f32 = 0.3;
/// The player is on another surface (boat, lift) if it moves this much faster (m/s) for this long (s).
const OTHER: f32 = 1.0;
const SURE: f32 = 0.25;

/// One frame: time, positions of body centre and feet, and their velocities between this and an earlier frame.
#[derive(Clone, Copy)]
struct Look {
    at: f64,
    body: Place,
    feet: [Place; 2],
    /// Middle of the period over which the velocities were measured.
    then: f64,
    pace: Place,
    paces: [Place; 2],
}

/// State of one foot.
#[derive(Clone, Copy)]
struct Foot {
    down: bool,
    /// Start of the current phase, down or up.
    since: f64,
    /// Time of the last contact, reported or not.
    landed: f64,
    /// Since the foot was lifted: distance covered over the ground, and peak speed.
    gone: [f32; 2],
    top: f32,
    /// Recent peak of the fall speed.
    fall: f32,
    /// Foot height relative to the body centre when the foot is down (NAN: not known yet), and its recent minimum.
    stood: f32,
    low: f32,
    /// Velocity of the ground if the foot is standing on it, and since when that has been constant.
    ground: Place,
    steady: f64,
}

impl Foot {
    const NEW: Self = Self { down: true, since: 0.0, landed: -1.0, gone: [0.0; 2], top: 0.0, fall: 0.0, stood: f32::NAN, low: f32::NAN, ground: [0.0; 3], steady: 0.0 };
}

/// A foot that touches the ground in `after` seconds.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Lands {
    pub after: f32,
    /// Movement speed of the player and fall speed of the foot (m/s).
    pub pace: f32,
    pub fall: f32,
}

fn size(v: Place) -> f32 {
    v[0].hypot(v[1]).hypot(v[2])
}

/// Determines which frame the positions belong to. The title reports the duration of the current frame, while
/// the positions may still be those of the previous one; all motion would then appear to jitter wherever two
/// frames differ in duration. The frame with which the body centre moves most smoothly is therefore selected.
struct Late {
    /// Durations of this and the preceding frames, the player's speed based on each, and the jitter of that speed.
    took: [f32; 3],
    pace: [f32; 3],
    jerks: [f32; 3],
    is: usize,
}

impl Late {
    const NEW: Self = Self { took: [0.0; 3], pace: [0.0; 3], jerks: [0.0; 3], is: 0 };

    /// Returns the time in which the positions moved by `far`.
    fn step(&mut self, dt: f32, far: f32) -> f32 {
        self.took = [dt, self.took[0], self.took[1]];
        if self.took[2] == 0.0 {
            return dt;
        }
        let pace = self.took.map(|t| far / t);
        for i in 0..3 {
            self.jerks[i] = self.jerks[i] * 0.98 + (pace[i] - self.pace[i]).abs().min(5.0);
        }
        self.pace = pace;
        let best = (0..3).fold(self.is, |best, i| if self.jerks[i] < 0.7 * self.jerks[best] { i } else { best });
        if self.jerks[self.is] > 1.0 {
            self.is = best;
        }
        self.took[self.is]
    }
}

/// The player's feet over the last frames. Independent of the game: positions are the input, steps the output.
pub(crate) struct Feet {
    now: f64,
    past: [Option<Look>; PAST],
    n: usize,
    late: Late,
    feet: [Foot; 2],
    /// Velocity of the ground under the player, and the player's speed relative to it.
    ground: Place,
    pace: f32,
}

impl Feet {
    pub(crate) const NEW: Self = Self { now: 0.0, past: [None; PAST], n: 0, late: Late::NEW, feet: [Foot::NEW; 2], ground: [0.0; 3], pace: 0.0 };

    /// The latest frame that is at least `span` old, otherwise the oldest one.
    fn before(&self, span: f32) -> Option<&Look> {
        let looks = || (1..=PAST.min(self.n)).filter_map(|i| self.past[(self.n - i) % PAST].as_ref());
        looks().find(|l| self.now - l.at >= f64::from(span) - 1e-4).or_else(|| looks().last())
    }

    /// Discards the history: both feet count as down.
    fn forget(&mut self) {
        (self.past, self.n) = ([None; PAST], 0);
        self.stand();
    }

    fn stand(&mut self) {
        for foot in &mut self.feet {
            (foot.down, foot.since, foot.gone, foot.top, foot.steady) = (true, self.now, [0.0; 2], 0.0, self.now);
        }
    }

    /// The footfalls of one frame, for cardio.rs. Arguments as for [`Self::step`].
    pub(crate) fn lands(&mut self, dt: f32, body: Place, feet: [Place; 2]) -> [Option<Lands>; 2] {
        self.step(dt, body, feet, true).map(|came| came.and_then(Result::ok))
    }

    /// Processes one frame of `dt` seconds of game time and returns the result for each foot. `known`: whether the
    /// position of the left foot is available.
    fn step(&mut self, dt: f32, body: Place, feet: [Place; 2], known: bool) -> [Option<Result<Lands, Why>>; 2] {
        let last = self.before(0.0).copied();
        let dt = self.late.step(dt, last.map_or(0.0, |l| size(less(body, l.body))));
        self.now += f64::from(dt);
        let all_there = |p: &Place| p.iter().all(|x| x.is_finite());
        if !all_there(&body) || !feet.iter().all(all_there) {
            self.forget();
            return [None; 2];
        }
        // The first frame has no speed yet: that of a player who has just left a fast vehicle is no teleport.
        let jumped = self.n > 1 && last.is_some_and(|l| {
            let by = less(body, l.body);
            size(by) > TAKEN_BY && size(less(by.map(|x| x / dt), l.pace)) > TAKEN
        });
        if dt > LONG || jumped {
            self.forget();
        }
        let Some(&was) = self.before(SPAN) else {
            self.keep(Look { at: self.now, body, feet, then: self.now, pace: [0.0; 3], paces: [[0.0; 3]; 2] });
            return [None; 2];
        };
        let span = (self.now - was.at) as f32;
        let by = |a, b| less(a, b).map(|x| x / span);
        let look = Look { at: self.now, body, feet, then: self.now - f64::from(span) / 2.0, pace: by(body, was.body), paces: [0, 1].map(|i| by(feet[i], was.feet[i])) };
        let one_before = self.n < 2;
        self.keep(look);
        self.stand_on(&look, known);
        let pace = along(less(look.pace, self.ground));
        self.pace += (pace - self.pace) * (dt / 0.08).min(1.0);
        if one_before {
            return [None; 2];
        }
        [0, 1].map(|i| if i == 0 && !known { None } else { self.foot(i, dt, &look, &was) })
    }

    fn keep(&mut self, look: Look) {
        self.past[self.n % PAST] = Some(look);
        self.n += 1;
    }

    /// Velocity of the ground the player stands on. It is derived from the lower foot if that foot keeps its
    /// velocity for a while: on a boat's deck both feet do when standing, one after the other when walking.
    fn stand_on(&mut self, look: &Look, known: bool) {
        let highs = look.feet.map(|f| f[2] - look.body[2]);
        for i in 0..2 {
            let pace = look.paces[i];
            let foot = &mut self.feet[i];
            let off = size(less(pace, foot.ground));
            let lower = !known || highs[i] <= highs[1 - i] + 0.03;
            if off > 0.35 || !lower {
                (foot.ground, foot.steady) = (pace, self.now);
                continue;
            }
            let for_ = (self.now - foot.steady) as f32;
            foot.ground = [0, 1, 2].map(|x| foot.ground[x] + (pace[x] - foot.ground[x]) * 0.1);
            let (ground, other) = (foot.ground, size(less(foot.ground, self.ground)) > OTHER);
            if i == 0 && !known {
                continue;
            }
            if other && for_ >= SURE {
                self.ground = ground;
                // The previous movement of the feet was relative to another surface.
                self.stand();
                return;
            } else if !other && for_ >= 0.12 {
                self.ground = ground;
            }
        }
    }

    fn foot(&mut self, i: usize, dt: f32, look: &Look, was: &Look) -> Option<Result<Lands, Why>> {
        let (now, pace) = (self.now, self.pace);
        let over = less(look.paces[i], self.ground);
        let speed = along(over);
        let high = look.feet[i][2] - look.body[2];
        // Vertical motion relative to the player's body: on stairs the body itself rises while walking.
        let falls = look.pace[2] - look.paces[i][2];
        let foot = &mut self.feet[i];
        foot.fall = if falls > foot.fall { falls } else { foot.fall * (1.0 - dt / 0.06).max(0.0) };
        foot.low = if foot.low.is_nan() || high < foot.low { high } else { foot.low + (high - foot.low) * (dt / 2.0).min(1.0) };
        if foot.down {
            let for_ = (now - foot.since) as f32;
            // Height of the standing foot, measured shortly after the contact.
            if for_ >= 0.03 && for_ < 0.10 && speed < 0.5 * pace.max(FAST) {
                foot.stood = if foot.stood.is_nan() { high } else { foot.stood + (high - foot.stood) * 0.4 };
            }
            if for_ < RESTS || speed < (0.55 * pace).max(0.4) {
                return None;
            }
            (foot.down, foot.since, foot.gone, foot.top) = (false, now, [0.0; 2], 0.0);
        }
        foot.gone = [0, 1].map(|x| foot.gone[x] + over[x] * dt);
        foot.top = foot.top.max(speed);
        let far = foot.gone[0].hypot(foot.gone[1]);
        // The foot rests: its horizontal and its vertical speed are below the limit.
        let rest = (0.35 * pace).clamp(0.30, 1.2);
        let rests = speed.hypot(over[2]) < rest;
        // Or it will rest before the next frame: its deceleration, and the time until it rests.
        let slower = less(was.paces[i], self.ground);
        let slows = (along(slower) - speed) / ((look.then - was.then) as f32).max(1e-3);
        let since = (now - look.then) as f32;
        let stops = if slows > 1.0 { (speed - rest) / slows - since } else { f32::MAX };
        // Time until it reaches the height at which it stands, at the current fall speed.
        let floor = if foot.stood.is_nan() { foot.low } else { foot.stood };
        let touches = if falls > 0.4 { (high - floor) / falls } else { f32::MAX };
        // The foot no longer moves forward. When the player turns on the spot, only its deceleration indicates this.
        let there = pace > FAST && speed < 1.5 * pace && slows > 0.0;
        let ahead = dt.max(0.012);
        let near = high - floor < 0.10 + 0.05 * pace.min(4.0);
        let after = if rests {
            0.0
        } else if near && far >= FAR && foot.top > 1.2 * pace && (stops <= ahead || there && touches <= ahead) {
            stops.min(if there { touches } else { f32::MAX }).max(0.0)
        } else {
            return None;
        };
        // The foot is down, whether it is reported or not.
        let ago = (now - foot.landed) as f32;
        let fall = foot.fall;
        let (small, soon) = (far < FAR || foot.top < FAST, ago < AGAIN);
        (foot.down, foot.since) = (true, now + f64::from(after));
        if small {
            // Movements below a third of the minimum distance are not counted.
            return (far > FAR / 3.0).then_some(Err(Why::Small));
        }
        foot.landed = now;
        Some(if soon {
            Err(Why::Soon)
        } else if high - floor > HIGH {
            Err(Why::High)
        } else {
            Ok(Lands { after, pace, fall })
        })
    }
}

/// Height difference between two consecutive footfalls on stairs (m), minimum and maximum. At running speed, one step
/// covers several stairs.
const RISE: [f32; 2] = [0.09, 1.0];
/// Gradient between two consecutive footfalls on stairs (height over horizontal distance), minimum and maximum: 12 to
/// 52 degrees.
const GRADIENT: [f32; 2] = [0.22, 1.3];
/// Minimum Z component of the ground normal (a slope of 10 degrees) where the title does not flag the ground as stairs.
const LEVEL: f32 = 0.985;
/// Footfalls further apart than this (s and m) are not compared.
const PAUSE: f64 = 1.5;
const STRIDE: f32 = 1.8;

/// Detects stairs from consecutive footfalls: each one is higher or lower than the previous one, on ground that the
/// title flags as stairs or that is level under the foot. On a slope the height changes as well, but neither condition
/// holds.
///
/// With the flag, the first footfall with a change of the height counts. Without it, the second one in the same
/// direction does, so that a kerb or a low wall is not mistaken for stairs. A single footfall on flagged ground without
/// a change of the height belongs to the stairs: both feet are on the same stair.
struct Stairs {
    /// Time (s) and position of the last footfall, and its height above the one before (m).
    last: Option<(f64, Place)>,
    rise: f32,
    /// Direction of the last footfall, if it was on stairs; and whether it had no change of the height.
    on: Stair,
    joined: bool,
    /// For the log: number of steps up, of steps down, and of those with the title's flag; and lines written in a test
    /// build.
    counts: [u32; 3],
    lines: u32,
}

impl Stairs {
    const NEW: Self = Self { last: None, rise: 0.0, on: Stair::None, joined: false, counts: [0; 3], lines: 0 };
    const LINES: u32 = 120;

    /// Evaluates one footfall. Returns the direction, and the ratio of the speed along the stairs to the horizontal
    /// speed.
    fn step(&mut self, now: f64, at: Place, footing: Option<Footing>) -> (Stair, f32) {
        let (last, before) = (self.last.replace((now, at)), std::mem::take(&mut self.rise));
        let (on, joined) = (std::mem::replace(&mut self.on, Stair::None), std::mem::take(&mut self.joined));
        let none = (Stair::None, 1.0);
        let Some((_, was)) = last.filter(|l| now - l.0 < PAUSE) else { return none };
        let (rise, stride) = (at[2] - was[2], along(less(at, was)));
        let Footing { stairs: flagged, level } = footing.unwrap_or(Footing { stairs: false, level: 0.0 });
        let height = rise.abs();
        let within = |value: f32, [least, most]: [f32; 2]| (least..=most).contains(&value);
        let valid = stride <= STRIDE && within(height, RISE) && within(height / stride.max(0.05), GRADIENT) && (flagged || level >= LEVEL);
        let joins = !valid && flagged && height < RISE[0] && !joined;
        let is = if joins {
            on
        } else if valid && (flagged || before * rise > 0.0) {
            if rise > 0.0 { Stair::Up } else { Stair::Down }
        } else {
            Stair::None
        };
        (self.on, self.joined) = (is, joins && is != Stair::None);
        if valid {
            self.rise = rise;
        }
        if crate::haptics::measure::ON && (flagged || is != Stair::None) && self.lines < Self::LINES {
            self.lines += 1;
            let ground = footing.map_or("no ground data".into(), |f| format!("normal {:.2}, stairs flag {}", f.level, if f.stairs { "set" } else { "not set" }));
            tracing::info!("steps: {:+.0} cm over {stride:.2} m, {ground}: {is:?}", rise * 100.0);
        }
        if is == Stair::None {
            return none;
        }
        self.counts[is as usize - 1] += 1;
        self.counts[2] += u32::from(flagged);
        (is, (1.0 + (height / stride.max(0.2)).powi(2)).sqrt().min(1.6))
    }

    fn line(&mut self) -> Option<String> {
        let [up, down, flagged] = std::mem::take(&mut self.counts);
        (up + down > 0).then(|| format!("steps: stairs: {up} up, {down} down, {flagged} with the title's flag"))
    }
}

/// Speeds below which the player walks, and jogs (m/s).
pub(crate) const WALKS: f32 = 2.3;
pub(crate) const JOGS: f32 = 4.4;

/// Returns the gait for the movement speed (m/s) and the resulting strength of a step, which is continuous
/// across gaits and higher for a foot that falls fast.
fn felt(pace: f32, fall: f32, ducks: bool) -> (Gait, f32) {
    let (gait, hard) = if ducks {
        (Gait::Sneak, SNEAK)
    } else {
        // Strength of a step at the typical speed of each gait; linear in between.
        let between = [(0.4, 0.5 * WALK), (1.5, WALK), (3.2, JOG), (5.5, SPRINT)];
        let gait = if pace < WALKS { Gait::Walk } else if pace < JOGS { Gait::Jog } else { Gait::Sprint };
        let up = between.windows(2).find(|w| pace < w[1].0).map_or(SPRINT, |w| {
            let t = ((pace - w[0].0) / (w[1].0 - w[0].0)).max(0.0);
            w[0].1 + (w[1].1 - w[0].1) * t
        });
        (gait, up)
    };
    // Typical fall speed of a foot: 0.8 m/s while walking, 2 m/s while sprinting.
    let usual = 0.35 + 0.3 * pace;
    (gait, hard * (0.85 + 0.15 * (fall / usual).min(2.0)))
}

/// GET_PED_BONE_INDEX, GET_PED_BONE_COORDS (as in gym.rs), GET_ENTITY_COORDS.
const BONE_INDEX: u64 = 0x41A5_51CE_C0BD_72F7;
const BONE_COORDS: u64 = 0xBF17_94B1_E83F_8039;
const COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
/// GET_FRAME_TIME () -> seconds of game time: the player's feet move by game time, not by wall-clock time.
const FRAME_TIME: u64 = 0xEB31_C3C7_A18D_FDD6;
/// Left and right foot.
const FEET: [u64; 2] = [45454, 33646];
/// Below this speed (m/s) the player creeps: steps are as soft as when sneaking.
const CREEPS: f32 = 1.0;
/// States in which a footfall is not a step, queried in turn: (ped) -> bool, named as in the lists of ragetools'
/// vi-natives.
const ASKED: [(u64, Why); 8] = [
    (0xA7E3_A4AA_B81B_1688, Why::Ragdoll),
    (0x0E3B_205C_046D_5EFD, Why::Falls),
    (0xB68D_FF49_7791_C813, Why::Air),
    (0xFF5F_4068_3125_43A6, Why::Jumps),
    (0xB740_19DC_AC17_34B0, Why::Climbs),
    (0x0A8C_F4A1_EE83_8F2E, Why::Vaults),
    (0xE152_AEA6_B1DF_64D3, Why::Fights),
    (0xED6A_4B3D_621C_D89C, Why::Swims),
];
/// Whether the normal gameplay camera is active (ride.rs), which it is not in a scene.
const GAME_CAM: u64 = 0xB7CB_1BED_799F_158E;
/// Period in which each of them and the camera are queried once (s).
const ROUND: f32 = 0.15;
const TURNS: usize = ASKED.len() + 1;
const CAMERA: usize = ASKED.len();

/// Counters since the last log line.
struct Told {
    since: Option<Instant>,
    frames: u32,
    steps: [u32; 2],
    gaits: [u32; 4],
    /// Sum of the times between two consecutive steps, and their number.
    between: (f32, u32),
    /// Player speed, sum and maximum; fall speed of the feet; how far in advance the footfalls were reported.
    pace: (f32, f32),
    fall: f32,
    ahead: f32,
    not: [u32; WHYS],
}
impl Told {
    const NEW: Self = Self { since: None, frames: 0, steps: [0; 2], gaits: [0; 4], between: (0.0, 0), pace: (0.0, 0.0), fall: 0.0, ahead: 0.0, not: [0; WHYS] };

    /// The log line; None if the player did not move a foot.
    fn line(&self, seconds: f32) -> Option<String> {
        let all = self.steps[0] + self.steps[1];
        if all == 0 && self.not == [0; WHYS] {
            return None;
        }
        let n = all.max(1) as f32;
        let [sneak, walk, jog, sprint] = self.gaits;
        let not: Vec<String> = NAMES.iter().zip(self.not).filter(|(_, n)| *n > 0).map(|(name, n)| format!("{n} {name}")).collect();
        let between = if self.between.1 > 0 { format!("{:.2} s", self.between.0 / self.between.1 as f32) } else { "nothing".into() };
        Some(format!(
            "steps: {seconds:.0} s: {} left, {} right, {between} between them, at {:.1} m/s ({:.1} at most), falling at {:.1}, told {:.0} ms ahead; sneak {sneak}, walk {walk}, jog {jog}, sprint {sprint}; not told: {}; {:.0} frames/s",
            self.steps[0], self.steps[1], self.pace.0 / n, self.pace.1, self.fall / n, self.ahead / n * 1000.0,
            if not.is_empty() { "none".into() } else { not.join(", ") },
            self.frames as f32 / seconds.max(0.001),
        ))
    }
}

/// Movement of the feet over 1.5 s, recorded once per gait, for verification in the log.
struct Trace {
    of: Option<Gait>,
    seen: [bool; 4],
    left: f32,
    text: String,
}
impl Trace {
    const NEW: Self = Self { of: None, seen: [false; 4], left: 0.0, text: String::new() };

    /// Per frame: ms since the previous one, and for the left and the right foot the vertical distance below the
    /// body centre (cm) and the speed over the ground (dm/s); `*` marks a reported footfall.
    fn step(&mut self, dt: f32, feet: &Feet, told: [bool; 2], ducks: bool) {
        use std::fmt::Write;
        let gait = felt(feet.pace, 0.0, ducks).0;
        match self.of {
            // Only once the movement has lasted for a while.
            None if told == [false; 2] || self.seen[gait as usize] || feet.pace < 0.8 => return,
            None => {
                self.left += 1.0;
                if self.left < 5.0 {
                    return;
                }
                (self.of, self.left, self.text) = (Some(gait), 1.5, String::new());
                self.seen[gait as usize] = true;
            }
            Some(_) => {}
        }
        if let Some(look) = feet.before(0.0) {
            let _ = write!(self.text, " {:.0}", dt * 1000.0);
            for i in 0..2 {
                let (high, fast) = (look.feet[i][2] - look.body[2], along(less(look.paces[i], feet.ground)));
                let _ = write!(self.text, " {:.0}/{:.0}{}", high * 100.0, fast * 10.0, if told[i] { "*" } else { "" });
            }
            self.text.push(';');
        }
        self.left -= dt;
        if self.left <= 0.0 {
            tracing::info!("steps: a {:?} at {:.1} m/s, ms cm/dm a second left and right:{}", self.of.unwrap_or(gait), feet.pace, self.text);
            (self.of, self.left, self.text) = (None, 0.0, String::new());
        }
    }
}

/// Diagnostic builds: comparison of the reported footfalls with those of the title, by the title's clock (ms).
struct Beside {
    /// Time of the title's last contact of each foot.
    seen: [Option<u32>; 2],
    /// Contacts without a counterpart yet. Of the title: time of the contact, and when it could be read. Reported here:
    /// time of the contact, when it was reported, gait and speed.
    theirs: [Option<(u32, u32)>; 2],
    ours: [Option<(u32, u32, Gait, f32)>; 2],
    /// Pairs for each gait: delay of the contact reported here relative to the title's, how long before the title's
    /// contact it was reported, and how long after it the title's could be read.
    pairs: [Vec<[i32; 3]>; 4],
    /// Number of contacts reported here without one of the title, and vice versa.
    alone: [u32; 2],
    /// Number of log lines for single steps of each gait, and for the summary.
    lines: [u32; 5],
}

impl Beside {
    const NEW: Self = Self { seen: [None; 2], theirs: [None; 2], ours: [None; 2], pairs: [const { Vec::new() }; 4], alone: [0; 2], lines: [0; 5] };
    /// Maximum time between the two contacts of a pair (ms). The next contact of the same foot is at least twice as far
    /// away.
    const APART: i32 = 250;
    /// Maximum number of log lines of each type, 60 in total.
    const MOST: [u32; 5] = [8, 8, 8, 8, 28];

    /// The player is not walking: contacts without a counterpart are discarded.
    fn forget(&mut self) {
        (self.seen, self.theirs, self.ours) = ([None; 2], [None; 2], [None; 2]);
    }

    /// Processes one frame: the title's clock, the time of the title's last contact of each foot, and the footfalls
    /// reported in this frame (time until the contact, gait, speed). Returns the lines for the log.
    fn step(&mut self, now: u32, came: [u32; 2], told: [Option<(f32, Gait, f32)>; 2]) -> Vec<String> {
        let mut lines = Vec::new();
        let after = |a: u32, b: u32| a.wrapping_sub(b) as i32;
        for i in 0..2 {
            if let Some((soon, gait, pace)) = told[i] {
                let at = now.wrapping_add((soon * 1000.0) as u32);
                self.alone[0] += u32::from(self.ours[i].replace((at, now, gait, pace)).is_some());
            }
            if self.seen[i].replace(came[i]).is_some_and(|was| was != came[i]) {
                self.alone[1] += u32::from(self.theirs[i].replace((came[i], now)).is_some());
            }
            if let (Some((at, when, gait, pace)), Some((theirs, read))) = (self.ours[i], self.theirs[i]) && after(at, theirs).abs() <= Self::APART {
                let pair = [after(at, theirs), after(theirs, when), after(read, theirs)];
                self.pairs[gait as usize].push(pair);
                (self.ours[i], self.theirs[i]) = (None, None);
                let n = &mut self.lines[gait as usize];
                if *n < Self::MOST[gait as usize] {
                    *n += 1;
                    let [later, early, read] = pair;
                    lines.push(format!("steps: beside the title's own: {}, a {gait:?} at {pace:.1} m/s: ours {later:+} ms, told {early} ms before the title's, which was there to read after {read}", ["left", "right"][i]));
                }
            }
            // Older contacts have no counterpart.
            if self.ours[i].is_some_and(|o| after(now, o.0) > Self::APART) {
                (self.ours[i], self.alone[0]) = (None, self.alone[0] + 1);
            }
            if self.theirs[i].is_some_and(|t| after(now, t.0) > Self::APART) {
                (self.theirs[i], self.alone[1]) = (None, self.alone[1] + 1);
            }
        }
        lines
    }

    /// Summary since the last call: for each gait the number of pairs, the medians, and the range between the 10th and
    /// the 90th percentile.
    fn line(&mut self) -> Option<String> {
        let (mut pairs, alone) = (std::mem::take(&mut self.pairs), std::mem::take(&mut self.alone));
        if self.lines[4] >= Self::MOST[4] || pairs.iter().all(|p| p.is_empty()) && alone == [0; 2] {
            return None;
        }
        self.lines[4] += 1;
        let mut text = String::from("steps: beside the title's own");
        for (gait, pairs) in [Gait::Sneak, Gait::Walk, Gait::Jog, Gait::Sprint].into_iter().zip(&mut pairs).filter(|p| !p.1.is_empty()) {
            let mut of = |what: usize, tenths: usize| {
                pairs.sort_by_key(|p| p[what]);
                pairs[(pairs.len() - 1) * tenths / 10][what]
            };
            let [later, low, high, early, read] = [(0, 5), (0, 1), (0, 9), (1, 5), (2, 5)].map(|(what, tenths)| of(what, tenths));
            text += &format!("; {} of {gait:?}, ours {later:+} ms ({low:+} to {high:+}), told {early} ms before, the title's to read after {read}", pairs.len());
        }
        Some(format!("{text}; alone {} of ours, {} of the title's", alone[0], alone[1]))
    }
}

/// Complete state of this module.
struct Watch {
    /// Id of the player's ped, and whether its left and its right foot are available.
    who: [u64; 2],
    known: [bool; 2],
    feet: Feet,
    last: Option<Instant>,
    /// Index of the next query, number of queries that are due, and the latest results.
    turn: usize,
    due: f32,
    says: [bool; TURNS],
    /// Time of the last step (s, as counted by `Feet`), of the last right step, and of the next left step, if that has
    /// to be generated (only the right foot is available).
    stepped: f64,
    right: f64,
    owed: Option<f64>,
    told: Told,
    trace: Trace,
    beside: Beside,
    stairs: Stairs,
    /// The treadmill or the bike that the player uses.
    machine: Machine,
    momentum: Momentum,
    /// Sharp turns and slides (footing.rs).
    moments: Moments,
    /// For each leg that begins to move forward in this frame, left and right: the time until then (s); and when each did last (s,
    /// as counted by `Feet`).
    strides: [Option<f32>; 2],
    strode: [f64; 2],
}

impl Watch {
    const NEW: Self = Self {
        who: [0; 2], known: [false; 2], feet: Feet::NEW, last: None, turn: 0, due: 0.0, says: [false; TURNS], stepped: -9.0, right: -9.0, owed: None, told: Told::NEW, trace: Trace::NEW, beside: Beside::NEW,
        stairs: Stairs::NEW, machine: Machine::NEW, momentum: Momentum::NEW, moments: Moments::NEW, strides: [None; 2], strode: [-9.0; 2],
    };

    /// The player is not on foot, or the option is off.
    fn rest(&mut self) {
        PACE.store(0, Relaxed);
        if self.last.take().is_some() {
            self.leaves();
            self.moments.rest();
            self.feet.forget();
            self.beside.forget();
            self.owed = None;
            self.say(true);
        }
    }

    /// The player is not on a treadmill or a bike.
    fn leaves(&mut self) {
        if let Some(line) = self.machine.rest() {
            tracing::info!("{line}");
        }
    }

    /// Writes the log lines, every 30 s and at the end.
    fn say(&mut self, over: bool) {
        let Some(since) = self.told.since else { return };
        let seconds = since.elapsed().as_secs_f32();
        if seconds >= 30.0 || over && seconds >= 5.0 {
            if let Some(line) = self.told.line(seconds) {
                tracing::info!("{line}, the positions {} frames old", self.feet.late.is);
            }
            for line in [crate::ground::line(), self.stairs.line(), crate::snow::line(), self.beside.line()].into_iter().flatten() {
                tracing::info!("{line}");
            }
            self.told = Told::NEW;
        }
    }

    /// Queries the positions of the player's feet; detected steps are passed to `tell`.
    fn look(&mut self, api: &Api, tell: &mut dyn FnMut(Step, Place)) {
        let who = api.ask(PLAYER_PED_ID, &[]);
        let clock = Instant::now();
        let gone = self.last.replace(clock).map_or(0.0, |l| clock.duration_since(l).as_secs_f32());
        if who == [0; 2] {
            return self.feet.forget();
        }
        let [a, b] = who;
        if who != self.who {
            self.who = who;
            (self.known, self.says) = (FEET.map(|f| api.ask(BONE_INDEX, &[a, b, f])[0] as i32 > 0), [false; TURNS]);
            self.says[CAMERA] = true;
            // The time of the feet starts anew.
            (self.feet, self.strode) = (Feet::NEW, [-9.0; 2]);
            self.moments.rest();
            self.owed = None;
            static SAID: AtomicU64 = AtomicU64::new(0);
            let now = 1 + u64::from(self.known[0]) + 2 * u64::from(self.known[1]);
            if SAID.swap(now, Relaxed) != now {
                tracing::info!("steps: the feet: left {}, right {}", ["not there", "found"][usize::from(self.known[0])], ["not there", "found"][usize::from(self.known[1])]);
            }
        }
        if !self.known[1] {
            return;
        }
        // A vector is returned as x and y in the first cell, z in the second.
        let place = |c: [u64; 2]| [c[0] as u32, (c[0] >> 32) as u32, c[1] as u32].map(f32::from_bits);
        let body = place(api.ask(COORDS, &[a, b, 1]));
        let right = place(api.ask(BONE_COORDS, &[a, b, FEET[1], 0, 0]));
        let left = if self.known[0] { place(api.ask(BONE_COORDS, &[a, b, FEET[0], 0, 0])) } else { right };
        // Game time, which follows slow motion; the clock if the native is not available.
        let game = if api.has(FRAME_TIME) { f32::from_bits(api.ask(FRAME_TIME, &[])[0] as u32) } else { 0.0 };
        let dt = if (0.0005..1.0).contains(&game) { game } else { gone };
        if dt <= 0.0 {
            return;
        }
        self.ask(api, who, dt);
        let felt = footing();
        if felt {
            let pace = self.feet.before(0.0).map_or([0.0; 3], |l| less(l.pace, self.feet.ground));
            self.moments.asks(api, who, along(pace), pace[2]);
        }
        self.walk(dt, body, [left, right], tell);
        if felt {
            self.moments.tells(self.feet.now, |right_foot| on_ground(api, who, right_foot, if right_foot { right } else { left }));
        }
    }

    /// Queries the next states in turn, so that a frame takes only one or two calls.
    fn ask(&mut self, api: &Api, [a, b]: [u64; 2], dt: f32) {
        self.due = (self.due + dt * TURNS as f32 / ROUND).min(4.0);
        while self.due >= 1.0 {
            self.due -= 1.0;
            let i = self.turn;
            self.turn = (i + 1) % TURNS;
            let yes = |id: u64, cells: &[u64], else_| if api.has(id) { api.ask(id, cells)[0] & 0xFF != 0 } else { else_ };
            self.says[i] = match ASKED.get(i) {
                Some(&(id, _)) => yes(id, &[a, b], false),
                None => yes(GAME_CAM, &[], true),
            };
        }
    }

    /// State reported by the title in which a footfall is not a step.
    fn against(&self) -> Option<Why> {
        // While climbs are tracked per frame (climb.rs), that result applies: a foot contact is reported either there
        // or here.
        let climbs = |why: Why| crate::climb::now().filter(|_| matches!(why, Why::Climbs | Why::Vaults));
        let asked = ASKED.iter().zip(self.says).find(|(a, says)| climbs(a.1).unwrap_or(*says)).map(|(a, _)| a.1);
        // In a cutscene with haptics the footfalls are needed to recognise the sounds of steps (haptics/scenes.rs).
        asked.or((!self.says[CAMERA] && !crate::haptics::scenes::felt()).then_some(Why::Scene)).or(crate::chute::now().0.then_some(Why::Parachute)).or(crate::gym::busy().then_some(Why::Exercise))
    }

    fn walk(&mut self, dt: f32, body: Place, feet: [Place; 2], tell: &mut dyn FnMut(Step, Place)) {
        self.told.since.get_or_insert_with(Instant::now);
        self.told.frames += 1;
        let down = self.feet.feet.each_ref().map(|f| f.down);
        let mut came = self.feet.step(dt, body, feet, self.known[0]);
        if self.known[0] && trains() {
            // The duration of the frame to which the positions belong.
            let took = self.feet.late.took[self.feet.late.is];
            if let Some(contact) = self.machine.step(took, body, feet, crate::haptics::cardio::heard()) {
                crate::haptics::cardio::contact(contact);
            }
        } else {
            self.leaves();
        }
        if !self.known[0] {
            came[0] = self.made_up(came[1]);
        }
        let speed = self.feet.before(0.0).map_or(0.0, |l| along(less(l.pace, self.feet.ground)));
        self.momentum.step(self.feet.now, crate::chute::now().0, speed);
        let heavy = crate::haptics::is_new() && crate::settings::haptics_landings() > 0.0;
        if footing() {
            let against = self.against();
            let pace = self.feet.before(0.0).map_or([0.0; 3], |l| less(l.pace, self.feet.ground));
            self.moments.step(&Frame {
                now: self.feet.now,
                dt,
                pace,
                ground: self.feet.ground,
                right: feet[1][2] - feet[0][2],
                walks: against.is_none() && self.says[CAMERA] && self.momentum.since.is_none(),
                on_feet: matches!(against, None | Some(Why::Falls | Why::Air)) && self.says[CAMERA],
                stairs: self.stairs.on != Stair::None,
            });
        }
        let (mut told, mut ours) = ([false; 2], [None; 2]);
        for (i, came) in came.into_iter().enumerate() {
            let Some(came) = came else { continue };
            match came.and_then(|l| self.against().map_or(Ok(l), Err)) {
                Ok(lands) => {
                    told[i] = true;
                    // Stairs are only distinguished with the feel "clear"; the older feels remain unchanged.
                    let (stair, along) = if crate::haptics::is_new() { self.stairs.step(self.feet.now, feet[i], crate::ground::footing(i == 1)) } else { (Stair::None, 1.0) };
                    let pace = lands.pace * along;
                    let (gait, hard) = felt(pace, lands.fall, pace < CREEPS);
                    ours[i] = Some((lands.after, gait, lands.pace));
                    if let Some((first, hard)) = self.momentum.lands(self.feet.now, speed).filter(|_| heavy && !crate::haptics::scenes::plays()) {
                        crate::haptics::body::stride(Stride { right: i == 1, first, hard, after: lands.after });
                        self.count(i, gait, lands);
                        continue;
                    }
                    let step = Step { right: i == 1, gait, hard, after: lands.after, wet: false, on: Default::default(), stair, deep: 0.0, trodden: false };
                    // During a slide the feet do not step.
                    if footing() && self.moments.sliding() {
                        self.count(i, gait, lands);
                        continue;
                    }
                    tell(step, feet[i]);
                    self.count(i, gait, lands);
                }
                Err(why) => self.told.not[why as usize] += 1,
            }
        }
        // While the player walks, one leg begins to move as the other foot comes down. The first stride is only known once the
        // foot has left the ground.
        for i in 0..2 {
            let by_other = ours[1 - i].filter(|_| self.feet.pace > STRIDES).map(|(after, ..)| after);
            let leaves = down[i] && !self.feet.feet[i].down && self.against().is_none();
            if let Some(after) = by_other.or(leaves.then_some(0.0))
                && self.feet.now - self.strode[i] > BETWEEN
            {
                (self.strides[i], self.strode[i]) = (Some(after), self.feet.now);
            }
        }
        self.trace.step(dt, &self.feet, told, self.feet.pace < CREEPS);
        if crate::haptics::measure::ON && let Some((now, came)) = crate::ground::came_down() {
            self.beside.step(now, came, ours).iter().for_each(|line| tracing::info!("{line}"));
        }
        self.say(false);
    }

    fn count(&mut self, i: usize, gait: Gait, lands: Lands) {
        let (t, at) = (&mut self.told, self.feet.now + f64::from(lands.after));
        t.steps[i] += 1;
        t.gaits[gait as usize] += 1;
        let between = (at - self.stepped) as f32;
        if between < 1.5 {
            t.between = (t.between.0 + between, t.between.1 + 1);
        }
        t.pace = (t.pace.0 + lands.pace, t.pace.1.max(lands.pace));
        (t.fall, t.ahead) = (t.fall + lands.fall, t.ahead + lands.after);
        self.stepped = at;
    }

    /// Generates the left footfall if only the right foot is available: half an interval after the last right one.
    fn made_up(&mut self, right: Option<Result<Lands, Why>>) -> Option<Result<Lands, Why>> {
        let now = self.feet.now;
        if let Some(Ok(_)) = right {
            let between = now - std::mem::replace(&mut self.right, now);
            self.owed = (0.3..1.6).contains(&between).then_some(now + between / 2.0);
            return None;
        }
        let (due, pace) = (self.owed?, self.feet.pace);
        if now < due {
            return None;
        }
        self.owed = None;
        (pace > FAST).then_some(Ok(Lands { after: 0.0, pace, fall: 0.35 + 0.3 * pace }))
    }
}

/// Speed above which the player keeps walking after a contact (m/s), and minimum time between two strides of the same leg (s).
const STRIDES: f32 = 0.6;
const BETWEEN: f64 = 0.35;

/// Whether the feet are tracked for haptics/cardio.rs: during an exercise, if its haptics are enabled.
fn trains() -> bool {
    crate::gym::busy() && crate::haptics::is_new() && crate::settings::haptics_gym() > 0.0
}

/// Whether sharp turns and slides are felt.
fn footing() -> bool {
    crate::haptics::is_new() && crate::settings::haptics_footing() > 0.0
}

/// The ground and the snow under a foot at this position, as a step. None: water.
fn on_ground(api: &Api, who: [u64; 2], right: bool, at: Place) -> Option<Step> {
    let (wet, on) = crate::ground::step(api, who, right, at);
    let step = Step { right, gait: Gait::Jog, hard: JOG, after: 0.0, wet, on, stair: Stair::None, deep: 0.0, trodden: false };
    (!wet).then(|| crate::snow::under(api, who, at, step))
}

/// Called by the script each frame. Active while the player is on foot, the haptics are running, and steps or the
/// player's exercise are felt.
pub(crate) fn poll(api: &Api, driving: bool) {
    static WATCH: Mutex<Watch> = Mutex::new(Watch::NEW);
    let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    let there = || [PLAYER_PED_ID, BONE_INDEX, BONE_COORDS, COORDS].iter().all(|&id| api.has(id));
    // After an exit, and in a cutscene with haptics, the feet are tracked even if no steps are felt.
    watch.momentum.carried |= driving;
    let scene = crate::haptics::scenes::plays();
    let left = scene && crate::haptics::scenes::felt() || watch.momentum.carried || watch.momentum.since.is_some_and(|since| watch.feet.now - since < AFTER);
    if driving || !crate::haptics::plays() || crate::settings::haptics_footsteps() == 0.0 && !trains() && !footing() && !left || !there() {
        return watch.rest();
    }
    let _timed = crate::cost::Timed::start(crate::cost::Site::Steps);
    let player = watch.who;
    let wades = || crate::haptics::is_new() && crate::ground::submerged(api, player) >= WADES;
    watch.strides = [None; 2];
    watch.look(api, &mut |step, at| {
        // In a cutscene a footfall is only recognised, not rendered.
        if scene {
            return crate::haptics::scenes::steps(step.after);
        }
        let (wet, on) = crate::ground::step(api, player, step.right, at);
        // In deeper water the foot comes down below the surface: the water is felt while the leg moves.
        if !(wet && wades()) {
            crate::haptics::feet::step(crate::snow::under(api, player, at, Step { wet, on, ..step }));
        }
    });
    if watch.strides != [None; 2] && !scene && wades() {
        let (deep, pace) = (crate::ground::submerged(api, player), watch.feet.pace);
        for (after, right) in watch.strides.into_iter().zip([false, true]) {
            after.into_iter().for_each(|after| crate::haptics::feet::wades(Wade { right, deep, pace, after }));
        }
    }
    PACE.store(watch.feet.pace.to_bits(), Relaxed);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::f32::consts::{PI, TAU};

    /// Pseudo-random numbers with a fixed seed, 0 to 1.
    struct Dice(u32);
    impl Dice {
        fn roll(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            (self.0 >> 8) as f32 / 16_777_216.0
        }
        /// Random number from -1 to 1, mostly close to 0.
        fn shake(&mut self) -> f32 {
            (self.roll() + self.roll() + self.roll()) / 1.5 - 1.0
        }
    }

    /// Parameters of a simulated gait: steps per second, speed (m/s), share of the time for which a foot is on the
    /// ground, height to which the ankle is lifted (m), its height when the heel or the ball touches the ground (m),
    /// share of the swing speed that is left at that moment, and rise per step (m).
    #[derive(Clone, Copy, Debug)]
    pub(crate) struct Way {
        pub steps: f32,
        pub pace: f32,
        stance: f32,
        lift: f32,
        heel: f32,
        late: f32,
        up: f32,
    }
    pub(crate) const STROLL: Way = Way { steps: 1.8, pace: 1.4, stance: 0.62, lift: 0.14, heel: 0.03, late: 0.12, up: 0.0 };
    pub(crate) const RUN: Way = Way { steps: 2.7, pace: 3.1, stance: 0.40, lift: 0.26, heel: 0.02, late: 0.25, up: 0.0 };
    pub(crate) const DASH: Way = Way { steps: 3.7, pace: 6.0, stance: 0.27, lift: 0.35, heel: 0.01, late: 0.3, up: 0.0 };
    const CREEP: Way = Way { steps: 1.4, pace: 0.9, stance: 0.66, lift: 0.09, heel: 0.01, late: 0.05, up: 0.0 };

    impl Way {
        /// Positions of the body centre and the feet after `t` seconds of the movement.
        pub(crate) fn at(&self, t: f32) -> (Place, [Place; 2]) {
            let round = 2.0 / self.steps;
            let far = self.pace * round;
            let climbs = self.up * self.steps;
            let body = [self.pace * t + 0.01 * (TAU * self.steps * t).sin(), 0.02 * (PI * self.steps * t).sin(), 0.98 + climbs * t + 0.02 * (TAU * self.steps * t).cos()];
            let feet = [0.0, 0.5].map(|half| {
                let turn = t / round + half;
                let (n, part) = (turn.floor(), turn.fract());
                // At ground contact the foot is half a step length ahead of the player.
                let x = |n: f32| (n - half) * far + far * self.stance / 2.0;
                let z = |n: f32| self.up * 2.0 * (n - half) + climbs * round * self.stance / 2.0;
                let side = if half == 0.0 { 0.1 } else { -0.1 };
                if part < self.stance {
                    let p = part / self.stance;
                    // The heel rolls down onto the sole; at the end it lifts first, and the ankle with it.
                    let sole = self.heel * (1.0 - (part * round / 0.05).min(1.0));
                    let off = ((p - 0.65) / 0.35).max(0.0).powi(2);
                    return [x(n) + 0.04 * off, side, z(n) + 0.09 + sole + self.lift * 0.45 * off];
                }
                let p = (part - self.stance) / (1.0 - self.stance);
                // From rest to rest, minus the speed that is left at the end.
                let (from, to) = (x(n) + 0.04, x(n + 1.0));
                let smooth = p * p * (3.0 - 2.0 * p);
                let go = smooth + self.late * p * p * (p - 1.0);
                // Highest at the beginning, then low over the ground until the contact.
                let off = self.lift * 0.45;
                let arch = self.lift * (PI * p.powf(0.75)).sin().max(0.0).powf(1.2);
                [from + (to - from) * go, side, z(n) + (z(n + 1.0) - z(n)) * smooth + 0.09 + off * (1.0 - p).powi(2) + self.heel * p * p + arch * 0.8]
            });
            (body, feet)
        }

        /// Times at which each foot touches the ground, up to `end`.
        pub(crate) fn touches(&self, end: f32) -> Vec<(f32, usize)> {
            let mut all: Vec<_> = (0..).map(|n| (n as f32 / self.steps, n % 2)).take_while(|x| x.0 < end).collect();
            all.remove(0);
            all
        }
    }

    /// Simulates `end` seconds at `rate` frames per second with varying frame durations. The position of each foot has
    /// a random error of up to `noise` (m). `off`: the positions are those of the frame before the one whose duration
    /// is reported.
    fn film(rate: f32, end: f32, noise: f32, seed: u32, off: bool, of: impl Fn(f32) -> (Place, [Place; 2])) -> (Feet, Vec<(f32, usize, Lands)>, Vec<Why>) {
        let (mut dice, mut feet, mut t) = (Dice(seed), Feet::NEW, 0.0);
        let (mut steps, mut not, mut next) = (Vec::new(), Vec::new(), 1.0 / rate);
        while t < end {
            let dt = std::mem::replace(&mut next, (1.0 + 0.35 * dice.shake() + if dice.roll() < 0.01 { 1.5 } else { 0.0 }) / rate);
            t += dt;
            let (body, places) = of(t);
            let places = places.map(|p| p.map(|x| x + noise * dice.shake()));
            for (i, came) in feet.step(if off { next } else { dt }, body, places, true).into_iter().enumerate() {
                match came {
                    Some(Ok(lands)) => steps.push((t + lands.after, i, lands)),
                    Some(Err(why)) => not.push(why),
                    None => {}
                }
            }
        }
        (feet, steps, not)
    }

    /// Compares the reported footfalls with the simulated contacts in a period: number of missed contacts, number of
    /// false reports, and the delay (ms; mean, 5th and 95th percentile).
    fn judge(touches: &[(f32, usize)], told: &[(f32, usize, Lands)], from: f32, to: f32) -> (usize, usize, [f32; 3]) {
        let near = |a: (f32, usize), b: (f32, usize)| a.1 == b.1 && (-0.07..0.09).contains(&(b.0 - a.0));
        let within = |t: f32| (from..to).contains(&t);
        let told: Vec<_> = told.iter().map(|x| (x.0, x.1)).collect();
        let missed = touches.iter().filter(|a| within(a.0) && !told.iter().any(|b| near(**a, *b))).count();
        let wrong = told.iter().enumerate().filter(|(i, b)| within(b.0) && !touches.iter().any(|a| near(*a, **b) && !told[..*i].iter().any(|c| near(*a, *c)))).count();
        let mut late: Vec<f32> = touches.iter().filter(|a| within(a.0)).filter_map(|a| told.iter().find(|b| near(*a, **b)).map(|b| (b.0 - a.0) * 1000.0)).collect();
        late.sort_by(f32::total_cmp);
        let of = |x: f32| late.get(((late.len() as f32 - 1.0) * x) as usize).copied().unwrap_or(f32::NAN);
        (missed, wrong, [late.iter().sum::<f32>() / late.len().max(1) as f32, of(0.05), of(0.95)])
    }

    /// Frame rates under test; the first is close to the one measured in game.
    const RATES: [f32; 6] = [28.0, 40.0, 60.0, 90.0, 144.0, 240.0];

    #[test]
    fn each_step_of_each_gait_is_told_in_time() {
        let ways = [
            ("creep", CREEP), ("walk", STROLL), ("jog", RUN), ("sprint", DASH),
            ("sprint 3.4", Way { steps: 3.4, pace: 5.0, stance: 0.30, ..DASH }), ("sprint 4", Way { steps: 4.0, pace: 7.2, stance: 0.24, late: 0.5, ..DASH }),
            ("stairs up", Way { up: 0.17, ..STROLL }), ("stairs down", Way { up: -0.17, ..STROLL }), ("run up", Way { up: 0.2, ..RUN }), ("run down", Way { up: -0.2, ..RUN }),
        ];
        for (name, way) in ways {
            for (k, rate) in RATES.into_iter().enumerate() {
                for off in [false, true] {
                    let (_, told, not) = film(rate, 40.0, 0.002, 77 + k as u32, off, |t| way.at(t));
                    let (missed, wrong, late) = judge(&way.touches(40.5), &told, 1.5, 39.8);
                    println!("{name:12}{}{rate:4.0} fps: {missed} missed, {wrong} wrong, late {:5.1} ms ({:5.1} to {:5.1}), not {not:?}", if off { " off " } else { "     " }, late[0], late[1], late[2]);
                    assert!((missed, wrong) == (0, 0) && late[0].abs() < 40.0 && late[2] < 40.0, "{name}, {rate} frames a second");
                }
            }
        }
    }

    /// Every footfall of a walk evaluated for stairs, with the same ground data for each.
    fn on_stairs(way: Way, rate: f32, footing: Option<Footing>) -> Vec<(Stair, f32)> {
        let (_, told, _) = film(rate, 20.0, 0.002, 11, false, |t| way.at(t));
        let mut stairs = Stairs::NEW;
        told.iter().map(|&(t, foot, _)| stairs.step(t.into(), way.at(t).1[foot], footing)).collect()
    }

    #[test]
    fn stairs_are_detected_by_the_flag_or_by_level_ground() {
        let ground = |stairs: bool, level: f32| Some(Footing { stairs, level });
        for rate in RATES {
            for (gradient, is) in [(0.60, Stair::Up), (-0.60, Stair::Down), (0.40, Stair::Up), (-0.40, Stair::Down)] {
                for way in [Way { pace: 0.6, ..STROLL }, Way { pace: 1.1, ..STROLL }, Way { pace: 2.2, ..RUN }] {
                    let way = Way { up: gradient * way.pace / way.steps, ..way };
                    // The flag is sufficient on sloped collision geometry; without it the ground has to be level. The
                    // first footfalls have no reference.
                    for (footing, from) in [(ground(true, 0.83), 1), (ground(true, 1.0), 1), (ground(false, 1.0), 2)] {
                        let all = on_stairs(way, rate, footing);
                        assert!(all.len() > 20 && all[from..].iter().all(|s| s.0 == is && (1.0..=1.6).contains(&s.1)), "{rate}, {gradient}, {way:?}, {footing:?}: {all:?}");
                    }
                    // A slope with the same gradient, and no ground data.
                    for footing in [ground(false, 0.90), None] {
                        assert!(on_stairs(way, rate, footing).iter().all(|s| *s == (Stair::None, 1.0)), "{rate}, {gradient}, {footing:?}");
                    }
                }
            }
            // A gentle slope (7 degrees), even if flagged.
            assert!(on_stairs(Way { up: 0.12 * RUN.pace / RUN.steps, ..RUN }, rate, ground(true, 0.99)).iter().all(|s| s.0 == Stair::None));
            for footing in [ground(true, 1.0), ground(false, 1.0)] {
                assert!(on_stairs(RUN, rate, footing).iter().all(|s| s.0 == Stair::None), "level ground at {rate} frames per second");
            }
        }
    }

    #[test]
    fn a_single_rise_without_the_flag_is_not_stairs() {
        let run = |flagged: bool, heights: &[f32], apart: f64| {
            let mut stairs = Stairs::NEW;
            let all = heights.iter().enumerate().map(|(i, z)| stairs.step(apart * i as f64, [0.35 * i as f32, 0.0, *z], Some(Footing { stairs: flagged, level: 1.0 })).0);
            (all.collect::<Vec<_>>(), stairs.line())
        };
        use Stair::{Down, None as Flat, Up};
        // A kerb, then a low wall up and down again.
        assert_eq!(run(false, &[0.0, 0.15, 0.15, 0.45, 0.15, 0.15], 0.4), (vec![Flat; 6], None));
        assert_eq!(run(false, &[0.0, 0.15, 0.30, 0.45, 0.45, 0.30, 0.15], 0.4).0, [Flat, Flat, Up, Up, Flat, Flat, Down]);
        // Too long a pause, and too large a height difference.
        assert_eq!(run(true, &[0.0, 0.15, 0.30], 2.0).0, [Flat; 3]);
        assert_eq!(run(true, &[0.0, 1.1, 2.2], 0.4).0, [Flat; 3]);
        assert_eq!(run(true, &[0.0, 0.17, 0.34, 0.17], 0.4).1.as_deref(), Some("steps: stairs: 2 up, 1 down, 3 with the title's flag"));
        // On flagged ground, one footfall beside the previous one belongs to the stairs: both feet are on one stair.
        // More of them are a landing. The first footfall on a flagged landing is none.
        assert_eq!(run(true, &[0.0, 0.17, 0.17, 0.34, 0.34, 0.34, 0.51], 0.4).0, [Flat, Up, Up, Up, Up, Flat, Up]);
        assert_eq!(run(true, &[0.0, -0.17, -0.18, -0.35, 0.0], 0.4).0, [Flat, Down, Down, Down, Up]);
        assert_eq!(run(true, &[0.0, 0.02, 0.0], 0.4).0, [Flat; 3]);
    }

    /// 200 random gaits, with feet that slide over the ground, as is common in game animations.
    #[test]
    fn strange_gaits_are_told_too() {
        let mut dice = Dice(4242);
        let (mut all, mut lost, mut false_ones, mut latest) = (0, 0, 0, 0.0f32);
        for k in 0..200 {
            let mut r = |a: f32, b: f32| a + (b - a) * dice.roll();
            let pace = r(0.8, 7.0);
            let way = Way {
                steps: ((1.45 + 0.42 * pace).min(4.0) * r(0.88, 1.12)).min(4.1), pace, stance: (0.66 - 0.065 * pace).max(0.24) * r(0.9, 1.1), lift: (0.09 + 0.045 * pace).min(0.36) * r(0.7, 1.3),
                heel: r(0.0, 0.05), late: r(0.0, 0.5), up: if k % 4 == 0 { r(-0.18, 0.18) } else { 0.0 },
            };
            let (slide, rate) = (r(0.0, 0.3), RATES[k % 6]);
            let (_, told, _) = film(rate, 20.0, 0.003, 7 + k as u32, k % 3 == 0, |t| {
                let (body, mut feet) = way.at(t);
                for (i, foot) in feet.iter_mut().enumerate() {
                    let part = (t * way.steps / 2.0 + i as f32 / 2.0).fract();
                    let far = way.pace * 2.0 / way.steps * way.stance * slide;
                    foot[0] += if part < way.stance { far * (part / way.stance - 0.5) } else { far * (0.5 - (part - way.stance) / (1.0 - way.stance)) };
                }
                (body, feet)
            });
            let touches = way.touches(20.5);
            let (missed, wrong, late) = judge(&touches, &told, 1.5, 19.8);
            if missed + wrong > 0 {
                println!("{missed} missed, {wrong} wrong at {rate} fps, slide {slide:.2}: {way:.2?}");
            }
            (all, lost, false_ones, latest) = (all + touches.len(), lost + missed, false_ones + wrong, latest.max(late[2]));
        }
        println!("{all} steps, {lost} missed, {false_ones} wrong, latest {latest:.0} ms");
        assert!(lost * 100 < all && false_ones * 100 < all && latest < 40.0);
    }

    const MIDDLE: Place = [0.0, 0.0, 0.98];
    const STANDS: [Place; 2] = [[0.0, 0.1, 0.09], [0.0, -0.1, 0.09]];
    fn moved(p: Place, by: Place) -> Place {
        [p[0] + by[0], p[1] + by[1], p[2] + by[2]]
    }

    /// Rises from 0 to 1 and returns to 0 once in `every` seconds, within `long` seconds.
    fn now_and_then(t: f32, every: f32, long: f32) -> f32 {
        let t = t % every;
        if t < long { (PI * t / long).sin().powi(2) } else { 0.0 }
    }

    #[test]
    fn standing_is_no_step() {
        for rate in RATES {
            // Weight shifts from one leg to the other, a heel leaves the ground at times, a foot moves by 5 cm.
            let shifts = |t: f32| {
                let sway = [0.04 * (t * 1.3).sin(), 0.05 * (t * 0.9).sin(), 0.01 * (t * 2.1).sin()];
                let heel = |t: f32| [0.03 * now_and_then(t, 3.1, 0.7), 0.0, 0.05 * now_and_then(t, 3.1, 0.7)];
                let aside = [0.0, 0.05 * ((t / 5.0).floor() % 2.0 + ((t % 5.0) / 0.4).min(1.0) * (1.0 - 2.0 * ((t / 5.0).floor() % 2.0))), 0.02 * now_and_then(t, 5.0, 0.4)];
                (moved(MIDDLE, sway), [moved(STANDS[0], heel(t)), moved(moved(STANDS[1], heel(t + 1.7)), aside)])
            };
            let (_, told, _) = film(rate, 60.0, 0.002, 5, false, shifts);
            assert!(told.is_empty(), "at {rate}: {told:?}");
        }
    }

    #[test]
    fn a_lift_or_a_boat_is_no_step_and_steps_on_a_deck_count() {
        for rate in RATES {
            // A lift rises by 20 m, with a gradual start and stop.
            let lift = |t: f32| 10.0 - 10.0 * (PI * ((t - 5.0) / 10.0).clamp(0.0, 1.0)).cos();
            let (_, told, _) = film(rate, 20.0, 0.002, 6, false, |t| (moved(MIDDLE, [0.0, 0.0, lift(t)]), STANDS.map(|p| moved(p, [0.0, 0.0, lift(t)]))));
            assert!(told.is_empty(), "a lift at {rate}: {told:?}");
            // A boat accelerates to 12 m/s and rolls.
            let boat = |t: f32| [if t < 10.0 { 0.0 } else if t < 16.0 { (t - 10.0).powi(2) } else { 36.0 + 12.0 * (t - 16.0) }, 0.05 * (t * 0.8).sin(), 0.15 * (t * 1.1).sin()];
            let (_, told, _) = film(rate, 40.0, 0.002, 6, false, |t| (moved(MIDDLE, boat(t)), STANDS.map(|p| moved(p, boat(t)))));
            assert!(told.is_empty(), "a boat at {rate}: {told:?}");
            // The player walks on the deck after standing on it for a moment.
            let (_, told, _) = film(rate, 40.0, 0.002, 6, false, |t| {
                let deck = [9.0 * t, 0.0, 0.1 * (t * 1.1).sin()];
                let (body, feet) = if t < 2.0 { STROLL.at(0.3) } else { STROLL.at(t - 2.0 + 0.3) };
                (moved(body, deck), feet.map(|f| moved(f, deck)))
            });
            let touches: Vec<_> = STROLL.touches(40.0).into_iter().map(|x| (x.0 + 1.7, x.1)).collect();
            let (missed, wrong, _) = judge(&touches, &told, 2.5, 39.5);
            assert!(missed + wrong <= 2, "a walk on a deck at {rate}: {missed} missed, {wrong} wrong");
        }
    }

    #[test]
    fn turning_on_the_spot_is_told() {
        for rate in RATES {
            // Every 0.6 s one foot moves by 0.25 m within 0.35 s, 6 cm above the ground.
            let foot = |t: f32, i: usize| {
                let t = t + 0.6 * i as f32;
                let (n, part) = ((t / 1.2).floor(), ((t % 1.2) / 0.35).min(1.0));
                moved(STANDS[i], [0.25 * (n + part * part * (3.0 - 2.0 * part)), 0.0, 0.06 * (PI * part).sin()])
            };
            // The body centre turns between the feet.
            let (_, told, _) = film(rate, 30.0, 0.002, 6, false, |t| {
                let feet = [foot(t, 0), foot(t, 1)];
                (moved(MIDDLE, [(feet[0][0] + feet[1][0]) / 2.0, 0.0, 0.0]), feet)
            });
            let touches: Vec<_> = (2..49).map(|n| (0.6 * n as f32 + 0.35, n % 2)).collect();
            let (missed, wrong, late) = judge(&touches, &told, 1.5, 29.0);
            assert!((missed, wrong) == (0, 0) && late[0].abs() < 45.0, "at {rate}: {missed} missed, {wrong} wrong, late {late:?}");
        }
    }

    #[test]
    fn taken_elsewhere_or_after_a_pause_nothing_is_told() {
        for rate in RATES {
            // Standing: teleported 600 m away, another 3 m, and back.
            let (_, told, _) = film(rate, 12.0, 0.002, 6, false, |t| {
                let to = [[0.0; 3], [600.0, -200.0, 30.0], [603.0, -200.0, 30.0], [0.0; 3]][(t / 3.0) as usize % 4];
                (moved(MIDDLE, to), STANDS.map(|p| moved(p, to)))
            });
            assert!(told.is_empty(), "at {rate}: {told:?}");
            // Teleported while walking: the detection continues, with one missed contact at most.
            let far = |t: f32| if t < 10.0 { [0.0; 3] } else { [500.0, 0.0, 80.0] };
            let (_, told, _) = film(rate, 20.0, 0.002, 6, false, |t| (moved(STROLL.at(t).0, far(t)), STROLL.at(t).1.map(|f| moved(f, far(t)))));
            let (missed, wrong, _) = judge(&STROLL.touches(20.5), &told, 1.5, 19.5);
            assert!(missed <= 1 && wrong == 0, "at {rate}: {missed} missed, {wrong} wrong");
        }
        // A frame of 2 s after which the player stands elsewhere; and invalid positions.
        let mut feet = Feet::NEW;
        for i in 0..200 {
            let to = if i < 100 { [0.0; 3] } else { [4.0, 0.0, 0.0] };
            let body = if i == 150 { [f32::NAN; 3] } else { moved(MIDDLE, to) };
            assert_eq!(feet.step(if i == 100 { 2.0 } else { 0.016 }, body, STANDS.map(|p| moved(p, to)), true), [None; 2]);
        }
    }

    #[test]
    fn steps_at_the_start_and_the_end_of_walking() {
        for rate in RATES {
            // Stands, walks for 5 s, stands: no step is reported after the last contact.
            let (from, to) = (3.0 / 1.8 + 0.1, 3.0 / 1.8 + 5.1);
            let (_, told, _) = film(rate, 15.0, 0.002, 8, false, |t| STROLL.at((t - 2.0).clamp(0.0, 10.0 / 1.8) + 0.3 / 1.8));
            let shift = 2.0 - 0.3 / 1.8;
            let touches: Vec<_> = STROLL.touches(20.0).into_iter().map(|x| (x.0 + shift, x.1)).collect();
            let (missed, _, _) = judge(&touches, &told, from + 1.0, to);
            assert_eq!(missed, 0, "at {rate}");
            let after = told.iter().filter(|x| x.0 > 2.0 + 10.0 / 1.8 + 0.1).count();
            assert_eq!(after, 0, "at {rate}: {told:?}");
        }
    }

    /// At 30 frames per second: each contact reported here is 20 ms before the title's, and is reported 7 to 40 ms
    /// before it. Occasionally one of the two is missing.
    #[test]
    fn the_footfalls_are_compared_with_those_of_the_title() {
        let (mut beside, mut lines) = (Beside::NEW, Vec::new());
        // The clock overflows during the test.
        let from = u32::MAX - 20_000;
        let clock = |ms: u32| from.wrapping_add(ms);
        let mut came = [clock(0).wrapping_sub(900); 2];
        for frame in 0..1200u32 {
            let ms = frame * 33;
            let mut told = [None; 2];
            for n in 1..108u32 {
                // One contact every 366 ms, which can be read in the next frame.
                let (touches, foot) = (n * 366, (n % 2) as usize);
                if n % 10 != 3 && (touches..touches + 33).contains(&ms) {
                    came[foot] = clock(touches);
                }
                if n % 10 != 6 && (touches - 40..touches - 7).contains(&ms) {
                    let (gait, pace) = if n < 60 { (Gait::Jog, 3.0) } else { (Gait::Walk, 1.4) };
                    told[foot] = Some(((touches - 20).saturating_sub(ms) as f32 / 1000.0, gait, pace));
                }
            }
            lines.extend(beside.step(clock(ms), came, told));
        }
        let (own, rest): (Vec<_>, Vec<_>) = lines.iter().partition(|l| l.contains(" a Jog at 3.0 m/s"));
        assert_eq!((own.len(), rest.len()), (8, 8), "no more of each gait");
        assert_eq!(lines[0], "steps: beside the title's own: right, a Jog at 3.0 m/s: ours -20 ms, told 36 ms before the title's, which was there to read after 30");
        let line = beside.line().unwrap();
        assert!(line.starts_with("steps: beside the title's own; 38 of Walk, ours -20 ms (-20 to -12), told 24 ms before, the title's to read after 15; 47 of Jog, "), "{line}");
        assert!(line.ends_with("; alone 11 of ours, 11 of the title's"), "{line}");
        assert_eq!((beside.line(), beside.pairs[2].len()), (None, 0));
    }

    #[test]
    fn the_faster_the_harder() {
        assert_eq!(felt(1.5, 0.8, true).0, Gait::Sneak);
        let usual = |pace: f32| felt(pace, 0.35 + 0.3 * pace, false);
        assert_eq!([1.4, 3.1, 6.5].map(|p| usual(p).0), [Gait::Walk, Gait::Jog, Gait::Sprint]);
        let hard: Vec<f32> = (0..90).map(|i| usual(i as f32 / 10.0).1).collect();
        assert!(hard.windows(2).all(|w| w[0] <= w[1] && w[1] - w[0] < 0.02), "{hard:?}");
        assert!((hard[15] - WALK).abs() < 1e-3 && (hard[32] - JOG).abs() < 1e-3 && (hard[80] - SPRINT).abs() < 1e-3);
        assert!(felt(6.0, 9.0, false).1 <= SPRINT * 1.151 && felt(1.5, 0.0, false).1 >= WALK * 0.849);
        assert!(felt(2.0, 1.0, true).1 < 0.05, "barely there");
    }

    /// Mock game in which the player moves as in `way`: results of the natives at the time in `clock`, and the number
    /// of calls.
    fn game(way: Way, clock: &'static AtomicU64, asked: &'static AtomicU64, yes: &'static [u64], no: &'static [u64]) -> Api {
        crate::vh::fake::game(Box::new(move |id, cells| {
            asked.fetch_add(1, Relaxed);
            let t = f32::from_bits(clock.load(Relaxed) as u32);
            let (body, feet) = way.at(t);
            let place = |p: Place| Some([u64::from(p[0].to_bits()) | u64::from(p[1].to_bits()) << 32, u64::from(p[2].to_bits())]);
            match id {
                PLAYER_PED_ID => Some([7, 9]),
                _ if id != PLAYER_PED_ID && no.contains(&id) => Some([0; 2]),
                BONE_INDEX => Some([u64::from(FEET.contains(&cells[2]) && !no.contains(&cells[2])) * 40, 0]),
                COORDS => place(body),
                BONE_COORDS => place(feet[usize::from(cells[2] == FEET[1])]),
                FRAME_TIME => Some([u64::from((clock.load(Relaxed) >> 32) as u32), 0]),
                GAME_CAM => Some([1, 0]),
                _ => Some([u64::from(yes.contains(&id)), 0]),
            }
        }))
    }

    /// While one foot comes down, the other leg begins to move: one stride per step, each leg in turn, about half a step before its
    /// own contact. A player who starts to walk is recognized as the first foot leaves the ground; standing and swimming have none.
    #[test]
    fn each_leg_pushes_through_the_water_in_turn() {
        static CLOCK: AtomicU64 = AtomicU64::new(0);
        static ASKS: AtomicU64 = AtomicU64::new(0);
        const WALK: Way = Way { steps: 1.9, pace: 1.1, ..STROLL };
        // The player stands for two seconds, walks for eight and stands again.
        let strides = |yes: &'static [u64]| {
            let api = game(WALK, &CLOCK, &ASKS, yes, &[]);
            let (mut watch, mut all, mut steps) = (Watch::NEW, Vec::new(), Vec::new());
            for i in 1..450 {
                let t = i as f32 / 40.0;
                CLOCK.store(u64::from((t - 2.0).clamp(0.0, 8.0).to_bits()) | u64::from((1.0f32 / 40.0).to_bits()) << 32, Relaxed);
                watch.strides = [None; 2];
                watch.look(&api, &mut |s, _| steps.push((t + s.after, s.right)));
                (0..2).filter_map(|leg| Some((t + watch.strides[leg]?, leg == 1))).for_each(|stride| all.push(stride));
            }
            (all, steps)
        };
        let (all, steps) = strides(&[]);
        assert!((14..=17).contains(&all.len()) && all.len().abs_diff(steps.len()) <= 1, "{all:.2?} {steps:.2?}");
        assert!(all.iter().all(|s| (2.0..10.4).contains(&s.0)) && all[0].0 < 2.6, "{all:.2?}");
        assert!(all.windows(2).all(|two| two[0].1 != two[1].1 && (0.3..0.8).contains(&(two[1].0 - two[0].0))), "{all:.2?}");
        // The leg that moves is the one whose foot comes down next.
        for (at, right) in &all[1..all.len() - 1] {
            let next = steps.iter().find(|s| s.0 > at + 0.05).unwrap();
            assert!(next.1 == *right && (0.3..0.7).contains(&(next.0 - at)), "{at}: {next:?}");
        }
        assert_eq!(strides(&[0xED6A_4B3D_621C_D89C]).0.len(), 0, "swimming");
    }

    /// Runs it for 20 s at 30 frames per second. Returns the reported steps, the counters, and the average number of
    /// native calls per frame.
    fn played(way: Way, yes: &'static [u64], no: &'static [u64]) -> (Vec<(f32, usize, Lands)>, Watch, f32) {
        static CLOCK: AtomicU64 = AtomicU64::new(0);
        static ASKS: AtomicU64 = AtomicU64::new(0);
        let api = game(way, &CLOCK, &ASKS, yes, no);
        let (mut watch, mut told) = (Watch::NEW, Vec::new());
        ASKS.store(0, Relaxed);
        for i in 1..600 {
            let t = i as f32 / 30.0;
            CLOCK.store(u64::from(t.to_bits()) | u64::from((1.0f32 / 30.0).to_bits()) << 32, Relaxed);
            watch.look(&api, &mut |s, _| told.push((t + s.after, usize::from(s.right), Lands { after: s.after, pace: s.hard, fall: 0.0 })));
        }
        (told, watch, ASKS.load(Relaxed) as f32 / 599.0)
    }

    /// A player who leaves a vehicle at 17 m/s and stays on their feet: time of each contact, the right foot first (s),
    /// and the player's speed at that time (m/s).
    const EXIT: [(f32, f32); 10] = [(0.0, 17.2), (0.12, 15.0), (0.32, 8.7), (0.52, 5.2), (0.77, 5.0), (1.07, 5.0), (1.34, 4.9), (1.64, 2.7), (2.20, 1.0), (2.90, 0.6)];

    /// Positions of the player's centre and feet at the time `t` after that exit, with speeds multiplied by `part`.
    fn exit(t: f32, part: f32) -> (Place, [Place; 2]) {
        let speed = |t: f32| {
            let w = EXIT.windows(2).find(|w| t < w[1].0).unwrap_or(&EXIT[8..]);
            part * (w[0].1 + (w[1].1 - w[0].1) * ((t - w[0].0) / (w[1].0 - w[0].0)).min(1.0))
        };
        let x = |t: f32| 800.0 + (0..(t * 1000.0) as usize).map(|ms| speed(ms as f32 / 1000.0) / 1000.0).sum::<f32>();
        let feet = [0, 1].map(|foot| {
            let of = |t: &f32| x(*t) + 0.15;
            let contacts: Vec<f32> = EXIT.iter().enumerate().skip(1).filter(|(k, _)| k % 2 == foot).map(|(_, e)| e.0).collect();
            let last = contacts.iter().rfind(|c| **c <= t);
            let Some(next) = contacts.iter().find(|c| **c > t) else { return [of(last.unwrap()), 0.1, 0.09] };
            // The foot rests for 90 ms after each contact, then moves to the next one.
            let (from, start) = last.map_or((x(0.0), 0.0), |l| (of(l), l + 0.09));
            let p = ((t - start) / (next - start)).max(0.0);
            [from + (of(next) - from) * p * p * (3.0 - 2.0 * p), 0.1, 0.09 + 0.22 * (PI * p.powf(0.8)).sin().max(0.0)]
        });
        ([x(t), 0.0, 0.98], feet)
    }

    /// The first contact after leaving a fast vehicle is a landing by the speed at the exit; the steps after it are
    /// heavy, less so the slower the player gets, and normal at last. From a slow vehicle, and without one, all steps
    /// are normal.
    #[test]
    fn steps_after_leaving_a_fast_vehicle_are_heavy() {
        let _one = crate::haptics::feet::tests::one();
        crate::settings::read_for_tests("haptics_feel = clear\r\n");
        for rate in [30.0, 60.0, 144.0] {
            for (carried, part) in [(true, 1.0), (true, 1.5), (true, 0.2), (false, 1.0)] {
                crate::haptics::body::taken();
                let mut watch = Watch { known: [true; 2], ..Watch::NEW };
                watch.says[CAMERA] = true;
                watch.momentum.carried = carried;
                let (mut heavy, mut normal) = (vec![], vec![]);
                for i in 1..(3.2 * rate) as usize {
                    let t = i as f32 / rate;
                    let (body, feet) = exit(t, part);
                    watch.walk(1.0 / rate, body, feet, &mut |_, _| normal.push(t));
                    heavy.extend(crate::haptics::body::taken().into_iter().map(|s| (t + s.after, s)));
                }
                let told = format!("{rate}, {carried}, {part}: {heavy:?}, normal at {normal:?}");
                if !carried || part < 0.5 {
                    assert!(heavy.is_empty() && normal.len() >= 4, "{told}");
                    continue;
                }
                assert!((5..=7).contains(&heavy.len()) && heavy[0].0 < 0.35 && heavy[0].1.first && heavy[0].1.hard > 0.9, "{told}");
                assert!(heavy[1..].iter().all(|h| !h.1.first) && heavy[1..].windows(2).all(|w| w[1].1.hard <= w[0].1.hard + 0.06 && w[1].1.right != w[0].1.right), "{told}");
                assert!(heavy.last().unwrap().1.hard < 0.45 && normal.iter().all(|t| *t > heavy.last().unwrap().0), "{told}");
            }
        }
        crate::settings::to_default(crate::settings::HAPTICS_FEEL);
    }

    /// After a parachute the same applies; a fall that lasts longer than the period, or a stop, ends it.
    #[test]
    fn a_parachute_counts_like_a_vehicle() {
        let mut m = Momentum::NEW;
        m.step(0.0, true, 14.0);
        assert_eq!(m.lands(0.0, 14.0), None, "still under it");
        m.step(0.1, false, 15.7);
        assert_eq!(m.lands(0.2, 15.0), Some((true, 1.0)));
        assert!(m.lands(0.5, 8.5).is_some_and(|(first, hard)| !first && (0.8..0.9).contains(&hard)));
        assert_eq!([m.lands(0.9, 2.0), m.lands(1.0, 6.0)], [None; 2], "slowed down once: normal from then on");
        m.step(5.0, true, 14.0);
        m.step(5.1, false, 14.0);
        assert_eq!(m.lands(7.8, 9.0), None, "too late");
    }

    /// The speed of a player who has just left a fast vehicle is measured from the second frame on.
    #[test]
    fn a_fast_start_is_no_teleport() {
        let mut feet = Feet::NEW;
        for i in 0..4 {
            let x = 30.0 * i as f32 / 30.0;
            feet.step(1.0 / 30.0, [x, 0.0, 1.0], [[x, 0.1, 0.1], [x, -0.1, 0.1]], true);
        }
        assert!((along(feet.before(0.0).unwrap().pace) - 30.0).abs() < 0.1 && feet.n == 4);
    }

    /// A single test, as the mock game has shared state.
    #[test]
    fn asked_of_the_game() {
        let _one = crate::haptics::feet::tests::one();
        let (told, watch, asks) = played(RUN, &[], &[]);
        let (missed, wrong, late) = judge(&RUN.touches(20.5), &told, 1.5, 19.5);
        assert!((missed, wrong) == (0, 0) && late[2] < 40.0, "{missed} missed, {wrong} wrong, late {late:?}");
        assert!(asks < 7.6, "{asks} questions a frame");
        let line = watch.told.line(20.0).unwrap();
        println!("{line}");
        assert!(line.contains("27 left, 27 right, 0.37 s between them, at 3.1 m/s") && line.contains("walk 0, jog 54, sprint 0") && line.contains("not told: none"), "{line}");
        assert!(told.iter().all(|s| (0.17..0.24).contains(&s.2.pace)));
        // Only the right foot is available: the left step is generated between two right ones.
        let (told, watch, _) = played(RUN, &[], &[45454]);
        let (missed, wrong, _) = judge(&RUN.touches(20.5), &told, 2.5, 19.5);
        assert!(watch.known == [false, true] && missed + wrong <= 1, "{missed} missed, {wrong} wrong");
        // Neither foot is available: no steps.
        assert!(played(RUN, &[], &[45454, 33646]).0.is_empty());
        // The title reports another activity of the player: each step is counted, none is passed on.
        for (i, (id, why)) in ASKED.iter().enumerate() {
            let yes: &'static [u64] = Box::leak(Box::new([*id]));
            let (told, watch, _) = played(RUN, yes, &[]);
            assert!(told.is_empty() && watch.told.not[*why as usize] > 40, "{i}: {told:?}");
        }
        let (told, watch, _) = played(RUN, &[], &[GAME_CAM]);
        assert!(told.len() <= 1 && watch.told.not[Why::Scene as usize] > 40);
        assert!(watch.told.line(20.0).unwrap().contains(" a scene;"));
        // In a cutscene with haptics the footfalls are found.
        let scene = crate::haptics::scenes::tests::a_felt_one();
        let (told, watch, _) = played(RUN, &[], &[GAME_CAM]);
        assert!(told.len() > 40 && watch.told.not[Why::Scene as usize] <= 1, "{}: {:?}", told.len(), watch.told.not);
        drop(scene);
        assert!(played(RUN, &[], &[GAME_CAM]).0.len() <= 1, "no cutscene");
        // The player creeps.
        let (told, watch, _) = played(CREEP, &[], &[]);
        assert!(told.len() > 20 && told.iter().all(|s| s.2.pace < 0.05) && watch.told.gaits[Gait::Sneak as usize] as usize == told.len());
    }
}
