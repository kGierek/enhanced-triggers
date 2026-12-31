//! Effects on R2 of the inflatables (the flamingo and the towring), which are paddled by hand while R2 is held. R2 is
//! air in rubber: soft at first and firmer towards the end of its travel, over the resistance that is configured for
//! these craft. On top of that, in half steps of the controller:
//!
//! - Strokes: as a hand pushes the water back, the resistance rises for a moment and falls slowly.
//! - Waves: it is lower while the craft sinks and higher while it is lifted.
//! - Contact: as the craft runs into something, it is soft, firm and soft again, once.
//!
//! The strokes are taken from the positions of the hands relative to the craft. Without them there are none. The script
//! reads the state in every frame; the effect is calculated when the triggers are queried, every few milliseconds.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Instant;

use crate::ammo::PLAYER_PED_ID;
use crate::craft::{GAP, Vector};
use crate::haptics::measure::{self, ON};
use crate::trigger::{Trigger, encode, strengths};
use crate::vh::Api;

// ---- The resistance --------------------------------------------------------

/// Resistance of each zone at the levels of the option, off to strong (half steps). At the end of the travel, where the
/// finger holds R2 for minutes, it stays light.
const RUBBER: [[u8; 10]; 4] = [[0; 10], [0, 0, 0, 1, 1, 1, 1, 2, 2, 2], [0, 0, 1, 1, 1, 2, 2, 2, 3, 3], [0, 1, 1, 2, 2, 2, 3, 3, 4, 4]];
/// What a stroke adds at its peak (half steps). R2 is held at the end of its travel, where a small change is not
/// perceptible.
const PUSH: [f32; 4] = [0.0, 6.0, 10.0, 12.0];
/// What a wave adds and takes away, by the class of the vertical speed (`LIFTS`).
const UP: [[i8; 4]; 4] = [[0; 4], [0, 1, 1, 1], [0, 1, 2, 2], [0, 1, 2, 3]];
const DOWN: [[i8; 4]; 4] = [[0; 4], [0, 1, 1, 2], [0, 1, 2, 3], [0, 2, 3, 4]];
/// Contact: no resistance, then this much more, then this much less. The end of each part (s).
const EMPTY: i8 = -16;
const FIRM: [i8; 4] = [0, 3, 4, 5];
const SOFT: i8 = -2;
const BOUNCE: [f64; 3] = [0.07, 0.19, 0.32];
/// Highest resistance in half steps.
const MOST: i8 = 16;
/// R2 counts as held above this position (0 to 255).
const HELD: u8 = 20;

/// The effect for R2. `base`: the resistance that is configured for these craft; `air`: from [`now`], in half steps.
pub(crate) fn rubber(base: Trigger, level: u8, air: i8) -> [u8; 11] {
    let (base, still) = (strengths(&encode(base)).map(|s| 2 * s as i8), RUBBER[usize::from(level.min(3))]);
    let zones = std::array::from_fn(|zone| {
        let still = base[zone].max(still[zone] as i8);
        if zone == 0 { still as u8 } else { (still + air).clamp(0, MOST) as u8 }
    });
    // Whole steps throughout: half steps reduce the power of the motors, which would change with each stroke.
    encode(Trigger::MultiFeedback(zones.map(|h| h.div_ceil(2))))
}

// ---- The hands -------------------------------------------------------------

/// A hand turns round once it has moved back by this much from the end of its path (m).
const TURN: f32 = 0.035;
/// A stroke: minimum travel of the hand to the front before it (m), and minimum speed of the hand as it moves back
/// (m/s). A slower one does not push the water.
const TRAVEL: f32 = 0.12;
const PUSHES: f32 = 0.15;
/// Strokes of both hands within this time (s) are one.
const TOGETHER: f64 = 0.2;
/// Farther from the craft (m), a position is not that of a hand on it.
const NEAR: f32 = 3.0;

/// Position relative to a craft (m): to its right, ahead and upwards. None if it is not on it.
fn relative(at: Vector, craft: Vector, [right, ahead]: [Vector; 2]) -> Option<Vector> {
    let ([a, b, c], [x, y, z]) = (right, ahead);
    let up = [b * z - c * y, c * x - a * z, a * y - b * x];
    let of = |axis: Vector| (0..3).map(|i| (at[i] - craft[i]) * axis[i]).sum::<f32>();
    let is = [of(right), of(ahead), of(up)];
    is.iter().all(|x| x.abs() < NEAR).then_some(is)
}

/// The movement of a hand along the craft.
#[derive(Clone, Copy)]
struct Hand {
    /// Whether it moves back; the ends of its present and of its previous movement (m); and when it was at the former.
    back: bool,
    end: f32,
    from: f32,
    at: f64,
    /// The last time and position.
    was: (f64, f32),
}

impl Hand {
    /// The first movement may be the end of one that was not seen, and is not a stroke.
    fn new(at: f64, y: f32) -> Self {
        Self { back: true, end: y, from: y, at, was: (at, y) }
    }

    /// Processes its position. Returns the travel of the movement before a stroke that begins now, and the time since
    /// the hand turned round.
    fn see(&mut self, at: f64, y: f32) -> Option<(f32, f64)> {
        let (dt, went) = (at - self.was.0, y - self.was.1);
        self.was = (at, y);
        let on = if self.back { self.end - y } else { y - self.end };
        if on >= 0.0 {
            (self.end, self.at) = (y, at);
        }
        if on > -TURN {
            return None;
        }
        let (travel, late) = ((self.end - self.from).abs(), at - self.at);
        *self = Self { back: !self.back, end: y, from: self.end, at, ..*self };
        (self.back && travel >= TRAVEL && -went >= PUSHES * dt as f32).then_some((travel, late))
    }
}

// ---- The craft -------------------------------------------------------------

/// Duration of the rise with a stroke and of its peak, and its longest fall (s); the fall as a share of the time between
/// two strokes; and the range of that time (s), of which the highest value applies to the first stroke.
const RISES: f64 = 0.03;
const STAYS: f64 = 0.08;
const FALLS: (f64, f64) = (0.45, 0.5);
const BETWEEN: [f64; 2] = [0.35, 0.9];
/// Force of a hand in the water relative to the blade of a paddle.
const HAND: f32 = 0.6;
/// Classes of the vertical speed (m/s); by how much it has to fall below the limit of a class to leave it; and the time
/// constant of its smoothing (s).
const LIFTS: [f32; 3] = [0.3, 0.7, 1.2];
const LEAVES: f32 = 0.1;
const SMOOTH: f32 = 0.1;
/// Contact: minimum time without any before it, minimum time since the last one that counted, and time around its
/// beginning in which the horizontal velocity has to change by at least `STOPS` (m/s).
const CLEAR: f64 = 0.4;
const APART: f64 = 0.8;
const AROUND: f64 = 0.2;
const STOPS: f32 = 0.5;

const LONG_AGO: f64 = -100.0;

/// State in one frame.
#[derive(Clone, Copy)]
struct Look {
    /// Time (s).
    at: f64,
    /// Velocity in the world (m/s).
    speed: Vector,
    /// Left and right hand, relative to the craft.
    hands: [Option<Vector>; 2],
    /// Whether the craft touches something.
    touches: bool,
}

/// What began in a frame, for the log.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Event {
    /// The hand, the travel before the stroke (m), the time since the hand turned round and since the last stroke (s).
    Stroke { hand: usize, travel: f32, late: f64, since: f64 },
    /// The change of the velocity (m/s).
    Bump(f32),
}

/// The last stroke: its time; its share of the resistance at the beginning, which is left from the one before; and the
/// time between the two (s).
#[derive(Clone, Copy)]
struct Stroke {
    at: f64,
    from: f64,
    between: f64,
}

struct Air {
    last: Option<Look>,
    hands: [Option<Hand>; 2],
    stroke: Stroke,
    /// Vertical speed, smoothed, and its class (negative: downwards).
    rises: f32,
    wave: i8,
    /// Horizontal velocity over the last moments; the last contact; the beginning of one whose force is not known yet;
    /// and the last one that counted.
    flat: VecDeque<(f64, [f32; 2])>,
    touched: f64,
    meets: Option<f64>,
    bump: f64,
}

impl Air {
    const NEW: Self = Self {
        last: None, hands: [None; 2], stroke: Stroke { at: LONG_AGO, from: 0.0, between: 0.0 }, rises: 0.0, wave: 0, flat: VecDeque::new(), touched: LONG_AGO, meets: None, bump: LONG_AGO,
    };

    /// Processes one frame.
    fn see(&mut self, look: Look) -> [Option<Event>; 2] {
        let was = self.last.replace(look).filter(|w| (0.0..GAP).contains(&(look.at - w.at)));
        let Some(was) = was else {
            *self = Self { last: Some(look), touched: if look.touches { look.at } else { LONG_AGO }, ..Self::NEW };
            return [None; 2];
        };
        self.waves(look.speed[2], (look.at - was.at) as f32);
        [self.strokes(look), self.meets(look)]
    }

    fn strokes(&mut self, look: Look) -> Option<Event> {
        let mut begins = None;
        for (hand, (known, place)) in self.hands.iter_mut().zip(look.hands).enumerate() {
            let Some([_, y, _]) = place else {
                *known = None;
                continue;
            };
            begins = known.get_or_insert(Hand::new(look.at, y)).see(look.at, y).map(|(travel, late)| (hand, travel, late)).or(begins);
        }
        let ((hand, travel, late), since) = (begins?, look.at - self.stroke.at);
        if since < TOGETHER {
            return None;
        }
        self.stroke = Stroke { at: look.at, from: self.stroke.now(look.at), between: since.clamp(BETWEEN[0], BETWEEN[1]) };
        Some(Event::Stroke { hand, travel, late, since })
    }

    fn waves(&mut self, up: f32, dt: f32) {
        self.rises += (up - self.rises) * (dt / (SMOOTH + dt));
        let class = |v: f32| LIFTS.iter().filter(|&&l| v >= l).count() as i8;
        let (fast, was) = (self.rises.abs(), if (self.rises < 0.0) == (self.wave < 0) { self.wave.abs() } else { 0 });
        let is = class(fast).max(class(fast + LEAVES).min(was));
        self.wave = if self.rises < 0.0 { -is } else { is };
    }

    fn meets(&mut self, look: Look) -> Option<Event> {
        let flat = [look.speed[0], look.speed[1]];
        self.flat.push_back((look.at, flat));
        while self.flat.front().is_some_and(|f| look.at - f.0 > AROUND) {
            self.flat.pop_front();
        }
        if look.touches {
            if look.at - self.touched > CLEAR && look.at - self.bump > APART {
                self.meets = Some(look.at);
            }
            self.touched = look.at;
        }
        let since = look.at - self.meets?;
        if since > AROUND {
            self.meets = None;
            return None;
        }
        let change = self.flat.iter().map(|(_, f)| (flat[0] - f[0]).hypot(flat[1] - f[1])).fold(0.0, f32::max);
        if change < STOPS {
            return None;
        }
        (self.meets, self.bump) = (None, look.at);
        Some(Event::Bump(change))
    }

    /// What is added to the resistance at this time (half steps).
    fn feel(&self, at: f64, level: u8) -> i8 {
        let level = usize::from(level.min(3));
        if level == 0 || self.last.is_none_or(|l| at - l.at > GAP) {
            return 0;
        }
        if let Some(part) = BOUNCE.iter().position(|&end| at - self.bump < end) {
            return [EMPTY, FIRM[level], SOFT][part];
        }
        let wave = usize::from(self.wave.unsigned_abs());
        let push = (self.stroke.now(at) * f64::from(PUSH[level])).round() as i8;
        push + if self.wave < 0 { -DOWN[level][wave] } else { UP[level][wave] }
    }
}

impl Stroke {
    /// Its share of the resistance at this time, 0 to 1.
    fn now(&self, at: f64) -> f64 {
        let (since, falls) = (at - self.at, FALLS.0.min(FALLS.1 * self.between));
        if since < RISES {
            self.from + (1.0 - self.from) * (since / RISES).max(0.0)
        } else {
            (1.0 - (since - RISES - STAYS).max(0.0) / falls).max(0.0)
        }
    }
}

// ---- Reading the state -----------------------------------------------------

/// GET_ENTITY_COORDS, GET_PED_BONE_INDEX and GET_PED_BONE_COORDS (as in steps.rs).
use crate::touch::COORDS;
const BONE_INDEX: u64 = 0x41A5_51CE_C0BD_72F7;
const BONE_COORDS: u64 = 0xBF17_94B1_E83F_8039;
/// Left and right hand, left and right foot (as in climb.rs). The feet are only recorded.
const BONES: [u64; 4] = [34606, 22798, 45454, 33646];

/// The threads of the triggers wait for this lock, so nothing is queried from the title while it is held.
static AIR: Mutex<Air> = Mutex::new(Air::NEW);
static RIDE: Mutex<Option<Ride>> = Mutex::new(None);

fn clock() -> f64 {
    static BEGAN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    BEGAN.get_or_init(Instant::now).elapsed().as_secs_f64()
}

fn level() -> u8 {
    crate::settings::felt(crate::settings::RUBBER)
}

/// The ride: the player, which bones are known, and the counters for the log.
struct Ride {
    me: [u64; 2],
    has: [bool; 4],
    told: Told,
}

/// Counters since the last log line: its time and the number of lines; frames, those with R2 held, those with the axes
/// of the craft, with both hands, and with contact; lowest and highest position of each bone, vertical speed of the
/// craft; and strokes and contacts that counted, with the sum of the times between the strokes.
struct Told {
    at: f64,
    lines: u32,
    frames: [u32; 5],
    paths: [[[f32; 2]; 3]; 4],
    rises: [f32; 2],
    events: [u32; 2],
    between: f64,
}

const NO_PATH: [f32; 2] = [f32::MAX, f32::MIN];

impl Told {
    fn new(at: f64, lines: u32) -> Self {
        Self { at, lines, frames: [0; 5], paths: [[NO_PATH; 3]; 4], rises: NO_PATH, events: [0; 2], between: 0.0 }
    }

    fn line(&self, at: f64) -> String {
        let [all, held, axes, hands, touches] = self.frames;
        let long = |[low, high]: [f32; 2]| if high < low { "-".to_owned() } else { format!("{low:.2}..{high:.2}") };
        let path = |bone: usize| self.paths[bone].map(long).join(" ");
        let [strokes, bumps] = self.events;
        let why = match () {
            _ if strokes > 0 => "",
            _ if axes == 0 => ": no axes of the craft",
            _ if hands == 0 => ": no hands near the craft",
            _ if (0..2).all(|b| self.paths[b][1][1] - self.paths[b][1][0] < TRAVEL) => ": the hands hardly move along the craft",
            _ => ": no quick movement back after one to the front",
        };
        format!(
            "{:.1} s, {all} frames, R2 held {held}, axes {axes}, both hands {hands}, contact {touches}; right/ahead/up: left hand {}, right hand {}, left foot {}, right foot {}; vertical {} m/s; {bumps} bumps, {strokes} strokes, {:.2} s apart{why}",
            at - self.at, path(0), path(1), path(2), path(3), long(self.rises), self.between / f64::from(strokes.max(1)),
        )
    }
}

/// Diagnostic builds: writes a line to the log, up to 300 of them.
fn note(say: impl FnOnce() -> String) {
    static LINES: AtomicU32 = AtomicU32::new(0);
    if ON && LINES.fetch_add(1, Relaxed) < 300 {
        tracing::info!("TEST float: {}", say());
    }
}

/// Type of the records in the file of the measurements (measure.rs): the bones relative to the craft, its velocity and
/// height, then as bytes R2, contact, and what is added to the resistance.
const RECORD: u8 = 22;

/// Called by the script in every frame in which the player is in an inflatable. `speed`: its velocity in the world
/// (m/s).
pub(crate) fn poll(api: &Api, vehicle: [u64; 2], fresh: bool, speed: impl FnOnce() -> Vector) {
    if level() == 0 {
        return leaves();
    }
    let at = clock();
    let mut ride = RIDE.lock().unwrap_or_else(|e| e.into_inner());
    let there = [PLAYER_PED_ID, COORDS, BONE_INDEX, BONE_COORDS].map(|id| api.has(id));
    if fresh || ride.is_none() {
        let me = if there[0] { api.ask(PLAYER_PED_ID, &[]) } else { [0; 2] };
        let has = BONES.map(|bone| there == [true; 4] && me != [0; 2] && api.ask(BONE_INDEX, &[me[0], me[1], bone])[0] as i32 > 0);
        note(|| format!("the ride begins at level {}, resistance {}; natives {there:?}, bones {has:?}", level(), crate::settings::value(crate::settings::INFLATABLE)));
        *ride = Some(Ride { me, has, told: Told::new(at, 0) });
        *AIR.lock().unwrap_or_else(|e| e.into_inner()) = Air::NEW;
    }
    let Some(Ride { me, has, told }) = ride.as_mut() else { return };
    let axes = crate::craft::axes();
    let place = there[1].then(|| crate::touch::vector(api.ask(COORDS, &[vehicle[0], vehicle[1], 1])));
    let bones: [Option<Vector>; 4] = std::array::from_fn(|i| {
        if !has[i] || i > 1 && !ON {
            return None;
        }
        relative(crate::touch::vector(api.ask(BONE_COORDS, &[me[0], me[1], BONES[i], 0, 0])), place?, axes?)
    });
    // The craft may report the player as touching it.
    let (what, other) = crate::touch::touches(api, vehicle);
    let touches = what != crate::touch::Touches::Nothing && other != *me;
    let speed = speed();
    if !speed.iter().all(|v| v.abs() < 1000.0) {
        return;
    }
    let (events, air): ([Option<Event>; 2], i8) = {
        let mut air = AIR.lock().unwrap_or_else(|e| e.into_inner());
        (air.see(Look { at, speed, hands: [bones[0], bones[1]], touches }), air.feel(at, level()))
    };
    // The push in the grip on the side of the hand, also while R2 is released.
    if level() > 0 && crate::paddle::splashes() {
        for event in events.into_iter().flatten() {
            if let Event::Stroke { hand, .. } = event {
                crate::paddle::splash(hand, HAND);
            }
        }
    }
    if !ON {
        return;
    }
    let r2 = crate::pad::for_triggers().1[1];
    let seen = [true, r2 > HELD, axes.is_some(), bones[0].is_some() && bones[1].is_some(), touches];
    told.frames.iter_mut().zip(seen).for_each(|(n, is)| *n += u32::from(is));
    let wider = |range: &mut [f32; 2], x: f32| *range = [range[0].min(x), range[1].max(x)];
    for (path, bone) in told.paths.iter_mut().zip(bones) {
        path.iter_mut().zip(bone.into_iter().flatten()).for_each(|(range, x)| wider(range, x));
    }
    wider(&mut told.rises, speed[2]);
    for event in events.into_iter().flatten() {
        static STROKES: AtomicU32 = AtomicU32::new(0);
        match event {
            Event::Stroke { hand, travel, late, since } => {
                told.events[0] += 1;
                told.between += since.min(9.9);
                if STROKES.fetch_add(1, Relaxed) < 40 {
                    note(|| format!("stroke, {} hand, {travel:.2} m to the front before it, {:.0} ms after the turn, {since:.2} s after the last one, R2 {r2}", ["left", "right"][hand], 1000.0 * late));
                }
            }
            Event::Bump(change) => {
                told.events[1] += 1;
                note(|| format!("runs into {what:?}, velocity changed by {change:.1} m/s, R2 {r2}"));
            }
        }
    }
    let numbers = bones.iter().flat_map(|b| b.unwrap_or([f32::NAN; 3])).chain(speed).chain([place.map_or(f32::NAN, |p| p[2])]);
    let record: Vec<u8> = numbers.flat_map(f32::to_le_bytes).chain([r2, u8::from(touches), air as u8]).collect();
    measure::note(RECORD, &record);
    if at - told.at > if told.lines < 12 { 5.0 } else { 30.0 } {
        note(|| told.line(at));
        *told = Told::new(at, told.lines + 1);
    }
}

/// Called by the script when the player is not in an inflatable.
pub(crate) fn leaves() {
    if let Some(ride) = RIDE.lock().unwrap_or_else(|e| e.into_inner()).take() {
        *AIR.lock().unwrap_or_else(|e| e.into_inner()) = Air::NEW;
        note(|| format!("the ride ends; {}", ride.told.line(clock())));
    }
}

/// What is added to the resistance of R2 now (half steps); 0 while it is not held.
pub(crate) fn now(pulls: [u8; 2]) -> i8 {
    if pulls[1] <= HELD { 0 } else { AIR.lock().unwrap_or_else(|e| e.into_inner()).feel(clock(), level()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::{PI, TAU};

    /// A made-up ride: time of a stroke with both hands (s), travel of the hands (m), whether they alternate, until
    /// when they move (s), course (rad/s), pitch (rad) and vertical speed (m/s) at each time.
    #[derive(Clone, Copy)]
    struct Way {
        every: fn(f32) -> f32,
        travel: f32,
        alternate: bool,
        until: f32,
        turns: f32,
        pitch: f32,
        rises: fn(f32) -> f32,
    }

    const EVEN: Way = Way { every: |_| 1.2, travel: 0.5, alternate: false, until: 1e3, turns: 0.0, pitch: 0.0, rises: |_| 0.0 };

    /// Rides for so many seconds; returns the events with their times, and the strength that is felt in every step of
    /// 5 ms.
    fn rides(way: Way, fps: f64, seconds: f64, lost: fn(f32) -> bool, touches: fn(f32) -> bool, speed: fn(f32) -> f32) -> (Vec<(f64, Event)>, Vec<(f64, i8)>) {
        let (mut air, mut events, mut felt, mut phase, mut next) = (Air::NEW, Vec::new(), Vec::new(), 0.0f32, 0.0f64);
        for step in 0..(seconds * 200.0) as u32 {
            let at = f64::from(step) / 200.0;
            if at >= next {
                let t = at as f32;
                next += 1.0 / fps;
                phase += if t < way.until { TAU / (fps as f32 * (way.every)(t)) } else { 0.0 };
                let (course, craft) = (way.turns * t, [100.0 + 2.0 * t, -50.0, 1.0]);
                // The craft's axes, and the hands in the world.
                let (right, ahead) = ([course.cos(), -course.sin(), 0.0], [course.sin() * way.pitch.cos(), course.cos() * way.pitch.cos(), way.pitch.sin()]);
                let hands = [-1.0f32, 1.0].map(|side| {
                    let p = phase + if way.alternate && side > 0.0 { PI } else { 0.0 };
                    let along = 0.3 + 0.5 * way.travel * p.sin();
                    let hand: Vector = std::array::from_fn(|i| craft[i] + 0.5 * side * right[i] + along * ahead[i]);
                    relative(hand, craft, [right, ahead]).filter(|_| !lost(t))
                });
                let look = Look { at, speed: [speed(t), 0.0, (way.rises)(t)], hands, touches: touches(t) };
                events.extend(air.see(look).into_iter().flatten().map(|e| (at, e)));
            }
            felt.push((at, air.feel(at, 2)));
        }
        (events, felt)
    }

    fn paddles(way: Way, fps: f64, seconds: f64) -> (Vec<f64>, Vec<(f64, i8)>) {
        let (events, felt) = rides(way, fps, seconds, |_| false, |_| false, |_| 2.0);
        assert!(events.iter().all(|e| matches!(e.1, Event::Stroke { .. })));
        (events.iter().map(|e| e.0).collect(), felt)
    }

    #[test]
    fn soft_at_first_and_firmer_towards_the_end() {
        for level in 1..=3 {
            let zones = strengths(&rubber(Trigger::Off, level, 0));
            assert!(zones.windows(2).all(|z| z[0] <= z[1]) && zones[1] <= 1 && (1..=2).contains(&zones[9]), "{zones:?}");
            // A stroke is felt at any position but the very first; with a contact R2 has no resistance at all.
            let pushed = strengths(&rubber(Trigger::Off, level, PUSH[usize::from(level)] as i8));
            assert!((1..10).all(|z| pushed[z] >= zones[z] + 3 && pushed[z] <= 8), "{pushed:?}");
            assert_eq!(rubber(Trigger::Off, level, EMPTY), crate::feel::FREE);
        }
        // Over the resistances of the craft: at least as strong, and in whole or half steps throughout.
        for base in 1..=4 {
            let base = crate::trigger::paddle(base);
            let kinds: std::collections::BTreeSet<u8> = (-2..=8).map(|air| rubber(base, 2, air)[0]).collect();
            let (still, own) = (strengths(&rubber(base, 2, 0)), strengths(&encode(base)));
            assert!(kinds.len() == 1 && (0..10).all(|z| still[z] >= own[z]), "{base:?} {kinds:?}");
        }
    }

    /// One per movement of the hands, within the first quarter of the push, and none of the resistance is left before
    /// the next one.
    #[test]
    fn each_stroke_fills_it_and_it_comes_back() {
        for fps in [27.0, 60.0] {
            for every in [|_| 0.7, |_| 1.2, |_| 2.0] as [fn(f32) -> f32; 3] {
                let period = f64::from(every(0.0));
                let (strokes, felt) = paddles(Way { every, ..EVEN }, fps, 20.0);
                assert!((strokes.len() as f64 - 20.0 / period).abs() <= 1.5, "{fps} {period}: {strokes:?}");
                for at in &strokes {
                    // The hands are at the front after a quarter of each period.
                    let late = (at - 0.25 * period).rem_euclid(period);
                    assert!(late < 0.25 * period.min(1.2) + 0.05, "{fps} {period}: {late}");
                }
                for pair in strokes.windows(2) {
                    let of: Vec<i8> = felt.iter().filter(|f| f.0 > pair[0] && f.0 < pair[1]).map(|f| f.1).collect();
                    let top = of.iter().position(|&a| a == PUSH[2] as i8).expect("full");
                    assert!(of[top..].windows(2).all(|a| a[1] <= a[0] && a[0] - a[1] <= 1), "{of:?}");
                    assert!(of.ends_with(&[0; 5]), "{of:?}");
                }
            }
        }
    }

    #[test]
    fn hands_that_alternate_are_two_strokes_and_a_turn_or_a_slope_changes_nothing() {
        let both = paddles(EVEN, 30.0, 12.0).0.len();
        let each = paddles(Way { alternate: true, ..EVEN }, 30.0, 12.0).0.len();
        assert!(each.abs_diff(2 * both) <= 1, "{each} {both}");
        for (turns, pitch) in [(1.5, 0.0), (-0.6, 0.3), (0.0, -0.5)] {
            assert_eq!(paddles(Way { turns, pitch, ..EVEN }, 30.0, 12.0).0, paddles(EVEN, 30.0, 12.0).0);
        }
    }

    #[test]
    fn it_slows_down_with_the_hands_and_stops_with_them() {
        let (strokes, felt) = paddles(Way { every: |t| 0.8 + 0.1 * t, until: 10.0, ..EVEN }, 30.0, 20.0);
        let between: Vec<f64> = strokes.windows(2).map(|s| s[1] - s[0]).collect();
        assert!(strokes.len() > 5 && between.windows(2).all(|b| b[1] > b[0] - 0.04) && between.last() > between.first(), "{between:?}");
        assert!(strokes.iter().all(|&s| s < 10.1) && felt.iter().filter(|f| f.0 > 11.0).all(|f| f.1 == 0));
        // Hands that only hold on.
        assert!(paddles(Way { travel: 0.08, ..EVEN }, 60.0, 10.0).0.is_empty());
    }

    #[test]
    fn without_the_hands_there_are_no_strokes() {
        let (events, felt) = rides(EVEN, 30.0, 10.0, |_| true, |_| false, |_| 2.0);
        assert!(events.is_empty() && felt.iter().all(|f| f.1 == 0));
        let (events, _) = rides(EVEN, 30.0, 12.0, |t| t > 4.0 && t < 8.0, |_| false, |_| 2.0);
        assert!(events.iter().all(|e| e.0 < 4.01 || e.0 > 8.0) && events.iter().any(|e| e.0 > 8.0), "{events:?}");
        // A position that is not on the craft.
        assert_eq!(relative([0.0; 3], [100.0, 0.0, 0.0], [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]), None);
        assert_eq!(relative([f32::NAN; 3], [0.0; 3], [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]), None);
    }

    #[test]
    fn a_wave_lifts_the_finger_and_gives_way() {
        let sea = Way { until: 0.0, rises: |t| 1.0 * (TAU * t / 4.0).sin(), ..EVEN };
        for fps in [27.0, 60.0] {
            let (_, felt) = paddles(sea, fps, 12.0);
            let at = |t: f64| felt[(t * 200.0) as usize].1;
            assert_eq!([at(5.2), at(6.05), at(7.2), at(8.05)], [2, 0, -2, 0]);
            assert!(felt.windows(2).filter(|f| f[0].1 != f[1].1).count() <= 25, "it does not flicker");
        }
        let ripples = Way { rises: |t| 0.2 * (TAU * t / 1.5).sin(), ..sea };
        assert!(paddles(ripples, 30.0, 12.0).1.iter().all(|f| f.1 == 0));
    }

    /// Once per contact that stops the craft: soft, firm, soft.
    #[test]
    fn it_bounces_once() {
        let still = Way { until: 0.0, ..EVEN };
        for fps in [27.0, 60.0] {
            let (events, felt) = rides(still, fps, 6.0, |_| false, |t| t > 3.0, |t| if t < 3.02 { 2.0 } else { -0.4 });
            assert!(matches!(events[..], [(at, Event::Bump(by))] if (3.0..3.1).contains(&at) && by > 2.0), "{events:?}");
            let mut parts: Vec<i8> = felt.iter().map(|f| f.1).collect();
            parts.dedup();
            assert_eq!(parts, [0, EMPTY, FIRM[2], SOFT, 0]);
        }
        // Leaning on something without being stopped, and a change of speed without a contact.
        assert!(rides(still, 30.0, 6.0, |_| false, |t| t > 3.0, |_| 2.0).0.is_empty());
        assert!(rides(still, 30.0, 6.0, |_| false, |_| false, |t| if t < 3.0 { 2.0 } else { 0.0 }).0.is_empty());
    }

    /// In the pause menu the script does not run: what was felt last ends, and the ride begins anew after it.
    #[test]
    fn nothing_is_left_in_a_pause() {
        let mut air = Air::NEW;
        let look = |at: f64, up: f32| Look { at, speed: [0.0, 0.0, up], hands: [None; 2], touches: false };
        (0..60).for_each(|i| assert_eq!(air.see(look(f64::from(i) / 30.0, 1.0)), [None; 2]));
        assert_eq!([0, 1, 2, 3].map(|level| air.feel(2.0, level)), [0, 1, 2, 2]);
        assert_eq!(air.feel(2.0 + 2.0 * GAP, 2), 0);
        air.see(look(9.0, 0.0));
        assert_eq!(air.feel(9.0, 2), 0);
    }
}
