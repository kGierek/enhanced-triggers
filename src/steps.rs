//! The player's footsteps, for haptics/feet.rs: the title's pad haptics cover a jump and a landing, but
//! not walking or running (observed over 45 minutes of its mixer output). The player's two feet are
//! therefore tracked from the script every frame, and each footfall is reported.
//!
//! A foot counts as down once it rests on the ground after being lifted and moved. Where the contact can
//! be predicted from how the foot slows and falls, it is reported slightly in advance: at 30 frames per
//! second it would otherwise be felt too late.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use crate::ammo::PLAYER_PED_ID;
use crate::haptics::feet::{Gait, JOG, SNEAK, SPRINT, Step, WALK};
use crate::vh::Api;

type Place = [f32; 3];

/// `a` from `b`: the way between them, or how much faster.
fn less(a: Place, b: Place) -> Place {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// How fast over the ground.
fn along(v: Place) -> f32 {
    v[0].hypot(v[1])
}

/// Why a foot that came down is not told.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum Why {
    /// The foot barely moved: the player shifts weight from one leg to the other.
    Small,
    /// The same foot, just before.
    Soon,
    /// It stopped far above the ground.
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
    /// The camera is not controlled by the player: a scene is playing.
    Scene,
    Parachute,
    Exercise,
}
const WHYS: usize = Why::Exercise as usize + 1;
const NAMES: [&str; WHYS] = [
    "small", "too soon", "too high", "ragdoll", "falling", "in the air", "jumping", "climbing", "vaulting", "fighting", "swimming", "a scene", "parachute", "exercise",
];

/// How long a speed is taken over, at least (s): over less, the small shaking of a foot counts too much.
const SPAN: f32 = 0.016;
/// Frames kept: enough for [`SPAN`] twice at 240 a second.
const PAST: usize = 16;
/// The same foot is not down again before this (s), and does not leave the ground sooner than that.
const AGAIN: f32 = 0.15;
const RESTS: f32 = 0.08;
/// How far a foot has to go for a step (m), and how fast it has to be on the way (m/s), at least.
const FAR: f32 = 0.12;
const FAST: f32 = 0.6;
/// Further above where it usually comes down than this (m) it is not on the ground: a step of a stair and more.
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
    /// The middle of the time that the speeds are taken over.
    then: f64,
    pace: Place,
    paces: [Place; 2],
}

/// One foot.
#[derive(Clone, Copy)]
struct Foot {
    down: bool,
    /// Since when it is down, or up.
    since: f64,
    /// When it last came down (told or not).
    landed: f64,
    /// Since it is up: how far it went over the ground, and how fast it was at most.
    gone: [f32; 2],
    top: f32,
    /// How fast it fell in the last moment.
    fall: f32,
    /// Foot height relative to the body centre when the foot is down (NAN: not known yet), and its recent minimum.
    stood: f32,
    low: f32,
    /// How fast the ground under it would be, and since when it is that fast.
    ground: Place,
    steady: f64,
}

impl Foot {
    const NEW: Self = Self { down: true, since: 0.0, landed: -1.0, gone: [0.0; 2], top: 0.0, fall: 0.0, stood: f32::NAN, low: f32::NAN, ground: [0.0; 3], steady: 0.0 };
}

/// A foot that comes down in `after` seconds.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Lands {
    after: f32,
    /// Movement speed of the player and fall speed of the foot (m/s).
    pace: f32,
    fall: f32,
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

    /// How long the places took for the way `far` since the last ones.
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
struct Feet {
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
    const NEW: Self = Self { now: 0.0, past: [None; PAST], n: 0, late: Late::NEW, feet: [Foot::NEW; 2], ground: [0.0; 3], pace: 0.0 };

    /// The newest look at least `span` old, else the oldest.
    fn before(&self, span: f32) -> Option<&Look> {
        let looks = || (1..=PAST.min(self.n)).filter_map(|i| self.past[(self.n - i) % PAST].as_ref());
        looks().find(|l| self.now - l.at >= f64::from(span) - 1e-4).or_else(|| looks().last())
    }

    /// Nothing is known of how anything moved: both feet count as down.
    fn forget(&mut self) {
        (self.past, self.n) = ([None; PAST], 0);
        self.stand();
    }

    fn stand(&mut self) {
        for foot in &mut self.feet {
            (foot.down, foot.since, foot.gone, foot.top, foot.steady) = (true, self.now, [0.0; 2], 0.0, self.now);
        }
    }

    /// One frame later, by `dt` seconds of the game's: what became of each foot. `known`: whether the
    /// left one's place is.
    fn step(&mut self, dt: f32, body: Place, feet: [Place; 2], known: bool) -> [Option<Result<Lands, Why>>; 2] {
        let last = self.before(0.0).copied();
        let dt = self.late.step(dt, last.map_or(0.0, |l| size(less(body, l.body))));
        self.now += f64::from(dt);
        let all_there = |p: &Place| p.iter().all(|x| x.is_finite());
        if !all_there(&body) || !feet.iter().all(all_there) {
            self.forget();
            return [None; 2];
        }
        let jumped = last.is_some_and(|l| {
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
                // What the feet did over the ground before was none of it.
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
            // Where it stands, a moment after it came down.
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
        // It rests: so slow over the ground, up and down too, that it lies on it.
        let rest = (0.35 * pace).clamp(0.30, 1.2);
        let rests = speed.hypot(over[2]) < rest;
        // Or it will before another frame is there to tell. How fast it slows, and when it is at rest then.
        let slower = less(was.paces[i], self.ground);
        let slows = (along(slower) - speed) / ((look.then - was.then) as f32).max(1e-3);
        let since = (now - look.then) as f32;
        let stops = if slows > 1.0 { (speed - rest) / slows - since } else { f32::MAX };
        // And when it is where it stands, as fast as it falls.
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
        // It is down, told or not.
        let ago = (now - foot.landed) as f32;
        let fall = foot.fall;
        let (small, soon) = (far < FAR || foot.top < FAST, ago < AGAIN);
        (foot.down, foot.since) = (true, now + f64::from(after));
        if small {
            // Not even worth a word.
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

/// Returns the gait for the movement speed (m/s) and the resulting strength of a step, which is continuous
/// across gaits and higher for a foot that falls fast.
fn felt(pace: f32, fall: f32, ducks: bool) -> (Gait, f32) {
    let (gait, hard) = if ducks {
        (Gait::Sneak, SNEAK)
    } else {
        // Where each is in the middle of what it is.
        let between = [(0.4, 0.5 * WALK), (1.5, WALK), (3.2, JOG), (5.5, SPRINT)];
        let gait = if pace < 2.3 { Gait::Walk } else if pace < 4.4 { Gait::Jog } else { Gait::Sprint };
        let up = between.windows(2).find(|w| pace < w[1].0).map_or(SPRINT, |w| {
            let t = ((pace - w[0].0) / (w[1].0 - w[0].0)).max(0.0);
            w[0].1 + (w[1].1 - w[0].1) * t
        });
        (gait, up)
    };
    // A foot falls at some 0.5 m/s in a walk, at 2 in a sprint.
    let usual = 0.35 + 0.3 * pace;
    (gait, hard * (0.85 + 0.15 * (fall / usual).min(2.0)))
}

/// GET_PED_BONE_INDEX, GET_PED_BONE_COORDS (as in gym.rs), GET_ENTITY_COORDS.
const BONE_INDEX: u64 = 0x41A5_51CE_C0BD_72F7;
const BONE_COORDS: u64 = 0xBF17_94B1_E83F_8039;
const COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
/// GET_FRAME_TIME () -> seconds of game time: the player's feet move by game time, not by wall-clock time.
const FRAME_TIME: u64 = 0xEB31_C3C7_A18D_FDD6;
/// Left and right.
const FEET: [u64; 2] = [45454, 33646];
/// Below this speed (m/s) the player creeps: steps are as soft as when sneaking.
const CREEPS: f32 = 1.0;
/// What makes a step none, asked in turn: (ped) -> bool, by their names in the lists of ragetools' vi-natives.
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
/// The usual camera shows the game (ride.rs): not so in a scene.
const GAME_CAM: u64 = 0xB7CB_1BED_799F_158E;
/// All of them, the camera too, are asked once in this time (s).
const ROUND: f32 = 0.15;
const TURNS: usize = ASKED.len() + 1;

/// What was counted since the last line.
struct Told {
    since: Option<Instant>,
    frames: u32,
    steps: [u32; 2],
    gaits: [u32; 4],
    /// Time between two steps, in a row; how many such.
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

/// All of it for the player.
struct Watch {
    /// Whose feet, and whether the left one and the right one are there.
    who: [u64; 2],
    known: [bool; 2],
    feet: Feet,
    last: Option<Instant>,
    /// What was last asked, and what each said.
    turn: usize,
    due: f32,
    says: [bool; TURNS],
    /// The last step's time (s, as `Feet` counts), the last right one's, and when the left one is to be
    /// made up (where only the right one is known).
    stepped: f64,
    right: f64,
    owed: Option<f64>,
    told: Told,
    trace: Trace,
}

impl Watch {
    const NEW: Self = Self {
        who: [0; 2], known: [false; 2], feet: Feet::NEW, last: None, turn: 0, due: 0.0, says: [false; TURNS], stepped: -9.0, right: -9.0, owed: None, told: Told::NEW, trace: Trace::NEW,
    };

    /// Nobody walks: in a vehicle, or the option is off.
    fn rest(&mut self) {
        if self.last.take().is_some() {
            self.feet.forget();
            self.owed = None;
            self.say(true);
        }
    }

    /// The line, every 30 s and at the end.
    fn say(&mut self, over: bool) {
        let Some(since) = self.told.since else { return };
        let seconds = since.elapsed().as_secs_f32();
        if seconds >= 30.0 || over && seconds >= 5.0 {
            if let Some(line) = self.told.line(seconds) {
                tracing::info!("{line}, his places {} frames old", self.feet.late.is);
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
            self.says[ASKED.len()] = true;
            self.feet = Feet::NEW;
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
        // A vector is x and y in the first cell, z in the second.
        let place = |c: [u64; 2]| [c[0] as u32, (c[0] >> 32) as u32, c[1] as u32].map(f32::from_bits);
        let body = place(api.ask(COORDS, &[a, b, 1]));
        let right = place(api.ask(BONE_COORDS, &[a, b, FEET[1], 0, 0]));
        let left = if self.known[0] { place(api.ask(BONE_COORDS, &[a, b, FEET[0], 0, 0])) } else { right };
        // Of the game's time, which slows down with it; else by the clock.
        let game = if api.has(FRAME_TIME) { f32::from_bits(api.ask(FRAME_TIME, &[])[0] as u32) } else { 0.0 };
        let dt = if (0.0005..1.0).contains(&game) { game } else { gone };
        if dt <= 0.0 {
            return;
        }
        self.ask(api, who, dt);
        self.walk(dt, body, [left, right], tell);
    }

    /// The next of what makes a step none: each at its turn, so that a frame costs one or two.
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

    /// What the title says against a step now.
    fn against(&self) -> Option<Why> {
        let asked = ASKED.iter().zip(self.says).find(|(_, says)| *says).map(|(a, _)| a.1);
        asked.or((!self.says[ASKED.len()]).then_some(Why::Scene)).or(crate::chute::now().0.then_some(Why::Parachute)).or(crate::gym::busy().then_some(Why::Exercise))
    }

    fn walk(&mut self, dt: f32, body: Place, feet: [Place; 2], tell: &mut dyn FnMut(Step, Place)) {
        self.told.since.get_or_insert_with(Instant::now);
        self.told.frames += 1;
        let mut came = self.feet.step(dt, body, feet, self.known[0]);
        if !self.known[0] {
            came[0] = self.made_up(came[1]);
        }
        let mut told = [false; 2];
        for (i, came) in came.into_iter().enumerate() {
            let Some(came) = came else { continue };
            match came.and_then(|l| self.against().map_or(Ok(l), Err)) {
                Ok(lands) => {
                    told[i] = true;
                    let (gait, hard) = felt(lands.pace, lands.fall, lands.pace < CREEPS);
                    tell(Step { right: i == 1, gait, hard, after: lands.after, wet: false }, feet[i]);
                    self.count(i, gait, lands);
                }
                Err(why) => self.told.not[why as usize] += 1,
            }
        }
        self.trace.step(dt, &self.feet, told, self.feet.pace < CREEPS);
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

    /// The left foot where only the right one is known: half of the time between two right ones after it.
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

/// From the script, each frame: on foot, while the haptics play and the steps are wanted.
pub(crate) fn poll(api: &Api, driving: bool) {
    static WATCH: Mutex<Watch> = Mutex::new(Watch::NEW);
    let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    let there = || [PLAYER_PED_ID, BONE_INDEX, BONE_COORDS, COORDS].iter().all(|&id| api.has(id));
    if driving || !crate::haptics::plays() || crate::settings::haptics_footsteps() == 0.0 && (crate::settings::haptics_crunch() == 0.0 || crate::rain::lies() == 0.0) || !there() {
        return watch.rest();
    }
    let _timed = crate::cost::Timed::start(crate::cost::Site::Steps);
    let him = watch.who;
    watch.look(api, &mut |step, at| {
        let wet = crate::ground::wet(api, him, at);
        crate::haptics::feet::step(Step { wet, ..step });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::{PI, TAU};

    /// The same dice for everybody: 0 to 1.
    struct Dice(u32);
    impl Dice {
        fn roll(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            (self.0 >> 8) as f32 / 16_777_216.0
        }
        /// -1 to 1, mostly near 0.
        fn shake(&mut self) -> f32 {
            (self.roll() + self.roll() + self.roll()) / 1.5 - 1.0
        }
    }

    /// How somebody made up walks: steps a second, how fast (m/s), the part of its time that a foot is
    /// on the ground, how high the ankle is lifted (m) and how high it is as the heel or the ball touches,
    /// how much of the swing's speed is still there then, and what each step goes up (m).
    #[derive(Clone, Copy, Debug)]
    struct Way {
        steps: f32,
        pace: f32,
        stance: f32,
        lift: f32,
        heel: f32,
        late: f32,
        up: f32,
    }
    const STROLL: Way = Way { steps: 1.8, pace: 1.4, stance: 0.62, lift: 0.14, heel: 0.03, late: 0.12, up: 0.0 };
    const RUN: Way = Way { steps: 2.7, pace: 3.1, stance: 0.40, lift: 0.26, heel: 0.02, late: 0.25, up: 0.0 };
    const DASH: Way = Way { steps: 3.7, pace: 6.0, stance: 0.27, lift: 0.35, heel: 0.01, late: 0.3, up: 0.0 };
    const CREEP: Way = Way { steps: 1.4, pace: 0.9, stance: 0.66, lift: 0.09, heel: 0.01, late: 0.05, up: 0.0 };

    impl Way {
        /// Positions of the body centre and the feet after `t` seconds of the movement.
        fn at(&self, t: f32) -> (Place, [Place; 2]) {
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
                    // The heel comes down onto the sole; at the end it leaves first, and the ankle with it.
                    let sole = self.heel * (1.0 - (part * round / 0.05).min(1.0));
                    let off = ((p - 0.65) / 0.35).max(0.0).powi(2);
                    return [x(n) + 0.04 * off, side, z(n) + 0.09 + sole + self.lift * 0.45 * off];
                }
                let p = (part - self.stance) / (1.0 - self.stance);
                // From rest to rest, less what is still left of its speed at the end.
                let (from, to) = (x(n) + 0.04, x(n + 1.0));
                let smooth = p * p * (3.0 - 2.0 * p);
                let go = smooth + self.late * p * p * (p - 1.0);
                // Highest early on, then low over the ground, and down.
                let off = self.lift * 0.45;
                let arch = self.lift * (PI * p.powf(0.75)).sin().max(0.0).powf(1.2);
                [from + (to - from) * go, side, z(n) + (z(n + 1.0) - z(n)) * smooth + 0.09 + off * (1.0 - p).powi(2) + self.heel * p * p + arch * 0.8]
            });
            (body, feet)
        }

        /// When which foot touches the ground, up to `end`.
        fn touches(&self, end: f32) -> Vec<(f32, usize)> {
            let mut all: Vec<_> = (0..).map(|n| (n as f32 / self.steps, n % 2)).take_while(|x| x.0 < end).collect();
            all.remove(0);
            all
        }
    }

    /// `rate` frames a second for `end` seconds, no two as long as each other; each foot's place is up to
    /// `noise` (m) wrong. `off`: the places are those of the frame before the one
    /// whose time is told.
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

    /// Between two times: how many of the touches were missed, how many were told and are none, and how
    /// much later than it is each was told (ms; on average, a twentieth sooner than, a twentieth later than).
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

    /// 200 ways to go that nobody thought of, with feet that slide over the ground as those of games do.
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

    /// Up and back to nothing once in `every` seconds, for `long` of them.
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
    fn a_lift_or_a_boat_is_no_step_and_on_its_deck_he_walks() {
        for rate in RATES {
            // Up 20 m, with a start and a stop.
            let lift = |t: f32| 10.0 - 10.0 * (PI * ((t - 5.0) / 10.0).clamp(0.0, 1.0)).cos();
            let (_, told, _) = film(rate, 20.0, 0.002, 6, false, |t| (moved(MIDDLE, [0.0, 0.0, lift(t)]), STANDS.map(|p| moved(p, [0.0, 0.0, lift(t)]))));
            assert!(told.is_empty(), "a lift at {rate}: {told:?}");
            // A boat that sets off, to 12 m/s, and rolls.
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
            // Every 0.6 s one foot 0.25 m on, in 0.35 s, 6 cm high.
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
            // Standing: 600 m away, 3 m away, and back.
            let (_, told, _) = film(rate, 12.0, 0.002, 6, false, |t| {
                let to = [[0.0; 3], [600.0, -200.0, 30.0], [603.0, -200.0, 30.0], [0.0; 3]][(t / 3.0) as usize % 4];
                (moved(MIDDLE, to), STANDS.map(|p| moved(p, to)))
            });
            assert!(told.is_empty(), "at {rate}: {told:?}");
            // In the middle of a walk: it goes on, with one lost at most.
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
    fn he_starts_and_stops() {
        for rate in RATES {
            // Stands, walks for 5 s, stands: none after the last foot is down.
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

    /// Fake game in which the player moves as in `way`: native results at the time in `clock`, and the call count.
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

    /// 20 s of it at 30 frames a second: the steps told, the counts, and how much was asked a frame.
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

    /// One test: the made-up game is one for all.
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
        // Only the right foot is known: the left one between two of it.
        let (told, watch, _) = played(RUN, &[], &[45454]);
        let (missed, wrong, _) = judge(&RUN.touches(20.5), &told, 2.5, 19.5);
        assert!(watch.known == [false, true] && missed + wrong <= 1, "{missed} missed, {wrong} wrong");
        // Neither: nothing.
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
        // The player creeps.
        let (told, watch, _) = played(CREEP, &[], &[]);
        assert!(told.len() > 20 && told.iter().all(|s| s.2.pace < 0.05) && watch.told.gaits[Gait::Sneak as usize] as usize == told.len());
    }
}
