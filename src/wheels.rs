//! Collects the state of the vehicle and of a falling player as input for the haptics (haptics/wheels.rs). The script
//! samples the velocity once per frame; the state of the wheels is read in the title's vehicle update. Nothing is
//! collected while the haptics have no output or a feel other than "clear" is selected.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Instant;

use crate::abs::HANDBRAKE;
use crate::ammo::PLAYER_PED_ID;
use crate::ground::{Steps, Wheel, known};
use crate::haptics::feet::Ground;
use crate::haptics::revving::{Runs, Sort};
use crate::haptics::wheels::{BICYCLE, DRIVES, FLAT, FRONT, GRATED, Met, ON_FOOT, On, REAR, RIDGED, RIM, Rear, Rolls, Rubs, SHEET_METAL, SOLID, Side, Told, UNKNOWN, leaves, no_wheels, roll, tell, wanted};
use crate::haptics::Kind as Of;
use crate::haptics::nearby::{Pulse, What, tell as due};
use crate::pedals::BURST;
use crate::reflectors::Reflectors;
use crate::ride::{Kind, SPEED_VECTOR};
use crate::touch::{COORDS, Rubbing, Touches, vector};
use crate::vh::Api;

/// GET_ENTITY_FORWARD_VECTOR (entity) -> vector.
pub(crate) const FORWARD: u64 = 0xA44F_6468_DBED_263F;
type Vector = [f32; 3];

/// One sample: time (s), velocity (east, north, up; m/s), and horizontal direction of the front (east, north).
#[derive(Clone, Copy)]
struct Look {
    at: f64,
    speed: Vector,
    nose: [f32; 2],
}

/// Minimum interval over which a change of velocity is measured (s): one or two game frames.
const OVER: f64 = 0.028;
/// Change of velocity at which a jolt starts, and below which it ends (m/s). Braking and turning reach the first value
/// within one frame at 25 FPS: such weak jolts have no effect unless there is also a sound.
const JOLT: [f32; 2] = [0.5, 0.3];
/// Time during which a jolt may still increase (s), as a crash takes several of the title's steps and may extend over
/// two frames; and the time after which a continuing change counts as a new jolt (s).
const GROWS: f64 = 0.07;
const LASTS: f64 = 0.15;
/// Acceleration of free fall (m/s²). It is subtracted: otherwise a fall would count as a jolt, and the landing would be
/// lost within it.
const FALLING: f32 = 9.8;
/// Number of samples kept, sufficient for 240 FPS. After a gap of this length (s) the earlier samples are discarded.
const PAST: usize = 12;
const GAP: f64 = 0.25;

fn size(v: Vector) -> f32 {
    v[0].hypot(v[1]).hypot(v[2])
}

/// What the vehicle hit, from what it touches and from whether that gave way: the share of the speed towards it that
/// remains. Another vehicle moves along and a pole falls, a wall does not yield. `then`, `now`: velocities in world
/// coordinates.
fn met(touches: Touches, then: Vector, now: Vector) -> Met {
    let change = [0, 1, 2].map(|i| now[i] - then[i]);
    let into = |v: Vector| -(0..3).map(|i| v[i] * change[i]).sum::<f32>() / size(change).max(0.01);
    let [before, after] = [into(then), into(now)];
    let left = (before > 2.0).then(|| after / before);
    match (touches, left) {
        (Touches::Vehicle, _) => Met::Metal,
        // A large loss of speed, but more than half remains: the map contact may be the ground. Along a wall, only
        // little speed is lost at a time.
        (Touches::Map, Some(left)) if left > 0.5 && size(change) > 4.0 => Met::Unknown,
        (Touches::Map, _) => Met::Stone,
        (_, Some(left)) if left > 0.25 => Met::Metal,
        (_, Some(left)) if left < 0.12 => Met::Stone,
        // The vehicle was not moving towards it: something ran into the vehicle.
        (_, None) if before < -1.0 => Met::Metal,
        _ => Met::Unknown,
    }
}

/// Detects sudden changes of the velocity (jolts).
struct Jolts {
    past: Vec<Look>,
    /// The present jolt: start and the sample before it (None: no jolt), magnitude so far, and the reported values.
    since: Option<(f64, Look)>,
    most: f32,
    n: u32,
    jolt: Vector,
    met: Met,
    touched: bool,
}

impl Jolts {
    const NEW: Self = Self { past: Vec::new(), since: None, most: 0.0, n: 0, jolt: [0.0; 3], met: Met::Unknown, touched: false };

    /// Processes one sample. `touches` is only queried during a jolt.
    fn step(&mut self, now: Look, touches: impl FnOnce() -> Touches) {
        if self.past.last().is_some_and(|l| !(0.0..GAP).contains(&(now.at - l.at))) {
            (self.past, self.since) = (Vec::with_capacity(PAST), None);
        }
        // To the right, forward and up, relative to the direction of the front before the jolt.
        let change = |then: &Look| {
            let ([east, north, up], [x, y]) = ([0, 1, 2].map(|i| now.speed[i] - then.speed[i]), then.nose);
            let up = if up < 0.0 { (up + FALLING * (now.at - then.at) as f32).min(0.0) } else { up };
            [east * y - north * x, east * x + north * y, up]
        };
        if let Some(then) = self.past.iter().rev().find(|l| now.at - l.at >= OVER) {
            let is = size(change(then));
            if is > JOLT[0] && self.since.is_none_or(|(since, _)| now.at - since > LASTS) {
                (self.since, self.most, self.met, self.touched, self.n) = (Some((now.at, *then)), 0.0, Met::Unknown, false, self.n.wrapping_add(1).max(1));
            } else if !(is > JOLT[1]) {
                self.since = None;
            }
            if let Some((since, then)) = &self.since && now.at - since < GROWS {
                let all = change(then);
                if size(all) > self.most {
                    (self.most, self.jolt) = (size(all), all);
                }
                // Another vehicle, once detected, is kept as the object.
                if self.met != Met::Metal || !self.touched {
                    let it = touches();
                    self.touched |= it != Touches::Nothing;
                    self.met = if self.met == Met::Metal { self.met } else { met(it, then.speed, now.speed) };
                }
            }
        }
        if self.past.len() == PAST {
            self.past.remove(0);
        }
        self.past.push(now);
    }
}

/// Sample of the vehicle, or of the player on foot, at this time (s).
fn look(api: &Api, one @ [a, b]: [u64; 2], at: f64) -> Look {
    // In world coordinates, regardless of the orientation.
    let speed = vector(api.ask(SPEED_VECTOR, &[a, b, 0]));
    let nose @ [x, y, _] = if api.has(FORWARD) { vector(api.ask(FORWARD, &one)) } else { [0.0; 3] };
    let flat = x.hypot(y);
    // Unknown, or pointing straight up or down: north is assumed.
    let nose = if (0.9..1.1).contains(&size(nose)) && flat > 0.1 { [x / flat, y / flat] } else { [0.0, 1.0] };
    Look { at, speed, nose }
}

/// Measures how much slower the game's time runs than real time, from the title's two clocks (pace.rs), at intervals of
/// [`LOOKS`] (s).
struct Clock {
    at: f64,
    was: [u32; 2],
    slower: f32,
}
const LOOKS: f64 = 0.10;

impl Clock {
    const NEW: Self = Self { at: -9.0, was: [0; 2], slower: 0.0 };

    /// 0 at normal speed, 0.85 in the character's slow motion. Without the clocks, or if one of them jumps, normal
    /// speed is assumed.
    fn step(&mut self, api: &Api, now: f64) -> f32 {
        let since = now - self.at;
        if (0.0..LOOKS).contains(&since) {
            return self.slower;
        }
        let ids = [crate::pace::TIMER, crate::pace::UNSCALED];
        let is = if ids.iter().all(|&id| api.has(id)) { ids.map(|id| api.ask(id, &[])[0] as u32) } else { [0; 2] };
        let [game, real] = [0, 1].map(|i| is[i].wrapping_sub(self.was[i]));
        let pace = if (LOOKS..1.0).contains(&since) && (20..5000).contains(&real) && game < 5000 { game as f32 / real as f32 } else { 1.0 };
        (self.at, self.was) = (now, is);
        // A deviation by one frame is ignored.
        self.slower = if pace > 0.85 { 0.0 } else { 1.0 - pace };
        self.slower
    }
}

/// Time for which the fall speed is kept after the landing (s), until all of the title's sounds for it have begun.
const KEEPS: f64 = 0.35;

/// State kept from one frame to the next.
struct Seen {
    jolts: Jolts,
    /// Where the player was: [`DRIVES`] or [`ON_FOOT`].
    place: u32,
    /// Maximum fall speed (m/s) and its time (s); and the surface below: 0 (none in reach), [`SHEET_METAL`] or
    /// [`SOLID`].
    fell: (f32, f64),
    under: u32,
    /// Height of a player on foot at which the present descent began (m; NaN: unknown), and the speed downwards there (m/s).
    top: (f32, f32),
    clock: Clock,
    rubs: Rubbing,
    /// Time of the last query of the tyres (s).
    tyres: f64,
}
static SEEN: Mutex<Seen> = Mutex::new(Seen::NEW);
/// Detection of the surface below the player: minimum fall speed (m/s); distance from the player's centre to the feet,
/// with a small margin (m); and the time by which the fall is extrapolated (s), about three game frames.
const DOWN: f32 = 1.2;
const FEET: f32 = 1.25;
const SOON: f32 = 0.13;
/// Speed from which on the player descends (m/s).
const SINKS: f32 = 0.5;

impl Seen {
    const NEW: Self = Self { jolts: Jolts::NEW, place: 0, fell: (0.0, 0.0), under: 0, top: (0.0, 0.0), clock: Clock::NEW, rubs: Rubbing::NEW, tyres: -9.0 };

    /// Fall speed now or until a moment ago (m/s), from the present upward velocity.
    fn falls(&mut self, up: f32, now: f64) -> f32 {
        // The speed increases until the landing: the last value is the maximum.
        if -up >= self.fell.0 || !(0.0..KEEPS).contains(&(now - self.fell.1)) {
            self.fell = ((-up).max(0.0), now);
        }
        self.fell.0
    }

    /// The upward velocity (m/s) of a player on foot at the height `z` (m), limited to that of a fall over the height covered in this
    /// descent. The title's animation of a vault lowers the player by one metre at more than 9 m/s, a fall reaches 4.4 m/s over it.
    fn as_a_fall(&mut self, up: f32, z: f32) -> f32 {
        if !(up < -SINKS && z.is_finite()) {
            self.top = (z, (-up).max(0.0));
            return up;
        }
        let (top, began) = self.top;
        if !top.is_finite() { up } else { up.max(-(began * began + 2.0 * FALLING * (top - z).max(0.0)).sqrt()) }
    }

    /// One frame, in which the player drives `one` or is `one`. `fresh`: another entity than in the previous frame.
    fn step(&mut self, api: &Api, one: [u64; 2], place: u32, fresh: bool, now: f64) -> Option<Told> {
        if fresh || place != self.place {
            self.jolts.past.clear();
            (self.place, self.fell, self.tyres, self.top) = (place, (0.0, now), -9.0, (f32::NAN, 0.0));
            TYRES.store(NOT_KNOWN, Relaxed);
        }
        if place == DRIVES && !(0.0..LOOKS_AT_TYRES).contains(&(now - self.tyres)) {
            self.tyres = now;
            looks_at_tyres(api, one);
        }
        let mut look = look(api, one, now);
        if !look.speed.iter().all(|v| v.is_finite()) {
            return None;
        }
        if place == ON_FOOT && api.has(COORDS) {
            let [.., z] = vector(api.ask(COORDS, &[one[0], one[1], 1]));
            look.speed[2] = self.as_a_fall(look.speed[2], z);
        }
        let with = if place == DRIVES { self.rubs.finds(api, one, look.speed) } else { (Touches::Nothing, [0; 2]) };
        self.jolts.step(look, || with.0);
        let up = look.speed[2];
        let falls = self.falls(up, now);
        if place != ON_FOOT {
            return Some(Told { place, jolts: self.jolts.n, jolt: self.jolts.jolt, met: self.jolts.met as u32, falls, slower: self.clock.step(api, now), touched: self.jolts.touched.into(), rubs: self.rubs.step(api, one, look.speed, look.nose, with, now) });
        }
        // The surface is detected before the landing, and kept for as long as the fall speed.
        self.under = match (-up > DOWN).then(|| sheet_under(api, one, -up)).flatten() {
            Some(sheet) => if sheet { SHEET_METAL } else { SOLID },
            None if falls > DOWN => self.under,
            None => 0,
        };
        Some(Told { place, jolts: self.jolts.n, jolt: self.jolts.jolt, met: self.under, falls, slower: 0.0, touched: 0, rubs: Rubs::default() })
    }
}

/// State of the tyre at each corner of the vehicle (front left, front right, rear left, rear right) at the script's last
/// query, two bits each, with the values of haptics/tyres.rs; and whether the handbrake was on, which locks the rear
/// wheels.
static TYRES: AtomicU8 = AtomicU8::new(NOT_KNOWN);
static HANDBRAKED: AtomicBool = AtomicBool::new(false);
const NOT_KNOWN: u8 = u8::MAX;
/// Interval between two of these queries (s).
const LOOKS_AT_TYRES: f64 = 0.040;

fn by_corner(bits: u8) -> [u32; 4] {
    [0, 2, 4, 6].map(|shift| u32::from(bits >> shift & 3))
}

/// Queries the state of the tyre at each corner. The title numbers the wheels: 0 and 1 are the front ones, 2 to 5 the
/// others, with even numbers on the left. `two`: a vehicle with two wheels, whose rear one has a number from 1 on.
fn tyres(api: &Api, [a, b]: [u64; 2], two: bool) -> [u32; 4] {
    let burst = |wheel: u64, completely: u64| api.ask(BURST, &[a, b, wheel, completely])[0] & 0xFF != 0;
    let of = |wheels: &[u64]| wheels.iter().map(|&i| if !burst(i, 0) { 0 } else if burst(i, 1) { RIM } else { FLAT }).max().unwrap_or(0);
    if two {
        let [front, rear] = [of(&[0]), of(&[1, 2, 3, 4, 5])];
        [front, front, rear, rear]
    } else {
        [of(&[0]), of(&[1]), of(&[2, 4]), of(&[3, 5])]
    }
}

/// Queries the tyres and the handbrake for [`frame`].
fn looks_at_tyres(api: &Api, vehicle: [u64; 2]) {
    let now = if crate::settings::haptics_tyres() > 0.0 && api.has(BURST) { tyres(api, vehicle, matches!(crate::ride::kind(), Some(Kind::Motorcycle | Kind::Bicycle))) } else { [UNKNOWN; 4] };
    let bits = (0..4).fold(0, |all, i| all | (now[i] as u8) << (2 * i));
    let was = TYRES.swap(bits, Relaxed);
    if was != bits && bits != NOT_KNOWN && (was != NOT_KNOWN || bits != 0) {
        let [front_left, front_right, rear_left, rear_right] = now.map(|n| ["whole", "flat", "gone"][n as usize]);
        tracing::info!("wheels: tyres: front left {front_left}, front right {front_right}, rear left {rear_left}, rear right {rear_right}");
    }
    HANDBRAKED.store(api.has(HANDBRAKE) && api.ask(HANDBRAKE, &vehicle)[0] & 0xFF != 0, Relaxed);
}

/// Whether the surface below is sheet metal, at this fall speed (m/s). None: no surface in reach, or no answer.
fn sheet_under(api: &Api, player @ [a, b]: [u64; 2], fast: f32) -> Option<bool> {
    if !api.has(COORDS) {
        return None;
    }
    let at @ [.., z] = vector(api.ask(COORDS, &[a, b, 1]));
    if !at.iter().all(|x| x.is_finite()) {
        return None;
    }
    crate::cover::ground(api, at, z - FEET - SOON * fast.min(60.0), player).map(|(ground, _)| crate::ground::booms(ground))
}

/// Seconds since the first call.
fn now() -> f64 {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    BEGAN.get_or_init(Instant::now).elapsed().as_secs_f64()
}

fn sees(api: &Api, one: [u64; 2], place: u32, fresh: bool) {
    match SEEN.lock().unwrap_or_else(|e| e.into_inner()).step(api, one, place, fresh, now()) {
        Some(told) => tell(told),
        None => leaves(),
    }
}

fn plays() -> bool {
    crate::haptics::plays() && wanted()
}

/// Called by the script in each frame in which the player drives `vehicle`; `fresh`: another one than before.
pub(crate) fn poll(api: &Api, vehicle: [u64; 2], fresh: bool) {
    if plays() {
        sees(api, vehicle, DRIVES, fresh);
    } else {
        TYRES.store(NOT_KNOWN, Relaxed);
        leaves();
    }
}

/// Called by the script in each frame in which the player does not drive a vehicle.
pub(crate) fn on_foot(api: &Api) {
    let player = if plays() && [PLAYER_PED_ID, SPEED_VECTOR].iter().all(|&id| api.has(id)) { api.ask(PLAYER_PED_ID, &[]) } else { [0; 2] };
    if player == [0; 2] { leaves() } else { sees(api, player, ON_FOOT, false) }
}

/// Number of wheels that are read, in the title's order: the front ones first.
const WHEELS: usize = 4;
/// A wheel within this distance from the centre line (m) is that of a motorcycle and belongs to both hands.
const MIDDLE: f32 = 0.15;

/// Tracks the spring of a wheel, and detects when it is compressed abruptly (a knock).
#[derive(Clone, Copy)]
pub(crate) struct Spring {
    /// Time (s) and compression (m) of the latest samples, newest first.
    past: [(f64, f32); PAST],
    /// Start of the present compression (None: none); and time and size of the last knock.
    since: Option<f64>,
    last: (f64, f32),
    /// Minimum and maximum compression since the player entered this vehicle; a constant value is not a spring's.
    range: [f32; 2],
}

/// Compression by braking or turning, which is not a knock: a fixed amount (m), and an amount per second (m/s).
const SLOWLY: [f32; 2] = [0.005, 0.20];
/// Compression beyond that at which a knock reaches its maximum severity (m).
const HARDEST: f32 = 0.075;
/// Minimum time between two knocks (s), unless the second one is much harder.
const AGAIN: f64 = 0.12;
/// At high frame rates a knock extends over several frames: its end is waited for, but no longer than this (s).
const WHOLE: f64 = 0.020;
/// Minimum movement by which a spring is recognized (m).
const MOVES: f32 = 0.006;

impl Spring {
    pub(crate) const NEW: Self = Self { past: [(-9.0, 0.0); PAST], since: None, last: (-9.0, 0.0), range: [f32::MAX, 0.0] };

    /// One sample: the compression `is` of at most `stop` (m). Returns the severity (0 to 1) if it is a knock.
    pub(crate) fn step(&mut self, now: f64, is: f32, stop: f32) -> Option<f32> {
        let then = self.past.iter().copied().find(|p| now - p.0 >= OVER).filter(|p| now - p.0 < GAP);
        let (before, last) = self.past[0];
        self.past.rotate_right(1);
        self.past[0] = (now, is);
        self.range = [self.range[0].min(is), self.range[1].max(is)];
        let (at, was) = then?;
        let by = is - was;
        let more = by - SLOWLY[0] - SLOWLY[1] * (now - at) as f32;
        if !(more > 0.0) || now - self.last.0 < AGAIN && by < 1.5 * self.last.1 {
            self.since = None;
            return None;
        }
        let since = *self.since.get_or_insert(now);
        if is - last > 0.1 * by && now - since + (now - before) < WHOLE {
            return None;
        }
        (self.since, self.last) = (None, (now, by));
        let hard = (more / HARDEST).min(1.0).powf(0.6);
        // At the end stop, metal hits metal.
        Some(if stop > 0.0 && is >= 0.98 * stop { hard.max(0.8) } else { hard })
    }

    fn moves(&self) -> bool {
        self.range[1] - self.range[0] > MOVES
    }
}

/// Detects edges that are too low or too short to compress a spring abruptly: a grating, a drain cover, a joint, a low
/// kerb. There the height of the ground and with it the compression change at once, whereas the movements of the
/// vehicle itself continue steadily. On uneven ground such changes are constant: only those that clearly exceed the
/// average count.
struct Edges {
    /// Per wheel: time (s) and compression (m) of the last two samples, newest first; and time of the last edge (s).
    past: [[(f64, f32); 2]; WHEELS],
    last: [f64; WHEELS],
    /// Average jump of the springs on the present ground, over all wheels (m).
    usual: f32,
}

/// Minimum jump of an edge: a fixed amount (m); an amount for each second between two samples (m/s), as the vehicle
/// leans into a turn or starts to brake; and an amount for each metre covered in between (m), as the road rises. It
/// also has to be this many times larger than the average jump.
const EDGE: [f32; 3] = [0.005, 0.08, 0.006];
const STANDS_OUT: f32 = 3.5;
/// Time constant of that average (s).
const USUAL: f32 = 1.5;
/// Minimum time between two edges of the same wheel (s): both ends of a grating count as one.
const NEXT: f64 = 0.10;

impl Edges {
    const NEW: Self = Self { past: [[(-9.0, 0.0); 2]; WHEELS], last: [-9.0; WHEELS], usual: 0.0 };

    /// One sample of the wheel `i` at the speed `fast` (m/s). `is`: compression of its spring now (m; None: no contact
    /// with the ground); `was`: that in the title's previous step, if known. Returns the height of an edge (m), below 0
    /// if the ground drops.
    fn step(&mut self, i: usize, now: f64, fast: f32, was: Option<f32>, is: Option<f32>) -> Option<f32> {
        let (Some(is), [(at, last), _]) = (is, self.past[i]) else {
            self.past[i] = [(-9.0, 0.0); 2];
            return None;
        };
        let since = now - at;
        if !(0.0..GAP).contains(&since) {
            self.past[i] = [(now, is); 2];
            return None;
        }
        // The title takes one or two steps per game frame. With two, the first one has not been sampled yet.
        let between = was.filter(|w| *w != last && *w != is).map(|w| (now - 0.5 * since, w));
        let mut high = 0.0f32;
        for (t, x) in between.into_iter().chain([(now, is)]) {
            let [(t1, x1), (t0, x0)] = self.past[i];
            let goes = if t1 > t0 { (x1 - x0) / (t1 - t0) as f32 } else { 0.0 };
            // The jump relative to the previous movement or to no movement, whichever is smaller: otherwise the
            // settling after a jump would count as another edge.
            let (dt, moved) = ((t - t1) as f32, x - x1);
            let more = moved - goes * dt;
            let by = if moved * more > 0.0 { if more.abs() < moved.abs() { more } else { moved } } else { 0.0 };
            let least = (EDGE[0] + (EDGE[1] + EDGE[2] * fast.abs()) * dt).max(STANDS_OUT * self.usual);
            self.usual += (by.abs().min(4.0 * self.usual + 0.004) - self.usual) * (dt / USUAL / WHEELS as f32).min(1.0);
            // After an edge the previous movement is assumed to continue: otherwise the end of the jump would count as
            // another edge.
            self.past[i] = if by.abs() > least { [(t, x), (t - 1.0, x - goes)] } else { [(t, x), (t1, x1)] };
            if by.abs() > least.max(high.abs()) {
                high = by;
            }
        }
        if high == 0.0 || now - self.last[i] < NEXT {
            return None;
        }
        self.last[i] = now;
        Some(high)
    }

    /// Whether a change of the compression (m) clearly exceeds the average on the present ground.
    fn stands_out(&self, by: f32) -> bool {
        by > STANDS_OUT * self.usual
    }
}

/// The usual unevenness of a paved road compresses the springs the harder the faster the vehicle is. Only what stands out
/// from that at the present speed is an event: a kerb, a hole, a grating. Speeds (m/s), and for each of them the minimum
/// severity of a knock and the minimum height of an edge (m).
const SPEEDS: [f32; 3] = [3.0, 8.0, 35.0];
const LEAST: [[f32; 2]; 3] = [[0.10, 0.005], [0.30, 0.015], [0.70, 0.035]];
/// The same at any higher speed for a wheel that has come onto another ground within this time (s), as at a kerb, a drain
/// cover or a joint.
const LEAST_THERE: [f32; 2] = [0.22, 0.010];
const THERE: f64 = 0.15;

/// A wheel in the air keeps its last ground for this time (s). After it, the wheel may have been torn off.
const KEEPS_GROUND: f64 = 2.0;

/// Step of the ground beside or on a paved one that is a kerb (m); the longest time without contact over which the slope before it counts (s);
/// and the minimum severity of a knock there, at any speed.
const KERB: std::ops::Range<f32> = 0.06..0.60;
const SLOPES: f64 = 0.12;
const LEAST_AT_A_KERB: f32 = 0.35;

/// The ground that a wheel has met lately.
#[derive(Clone, Copy)]
pub(crate) struct Comes {
    /// Type of the ground that it touched last (None: none within [`KEEPS_GROUND`]), and the time at which it came onto another one (s).
    kind: Option<u32>,
    since: f64,
    /// Time (s) and height (m) of its latest contacts, newest first; and the time at which it was at a kerb (s).
    past: [(f64, f32); PAST],
    kerbed: f64,
}

impl Comes {
    pub(crate) const NEW: Self = Self { kind: None, since: -9.0, past: [(-9.0, 0.0); PAST], kerbed: -9.0 };

    /// Whether the wheel is on unpaved ground, also while it is in the air for a moment.
    pub(crate) fn unpaved(&self) -> bool {
        self.kind.is_some_and(|kind| on(kind).loose())
    }

    /// One frame. Returns whether the wheel has just come onto another type of ground.
    pub(crate) fn step(&mut self, now: f64, w: &Wheel) -> bool {
        if w.touching {
            let was = self.kind.replace(w.kind).unwrap_or(w.kind);
            if was != w.kind {
                self.since = now;
            }
            // A pavement of the same material as the street is one as well, if the slope before it is known.
            let (step, slopes) = self.rises(now, w.at[2]);
            if KERB.contains(&step) && (slopes || was != w.kind) && !(on(was).loose() && on(w.kind).loose()) {
                self.kerbed = now;
            }
            self.past.rotate_right(1);
            self.past[0] = (now, w.at[2]);
        } else if now - self.past[0].0 > KEEPS_GROUND {
            self.kind = None;
        }
        now - self.since < THERE
    }

    /// By how much the ground has risen or fallen abruptly to this height (m): relative to the slope before or to level ground, whichever is
    /// less. On a slope the height changes by more than a kerb from frame to frame, but evenly. Also returned: whether that slope is known.
    fn rises(&self, now: f64, high: f32) -> (f32, bool) {
        let known = || self.past.iter().copied().filter(|p| p.0 >= 0.0);
        let Some((at, was)) = known().find(|p| now - p.0 >= OVER) else { return (0.0, false) };
        let before = known().find(|p| at - p.0 >= OVER).or(known().last()).filter(|p| p.0 < at && now - at < SLOPES && at - p.0 < SLOPES);
        let slope = before.map_or(0.0, |(then, height)| (was - height) / (at - then) as f32);
        let (by, more) = (high - was, high - was - slope * (now - at) as f32);
        (if by * more > 0.0 { by.abs().min(more.abs()) } else { 0.0 }, before.is_some())
    }

    /// Whether the wheel has just gone up or down a kerb.
    fn kerb(&self, now: f64) -> bool {
        now - self.kerbed < THERE
    }
}

/// Minimum severity of a knock and minimum height of an edge (m) at this speed (m/s). `there`: the wheel has just come onto
/// another ground.
pub(crate) fn least(fast: f32, there: bool) -> [f32; 2] {
    let from = usize::from(fast > SPEEDS[1]);
    let part = ((fast - SPEEDS[from]) / (SPEEDS[from + 1] - SPEEDS[from])).clamp(0.0, 1.0);
    [0, 1].map(|i| {
        let usual = LEAST[from][i] + (LEAST[from + 1][i] - LEAST[from][i]) * part;
        if there { usual.min(LEAST_THERE[i]) } else { usual }
    })
}

/// The type of ground on which the vehicle has been for a while, and since when all of its wheels but one have been on
/// another type (s). A wheel on any other type is beside the road or on something that crosses it.
struct Way {
    kind: u32,
    since: Option<f64>,
}
/// Time after which another type of ground is adopted (s).
const LONGER: f64 = 1.0;

impl Way {
    const NEW: Self = Self { kind: u32::MAX, since: None };

    fn step(&mut self, now: f64, wheels: &[Option<Wheel>; WHEELS]) {
        let on = || wheels.iter().flatten().filter(|w| w.touching).map(|w| w.kind);
        let many = |kind: u32| on().filter(|k| *k == kind).count();
        let Some(most) = on().max_by_key(|k| many(*k)).filter(|k| many(*k) >= on().count().min(WHEELS - 1)) else { return };
        if most == self.kind || self.kind == u32::MAX {
            (self.kind, self.since) = (most, None);
        } else if now - *self.since.get_or_insert(now) > LONGER {
            (self.kind, self.since) = (most, None);
        }
    }

    fn beside(&self, w: &Wheel) -> bool {
        w.touching && self.kind != u32::MAX && w.kind != self.kind
    }
}

/// What a ground means to a wheel beyond its kind.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum Special {
    /// Not looked up yet.
    Unknown,
    Nothing,
    /// The ridges of a rumble strip, or a joint in the road.
    Ridged,
    /// A rail of a railway, or the sleepers under it.
    Rail,
    Sleeper,
    /// Soil that belongs to a hard kind, such as the beds of a field that are covered with plastic film.
    Soil,
    /// An open metal grating, such as the deck of a bridge.
    Grating,
}
/// The kind that a wheel has on such soil: "dirt_dry".
const DIRT: u32 = 38;
/// More than the title has grounds.
const GROUNDS: usize = 1024;

/// Distance that a wheel has to cover on ridged ground until it is known to be on a rumble strip (m). A joint across the
/// road has the same effect in the title, but it is shorter, or a metal cover. The same for a metal grating: the ones over a drain are single
/// knocks.
const STRIP: f32 = 0.25;
const DECK: f32 = 1.20;

/// The rails that a wheel meets: the distance covered since it last was on one, and the length of that contact (m); and the
/// time of its end (s).
#[derive(Clone, Copy)]
struct Rails {
    since: f32,
    long: f32,
    left: f64,
}
/// Minimum distance between two rails (m). After a contact that was longer than the second value (m) the vehicle drives
/// along the rail: the wheel may get off it and on again, which counts as another one only after this time (s).
const APART_BY: f32 = 0.8;
const ALONG: f32 = 1.0;
const ON_AGAIN: f64 = 0.6;
/// Time after the last contact with a rail for which the vehicle is regarded as being on the tracks (s); and after that with
/// unpaved ground, for which wood is a sleeper in it and the title's own sounds of such ground may still begin.
const TRACKS: f64 = 1.5;
const UNPAVED: f64 = 0.5;
/// Distance for which the wheels of a side still count as being on the sleepers (m): in between they touch the ballast, a
/// rail, or one of the beams of a bridge.
const TIED: f32 = 2.0;

impl Rails {
    const NEW: Self = Self { since: 99.0, long: 0.0, left: -9.0 };

    /// One frame, in which the wheel has covered `way` (m). `on`: whether it was on a rail in the title's previous step, and
    /// whether it is on one now. Returns whether it has met another one.
    fn step(&mut self, now: f64, way: f32, on: [bool; 2]) -> bool {
        on.into_iter().fold(false, |met, on| self.one(now, 0.5 * way, on) || met)
    }

    fn one(&mut self, now: f64, way: f32, on: bool) -> bool {
        if !on {
            self.since += way;
            return false;
        }
        let another = self.since > 0.0 && self.since + way > APART_BY && (self.long < ALONG || now - self.left > ON_AGAIN);
        self.long = if another { 0.0 } else { self.long + way };
        (self.since, self.left) = (0.0, now);
        another
    }
}

/// Type of ground from the title's number of a surface type.
fn on(kind: u32) -> On {
    static EACH: LazyLock<[On; 256]> = LazyLock::new(|| std::array::from_fn(|kind| by_name(known(kind as u32))));
    EACH.get(kind as usize).copied().unwrap_or_default()
}

fn by_name((name, foot): (&str, Ground)) -> On {
    match foot {
        // These are paved with stones; asphalt and concrete count as a smooth street.
        Ground::Stone if ["brick", "paving", "stone", "stone_boulder", "stone_dirt"].contains(&name) => On::Cobbles,
        Ground::Stone | Ground::Cloth => On::Asphalt,
        Ground::Wood => On::Wood,
        Ground::Metal => On::Metal,
        Ground::Grass => On::Grass,
        Ground::Earth => On::Earth,
        Ground::Sand => On::Sand,
        Ground::Gravel => On::Gravel,
        Ground::Mud => On::Mud,
        Ground::Ice => On::Ice,
    }
}

/// Assumed depth of the snow where src/snow.rs has no data, 0 to 1: always the same at one place, and different for the
/// left and the right wheel.
fn depth(x: f32, y: f32) -> f32 {
    let one = |x: f32, y: f32, wide: f32| {
        let of = |i: f32, j: f32| {
            let h = (i as i32 as u32).wrapping_mul(0x27D4_EB2D) ^ (j as i32 as u32).wrapping_mul(0x1656_67B1);
            let h = (h ^ h >> 15).wrapping_mul(0x2C1B_3C6D);
            ((h ^ h >> 13) >> 8) as f32 / 16_777_216.0
        };
        let (x, y) = (x / wide, y / wide);
        let (i, j) = (x.floor(), y.floor());
        let [u, v] = [x - i, y - j].map(|t| t * t * (3.0 - 2.0 * t));
        let row = |j: f32| of(i, j) + (of(i + 1.0, j) - of(i, j)) * u;
        row(j) + (row(j + 1.0) - row(j)) * v
    };
    0.6 * one(x, y, 34.0) + 0.4 * one(x + 911.0, y, 3.5)
}

/// Share of the ground that is covered by snow at a place, and the state of that snow (1: untouched, 0: compacted).
fn snow([x, y, z]: Vector, on: On) -> [f32; 2] {
    if let Some(lies) = crate::snow::at(x, y, z) {
        return [lies.cover, lies.press];
    }
    // It is only known whether snow lies at all: on roads it is compacted in places.
    let road = matches!(on, On::Asphalt | On::Cobbles | On::Wood | On::Metal);
    [crate::snow::lies(), if road { ((depth(x, y) - 0.35) / 0.3).clamp(0.0, 1.0) } else { 1.0 }]
}

/// Whether a wheel is in standing water, or in mud that is as deep.
fn wades(w: &Wheel) -> bool {
    const DEEP: [&str; 4] = ["mud_deep", "mud_underwater", "marsh_deep", "liquid_mud"];
    w.touching && (w.wet || DEEP.contains(&known(w.kind).0))
}

/// Distance ahead of a wheel at which the snow is queried (m), as below the wheel there is already its own track.
const AHEAD: f32 = 0.45;
/// The title's measure of sliding: a wheel holds up to the first value, and slides completely from the second one on.
/// The title does not reduce the grip on snow, where only small values occur: there, sliding starts at the third.
const SLIDES: [f32; 3] = [1.0, 2.0, 0.5];

/// A wheel is blocked, for example by damage, if it hardly turns although the vehicle moves: minimum speed of the
/// vehicle (m/s), maximum tread speed relative to it, and minimum duration (s). The title's measure of sliding has to
/// confirm it ([`SLIDES`], with the value for snow), in case the tread speed of a vehicle is read incorrectly. If it
/// stops while the player brakes, or within the time `FREES` (s) after that, it is locked by the brake.
const BLOCKED: (f32, f32, f64) = (1.5, 0.12, 0.03);
const FREES: f64 = 0.30;
/// Minimum position of the brake pedal that counts as braking (0 to 255).
const BRAKES: u8 = 25;

/// Speed below which a vehicle stands still (m/s).
const STANDS: f32 = 0.3;
/// Duration of one measurement of how fast the front wheels are turned (s), as the title may turn them in every other
/// frame only; and the highest plausible result (rad/s).
const TURNED_FOR: f64 = 0.030;
const FASTEST: f32 = 12.0;
/// Largest plausible angle of a front wheel by its direction (rad).
const TURNED_BY: f32 = 1.6;

/// How fast the front wheels are turned while the vehicle stands still, by the angle of the wheels themselves: at the end
/// stop they stand still however far the stick is moved.
#[derive(Clone, Copy)]
struct Steering {
    /// Start of the present measurement (s), and the angle at that time (rad, positive: to the right); and the result of
    /// the previous one (rad/s).
    since: Option<(f64, f32)>,
    fast: f32,
    /// Whether the title has given an angle of steering for this vehicle; as long as it is 0, the direction of the wheel in
    /// the vehicle is used instead.
    given: bool,
    /// Diagnostic builds only: time and angle at which the present turn began, and its highest speed; and whether it is a
    /// single front wheel.
    began: Option<(f64, f32)>,
    most: f32,
    one: bool,
}

impl Steering {
    const NEW: Self = Self { since: None, fast: 0.0, given: false, began: None, most: 0.0, one: false };

    /// Angle of a front wheel (rad, positive: to the right). `heads`: its direction in the vehicle, to the right and ahead.
    fn angle(&mut self, w: &Wheel, heads: [f32; 2]) -> f32 {
        self.given |= w.steered != 0.0;
        let heads = heads[0].atan2(heads[1]);
        if self.given || !heads.is_finite() || heads.abs() > TURNED_BY { w.steered } else { heads }
    }

    /// One frame. `angle`: mean angle of the front wheels; None: the vehicle moves, or it has no front wheel on the
    /// ground.
    fn step(&mut self, now: f64, angle: Option<f32>) -> f32 {
        let Some(angle) = angle else {
            (self.since, self.fast) = (None, 0.0);
            return 0.0;
        };
        let (at, was) = self.since.filter(|(at, _)| (0.0..GAP).contains(&(now - at))).unwrap_or_else(|| { self.fast = 0.0; (now, angle) });
        let measured = now - at >= TURNED_FOR;
        if measured {
            self.fast = Some(((angle - was) as f64 / (now - at)) as f32).filter(|fast| fast.abs() < FASTEST).unwrap_or(0.0);
        }
        self.since = Some(if measured { (now, angle) } else { (at, was) });
        self.fast
    }

    /// Diagnostic builds only: a line for the log at the end of each turn of at least 3 degrees.
    fn told(&mut self, now: f64) -> Option<String> {
        let (_, angle) = self.since?;
        if self.fast.abs() > 0.1 {
            self.began = self.began.or(self.since);
            self.most = self.most.max(self.fast.abs());
            return None;
        }
        let ((at, from), most) = (self.began.take()?, std::mem::take(&mut self.most));
        let [from, to] = [from, angle].map(f32::to_degrees);
        let (which, by) = (if self.one { "a single front wheel was" } else { "the front wheels were" }, if self.given { "angle of steering" } else { "direction of the wheel" });
        ((to - from).abs() >= 3.0).then(|| format!("{which} turned at a standstill for {:.2} s, from {from:.0} to {to:.0} degrees, {most:.2} rad/s at most, by the {by}", now - at))
    }
}

/// Lines logged by diagnostic builds: every half minute in a vehicle; when a wheel starts to slide; when a spring is
/// compressed abruptly; when a wheel runs over an edge; for each new type of ground; and when the front wheels were turned
/// at a standstill. Then the minimum interval (s) and the maximum number of each, 240 lines in total.
const HALF: usize = 0;
const SLIDE: usize = 1;
const KNOCK: usize = 2;
const EDGED: usize = 3;
const NEWS: usize = 4;
const STEERS: usize = 5;
const APART: [(f64, u32); 6] = [(30.0, 60), (10.0, 20), (10.0, 20), (3.0, 60), (0.0, 120), (0.5, 40)];

/// Diagnostic builds only, for the log: what the title reports about the wheels, and which part of it is used.
struct Notes {
    /// The present period: its duration (s of driving), the time of its last frame (s), the number of frames, and the
    /// longest interval between two of them (s).
    time: f64,
    last: f64,
    frames: u32,
    gap: f64,
    /// Seconds on each type of ground, for the front wheel on each side; and in snow, for the left one.
    on: [[f32; 256]; 2],
    snow: f32,
    /// Maximum of the title's measure of sliding, and the last time (s) at which a wheel slid; the minimum number of
    /// wheels read, and of those whose tread speed was known.
    slid: f32,
    held: f64,
    read: [usize; 2],
    /// For each kind of line: time of the last one (s), and their number; and the ground numbers already logged.
    lines: [(f64, u32); APART.len()],
    grounds: [u32; 120],
}

impl Notes {
    const NEW: Self = Self { time: 0.0, last: 0.0, frames: 0, gap: 0.0, on: [[0.0; 256]; 2], snow: 0.0, slid: 0.0, held: 0.0, read: [WHEELS; 2], lines: [(0.0, 0); APART.len()], grounds: [u32::MAX; 120] };

    /// Whether a line of this kind may be logged now; if so, it is counted.
    fn has_room(&mut self, sort: usize, now: f64) -> bool {
        let ((at, n), (apart, most)) = (self.lines[sort], APART[sort]);
        let room = n < most && (n == 0 || now - at >= apart);
        if room {
            self.lines[sort] = (now, n + 1);
        }
        room
    }

    /// One frame: the front wheel of each side if it touches the ground, all wheels, the snow under the left front
    /// wheel, the springs, and whether these are used. Returns the lines to be logged.
    fn frame(&mut self, now: f64, fronts: [Option<Wheel>; 2], wheels: &[Option<Wheel>; WHEELS], treads: [f32; WHEELS], snow: f32, (springs, by_them): (&[Spring; WHEELS], bool)) -> [Option<String>; 2] {
        let since = now - self.last;
        self.last = now;
        // Not after a pause of the game, or after a time without a vehicle.
        if (0.0..GAP).contains(&since) {
            (self.time, self.gap, self.frames) = (self.time + since, self.gap.max(since), self.frames + 1);
            for (on, w) in self.on.iter_mut().zip(fronts) {
                if let Some(w) = w {
                    on[w.kind.min(255) as usize] += since as f32;
                }
            }
            self.snow += if snow > 0.3 { since as f32 } else { 0.0 };
        }
        let there = wheels.iter().flatten().count();
        self.read = [self.read[0].min(there), self.read[1].min(treads.iter().filter(|t| t.is_finite()).count())];
        let slides = wheels.iter().enumerate().filter_map(|(i, w)| w.filter(|w| w.touching).map(|w| (i, w))).max_by(|a, b| a.1.slides.total_cmp(&b.1.slides));
        let slides = slides.and_then(|(i, w)| {
            self.slid = self.slid.max(w.slides);
            let held = now - self.held;
            self.held = if w.slides > SLIDES[0] { now } else { self.held };
            (w.slides > SLIDES[0] && held > 0.5 && self.has_room(SLIDE, now)).then(|| {
                format!("wheel {i} at {:.1?} m slides: {:.2} by the game's measure, slip {:.2?}, tread {:.1}, pace {:.1?} m/s, on {}", w.place, w.slides, w.slip, treads[i], w.pace, known(w.kind).0)
            })
        });
        let half = (self.time >= APART[HALF].0 && self.has_room(HALF, now)).then(|| {
            let [left, right] = self.on.each_ref().map(|on| {
                let mut each: Vec<_> = (0u32..).zip(on).filter(|(_, s)| **s >= 0.5).collect();
                each.sort_by(|a, b| b.1.total_cmp(a.1));
                each.iter().take(4).map(|(kind, s)| format!("{} {s:.0} s", known(*kind).0)).collect::<Vec<_>>().join(", ")
            });
            let moved: Vec<_> = springs.iter().filter(|s| s.range[1] >= s.range[0]).map(|s| format!("{:.3}-{:.3}", s.range[0], s.range[1])).collect();
            let ([read, turn], stop) = (self.read, wheels.iter().flatten().map(|w| w.stop).fold(0.0, f32::max));
            format!(
                "{:.0} s; the left one in front on {left}; the right one on {right}; {:.0} s in snow; slid {:.2} at most by the game's measure; springs {} of {stop:.3} m, {}gone by; {read} wheels read, {turn} treads; {} frames, the longest {:.0} ms",
                self.time, self.snow, self.slid, moved.join(" "), if by_them { "" } else { "not " }, self.frames, 1000.0 * self.gap
            )
        });
        if self.time >= APART[HALF].0 {
            *self = Self { last: self.last, held: self.held, lines: self.lines, grounds: self.grounds, ..Self::NEW };
        }
        [slides, half]
    }
}

/// Severity above which a knock is more than that of a reflector.
const FIRM: f32 = 0.30;

/// The wheels of the vehicle, from one frame to the next.
struct Wheels {
    vehicle: usize,
    springs: [Spring; WHEELS],
    edges: Edges,
    way: Way,
    /// State of each wheel in the title's previous step, if known.
    steps: [Steps; WHEELS],
    /// Contact point of each wheel in the previous frame, and the type of ground there.
    were: [Option<Vector>; WHEELS],
    stood: [Option<u32>; WHEELS],
    comes: [Comes; WHEELS],
    /// Last time at which a wheel was on unpaved ground (s).
    unpaved: f64,
    /// Time of the previous frame (s); what each ground is, by its number; and the distance that each wheel has covered on
    /// ridged ground or on a grating (m; None: it is on another one).
    then: f64,
    special: [Special; GROUNDS],
    ridged: [Option<(u32, f32)>; WHEELS],
    rails: [Rails; WHEELS],
    /// For each side: distance covered since one of its wheels was on a sleeper of a railway (m).
    tied: [f32; 2],
    /// Rotation speed of each wheel (rotations per second; NaN: unknown), since when it has not turned (s) and whether a
    /// brake locks it, and the last time at which the player used the brake and the handbrake (s).
    turns: [f32; WHEELS],
    still: [Option<(f64, bool)>; WHEELS],
    braked: [f64; 2],
    /// State of the tyre at each corner of the vehicle; and since when this vehicle has been read (s), as the state may
    /// still be that of the previous one for a moment.
    flat: [u32; 4],
    entered: f64,
    /// For each corner of the vehicle: number of knocks and severity of the last one; number of edges, height of the
    /// last one (m), and whether it is metal.
    knocks: [u32; 4],
    kerb: [u32; 4],
    hard: [f32; 4],
    over: [u32; 4],
    high: [f32; 4],
    metal: [u32; 4],
    /// Number of rails that the wheel there has met.
    met: [u32; 4],
    steering: Steering,
    reflectors: Reflectors,
    notes: Notes,
}

impl Wheels {
    const NEW: Self = Self {
        vehicle: 0, springs: [Spring::NEW; WHEELS], edges: Edges::NEW, way: Way::NEW, steps: [Steps { was: None, grounds: [0; 2], heads: [0.0; 2] }; WHEELS], were: [None; WHEELS], stood: [None; WHEELS], comes: [Comes::NEW; WHEELS], unpaved: -9.0,
        then: -9.0, special: [Special::Unknown; GROUNDS], ridged: [None; WHEELS], rails: [Rails::NEW; WHEELS], tied: [f32::MAX; 2], turns: [f32::NAN; WHEELS], still: [None; WHEELS], braked: [-9.0; 2], flat: [UNKNOWN; 4], entered: 0.0, knocks: [0; 4], hard: [0.0; 4], kerb: [0; 4], over: [0; 4], high: [0.0; 4], metal: [0; 4], met: [0; 4], steering: Steering::NEW, reflectors: Reflectors::NEW, notes: Notes::NEW,
    };

    /// One frame. `treads`: tread speed of each wheel (m/s; NaN: unknown). `snow`: see [`snow`]. Returns the state of
    /// the wheels, and whether that of the springs is reliable; None: the vehicle has no wheels.
    fn step(&mut self, vehicle: usize, wheels: &[Option<Wheel>; WHEELS], treads: [f32; WHEELS], now: f64, snow: impl Fn(Vector, On) -> [f32; 2]) -> Option<(Rolls, bool)> {
        if vehicle != self.vehicle {
            (self.vehicle, self.springs, self.were, self.stood) = (vehicle, [Spring::NEW; WHEELS], [None; WHEELS], [None; WHEELS]);
            (self.edges, self.way, self.still, self.steering, self.entered) = (Edges::NEW, Way::NEW, [None; WHEELS], Steering::NEW, now);
            (self.ridged, self.rails, self.tied, self.comes, self.unpaved) = ([None; WHEELS], [Rails::NEW; WHEELS], [f32::MAX; 2], [Comes::NEW; WHEELS], -9.0);
        }
        let since = now - std::mem::replace(&mut self.then, now);
        let since = if (0.0..GAP).contains(&since) { since as f32 } else { 0.0 };
        let all = || wheels.iter().enumerate().filter_map(|(i, w)| w.map(|w| (i, w)));
        if all().count() == 0 {
            return None;
        }
        let soil: [Option<Wheel>; WHEELS] = std::array::from_fn(|i| wheels[i].map(|w| if self.is(self.steps[i].grounds[0]) == Special::Soil { Wheel { kind: DIRT, ..w } } else { w }));
        let wheels = &soil;
        let all = || wheels.iter().enumerate().filter_map(|(i, w)| w.map(|w| (i, w)));
        self.way.step(now, wheels);
        for (i, w) in all() {
            let hard = self.springs[i].step(now, w.squeezed, w.stop).filter(|_| self.edges.stands_out(self.springs[i].last.1));
            let high = self.edges.step(i, now, w.pace[1], self.steps[i].was, w.touching.then_some(w.squeezed));
            // A metal plate or a grating in a street counts as an edge even if it is level.
            let metal = |kind: Option<u32>| kind.map(|k| on(k) == On::Metal);
            let [was, is] = [metal(self.stood[i]), metal(w.touching.then_some(w.kind))];
            let plate = (was.is_some() && is.is_some() && was != is && now - self.edges.last[i] >= NEXT).then_some(EDGE[0]);
            self.stood[i] = w.touching.then_some(w.kind);
            let [is_on, was_on] = self.steps[i].grounds.map(|g| w.touching && self.is(g) == Special::Rail);
            if self.rails[i].step(now, w.pace[1].hypot(w.pace[0]) * since, [was_on, is_on]) {
                Self::corners(&w).for_each(|corner| self.met[corner] = self.met[corner].wrapping_add(1));
            }
            // A reflector is only a click (haptics/nearby.rs), and neither an edge nor a light knock.
            let click = self.reflectors.crossed(i, now);
            let (hard, high, plate) = if click { (hard.filter(|h| *h > FIRM), None, None) } else { (hard, high, plate) };
            let joint = w.touching && self.steps[i].grounds.iter().any(|g| self.is(*g) == Special::Ridged);
            let [least_hard, least_high] = least(w.pace[1].abs(), self.comes[i].step(now, &w) || joint);
            let least_hard = if self.comes[i].kerb(now) { least_hard.min(LEAST_AT_A_KERB) } else { least_hard };
            let (hard, high) = (hard.filter(|h| *h >= least_hard), high.filter(|h| h.abs() >= least_high));
            // A compression that continues in the next frame is reported then.
            if let Some(hard) = hard {
                self.edges.last[i] = now;
                self.knocked(i, &w, hard);
            } else if self.springs[i].since.is_none() && let Some(high) = high.or(plate) {
                self.edges.last[i] = now;
                let rim = Self::corners(&w).any(|corner| self.flat[corner] == RIM);
                self.runs_over(i, &w, high, was == Some(true) || is == Some(true) || rim);
            }
        }
        if all().any(|(i, _)| self.comes[i].unpaved()) {
            self.unpaved = now;
        }
        let strips: [u32; WHEELS] = std::array::from_fn(|i| wheels[i].map_or(0, |w| self.on_strip(i, &w, w.pace[1].abs() * since)));
        let held: [Option<bool>; WHEELS] = std::array::from_fn(|i| wheels[i].and_then(|w| self.held(i, &w, treads[i], now)));
        let own = |side: usize| all().filter(move |(_, w)| if side == 0 { w.place[0] < MIDDLE } else { w.place[0] > -MIDDLE });
        let way = all().map(|(_, w)| w.pace[1].hypot(w.pace[0])).fold(0.0, f32::max) * since;
        self.tied = [0, 1].map(|side| if own(side).any(|(i, w)| w.touching && self.steps[i].grounds.iter().any(|g| self.is(*g) == Special::Sleeper)) { 0.0 } else { self.tied[side] + way });
        let fronts = [0, 1].map(|side| own(side).max_by(|a, b| a.1.place[1].total_cmp(&b.1.place[1])));
        let sides = [0, 1].map(|side| {
            let (own, Some((i, front))) = (|| own(side), fronts[side]) else { return Side::default() };
            // A wheel in the air is still above the ground that it touched last.
            let on = on(self.comes[i].kind.unwrap_or(front.kind));
            let [cover, press] = if front.touching { snow(self.ahead(i, front.at), on) } else { [0.0; 2] };
            // The wheel of this side that slides the most.
            let from = if cover > 0.3 { SLIDES[2] } else { SLIDES[0] };
            let slides = |w: &Wheel| if w.touching { ((w.slides - from) / (SLIDES[1] - from)).clamp(0.0, 1.0) } else { 0.0 };
            let (slides, slip) = own().map(|(i, w)| (slides(&w), over(&w, treads[i]))).max_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))).unwrap_or_default();
            let wet = if wades(&front) { FRONT } else if own().any(|(_, w)| wades(&w)) { REAR } else { 0 };
            Side { tread: tread(&front, treads[i]), along: front.pace[1], slides, slip, on: on as u32, cover, press, touches: front.touching.into(), wet }
        });
        // The rear wheels are not steered: they show how the vehicle moves relative to its own direction.
        let rear = || all().filter(|(_, w)| w.place[1] <= 0.0);
        let holds = || rear().filter(|(_, w)| w.touching);
        let limit = if sides.iter().any(|side| side.cover > 0.3) { SLIDES[2] } else { SLIDES[0] };
        let rear = Rear {
            goes: [0, 1].map(|axis| rear().map(|(_, w)| w.pace[axis]).sum::<f32>() / rear().count().max(1) as f32),
            slides: holds().map(|(_, w)| w.slides / limit).fold(0.0, f32::max),
            slip: holds().map(|(i, w)| over(&w, treads[i])).fold(0.0, f32::max),
        };
        // A driven wheel that spins turns faster than the vehicle moves.
        let faster = |(i, w): (usize, Wheel)| [tread(&w, treads[i]) - w.pace[1].abs(), w.slides / limit];
        let spins = all().filter(|(_, w)| w.touching).map(faster).max_by(|a, b| a[0].total_cmp(&b[0])).unwrap_or_default();
        // Motorcycles and bicycles have a single front wheel, which is that of both sides.
        let stands = all().filter(|(_, w)| w.touching).all(|(_, w)| w.pace[0].hypot(w.pace[1]) < STANDS);
        let angle = fronts[0].zip(fronts[1]).filter(|(a, b)| stands && (a.1.touching || b.1.touching)).map(|(a, b)| {
            self.steering.one = a.0 == b.0;
            0.5 * [a, b].map(|(i, w)| self.steering.angle(&w, self.steps[i].heads)).iter().sum::<f32>()
        });
        let steers = self.steering.step(now, angle);
        self.were = wheels.map(|w| w.filter(|w| w.touching).map(|w| w.at));
        let flies = all().all(|(_, w)| !w.touching);
        // Two springs, or one of a motorcycle's two.
        let least = if all().count() > 2 { 2 } else { 1 };
        let springs = self.springs.iter().filter(|s| s.moves()).count() >= least;
        if crate::haptics::measure::ON {
            let fronts = fronts.map(|w| w.map(|w| w.1).filter(|w| w.touching));
            let turned = self.steering.told(now).filter(|_| self.notes.has_room(STEERS, now));
            for line in self.notes.frame(now, fronts, wheels, treads, sides[0].cover, (&self.springs, springs)).into_iter().flatten().chain(turned) {
                tracing::info!("wheels: {line}");
            }
        }
        let ends = all().fold([f32::MAX, f32::MIN], |[behind, ahead], (_, w)| [behind.min(w.place[1]), ahead.max(w.place[1])]);
        let beside = [0, 1].map(|side| own(side).any(|(_, w)| self.way.beside(&w)).into());
        let strip = [0, 1].map(|side| own(side).map(|(i, _)| strips[i]).max().unwrap_or(0));
        let one = fronts[0].zip(fronts[1]).is_some_and(|(a, b)| a.0 == b.0).into();
        let [stuck, locked] = [false, true].map(|by_brake| [0, 1].map(|side| own(side).any(|(i, _)| held[i] == Some(by_brake)).into()));
        let mut turns = [0.0; 4];
        all().filter(|(i, w)| w.touching && self.turns[*i].is_finite()).for_each(|(i, w)| Self::corners(&w).for_each(|corner| turns[corner] = self.turns[i]));
        let flat = if now - self.entered < 3.0 * LOOKS_AT_TYRES { [UNKNOWN; 4] } else { self.flat };
        let loose = now - self.unpaved < UNPAVED;
        let ties = self.tied.map(|far| (far < TIED).into());
        let wood = loose && sides.iter().any(|side| side.touches != 0 && side.on == On::Wood as u32);
        let tracks = (wood || ties != [0; 2] || self.rails.iter().any(|r| now - r.left < TRACKS)).into();
        let (Self { knocks, hard, kerb, over, high, metal, met, .. }, long) = (&*self, (ends[1] - ends[0]).clamp(0.0, 20.0));
        Some((Rolls { sides, knocks: *knocks, hard: *hard, kerb: *kerb, over: *over, high: *high, metal: *metal, rails: *met, tracks, ties, loose: loose.into(), flat, turns, stuck, locked, rear, spins, beside, strip, flies: flies.into(), long, one, steers, ..Rolls::default() }, springs))
    }

    /// Looks up what the grounds under the wheels are, each of them once.
    fn looks_up(&mut self, base: usize) {
        for ground in self.steps.iter().flat_map(|s| s.grounds) {
            let at = (ground & 0xFFFF) as usize;
            if self.special.get(at) == Some(&Special::Unknown) && let Some(ridged) = crate::ground::ridged(base, ground) {
                let sleeper = crate::ground::is_sleeper(base, ground);
                self.special[at] = if crate::ground::is_rail(base, ground) { Special::Rail } else if sleeper { Special::Sleeper } else if ridged { Special::Ridged } else if crate::ground::is_grating(base, ground) { Special::Grating } else if crate::ground::is_soil(base, ground) && crate::ground::kind_of(ground).is_some_and(|kind| !on(kind).loose()) { Special::Soil } else { Special::Nothing };
                if crate::haptics::measure::ON && sleeper {
                    tracing::info!("wheels: ground {at:x} is the sleepers of a railway ({})", crate::ground::called(base, ground).unwrap_or_default());
                }
            }
        }
    }

    /// What the ground with this number is.
    fn is(&self, ground: u32) -> Special {
        self.special.get((ground & 0xFFFF) as usize).copied().unwrap_or(Special::Nothing)
    }

    /// Whether the wheel `i` is on a rumble strip ([`RIDGED`]) or on a metal grating ([`GRATED`]); 0: neither. `way`: distance that
    /// it has covered since the previous frame (m).
    fn on_strip(&mut self, i: usize, w: &Wheel, way: f32) -> u32 {
        let [is, was] = self.steps[i].grounds.map(|g| match self.is(g) {
            Special::Ridged if on(w.kind) != On::Metal => RIDGED,
            Special::Grating => GRATED,
            _ => 0,
        });
        self.ridged[i] = match self.ridged[i] {
            _ if !w.touching || is == 0 => None,
            Some((what, far)) if what == is => Some((is, far + way)),
            // It was on it in the title's previous step, which lies between the previous frame and this one.
            _ => Some((is, if was == is { 0.5 * way } else { 0.0 })),
        };
        self.ridged[i].filter(|(what, far)| *far >= if *what == GRATED { DECK } else { STRIP }).map_or(0, |(what, _)| what)
    }

    /// Reports the wheels that are about to cross a reflector on the road.
    fn crosses(&mut self, base: usize, wheels: &[Option<Wheel>; WHEELS], now: f64) {
        let Some(place) = wheels.iter().flatten().find(|w| w.touching).map(|w| w.at) else { return };
        self.reflectors.read(base, now, place);
        let crossed = self.reflectors.step(now, wheels, self.steps.map(|s| s.grounds));
        let strong = crate::settings::haptics_shares()[Of::Road as usize];
        for ((after, high), w) in crossed.into_iter().zip(wheels).filter_map(|(c, w)| c.zip(*w)) {
            let side = if w.place[0].abs() < MIDDLE { 0.0 } else { w.place[0].signum() };
            due(Pulse { what: What::Reflector, at: Instant::now() + std::time::Duration::from_secs_f32(after), high, strong, side });
        }
    }

    /// Whether the wheel `i` hardly turns although the vehicle moves: Some(true) if a brake locks it, Some(false) if it
    /// is blocked otherwise. A wheel that was blocked before the player brakes remains so.
    fn held(&mut self, i: usize, w: &Wheel, tread: f32, now: f64) -> Option<bool> {
        let braked = now - self.braked[0] < FREES || w.place[1] <= 0.0 && now - self.braked[1] < FREES;
        let along = w.pace[1].abs();
        let still = w.touching && along > BLOCKED.0 && tread < BLOCKED.1 * along && w.slides > SLIDES[2];
        let (since, by_brake) = self.still[i].filter(|(_, by_brake)| !by_brake || braked).unwrap_or((now, braked));
        self.still[i] = still.then_some((since, by_brake));
        (still && now - since >= BLOCKED.2).then_some(by_brake)
    }

    /// The corners that a wheel belongs to (front left, front right, rear left, rear right). A wheel of a motorcycle
    /// belongs to both sides.
    fn corners(w: &Wheel) -> impl Iterator<Item = usize> {
        let [right, ahead, _] = w.place;
        [0, 1].into_iter().filter(move |side| if *side == 0 { right < MIDDLE } else { right > -MIDDLE }).map(move |side| side + if ahead > 0.0 { 0 } else { 2 })
    }

    /// The wheel `i` ran over an edge of this height (m).
    fn runs_over(&mut self, i: usize, w: &Wheel, high: f32, metal: bool) {
        for corner in Self::corners(w) {
            (self.over[corner], self.high[corner], self.metal[corner]) = (self.over[corner].wrapping_add(1), high, metal.into());
        }
        if crate::haptics::measure::ON && self.notes.has_room(EDGED, self.springs[i].past[0].0) {
            let (steps, pace) = (&self.steps[i], w.pace[1]);
            tracing::info!("wheels: wheel {i} at {:.1?} m over {:.1} mm on {}, ground {:x?}; {:.1} mm as a rule, {pace:.1} m/s", w.place, 1000.0 * high, known(w.kind).0, steps.grounds, 1000.0 * self.edges.usual);
        }
    }

    /// The spring of the wheel `i` was compressed abruptly.
    fn knocked(&mut self, i: usize, w: &Wheel, hard: f32) {
        for corner in Self::corners(w) {
            (self.knocks[corner], self.hard[corner], self.kerb[corner]) = (self.knocks[corner].wrapping_add(1), hard, self.comes[i].kerb(self.then).into());
        }
        if crate::haptics::measure::ON && self.notes.has_room(KNOCK, self.springs[i].past[0].0) {
            let [(now, is), (before, _), ..] = self.springs[i].past;
            tracing::info!("wheels: spring {i} at {:.1?} m knocked in by {:.3} to {is:.3} m of {:.3}, {hard:.2}; {:.0} ms since the last look, {:.1} m/s", w.place, self.springs[i].last.1, w.stop, 1000.0 * (now - before), w.pace[1]);
        }
    }

    /// The place ahead of the wheel `i`, which touches the ground at `at`, in its direction of movement. For a
    /// stationary wheel, the place below it.
    fn ahead(&self, i: usize, at: Vector) -> Vector {
        let Some(was) = self.were[i] else { return at };
        let way = [0, 1, 2].map(|x| at[x] - was[x]);
        let far = size(way);
        if (0.02..8.0).contains(&far) { [0, 1, 2].map(|x| at[x] + way[x] / far * AHEAD) } else { at }
    }
}

/// Diagnostic builds only: logs each new ground number once, with the title's data for it, and records the wheels in
/// this frame.
fn writes(of: &mut Notes, wheels: &[Option<(Wheel, Steps)>; WHEELS], now: f64) {
    for (w, steps) in wheels.iter().flatten().filter(|(w, _)| w.touching) {
        let ground = steps.grounds[0] & 0xFFFF;
        if !of.grounds.contains(&ground) && of.has_room(NEWS, now) {
            of.grounds[of.lines[NEWS].1 as usize - 1] = ground;
            let called = crate::ground::called(crate::title::base(), ground).unwrap_or_default();
            tracing::info!("wheels: ground {ground:x} is {} ({called}); {}", known(w.kind).0, crate::ground::on_pads(ground).unwrap_or_default());
        }
    }
    let mut all = Vec::with_capacity(4 * 40);
    for of in wheels {
        let nothing = (Wheel { place: [0.0; 3], touching: false, at: [0.0; 3], kind: 0, ground: Ground::default(), whose: crate::ground::Whose::Map, sinks: 0.0, wet: false, slip: [0.0; 2], slides: 0.0, pace: [0.0; 2], steered: 0.0, squeezed: f32::NAN, stop: 0.0 }, Steps::default());
        let (w, steps) = of.as_ref().unwrap_or(&nothing);
        let numbers = [w.squeezed, steps.was.unwrap_or(f32::NAN), w.at[0], w.at[1], w.at[2], w.pace[1], w.slides];
        numbers.iter().for_each(|x| all.extend(x.to_le_bytes()));
        steps.grounds.iter().chain(&[w.kind | u32::from(w.touching) << 8 | u32::from(w.wet) << 9]).for_each(|x| all.extend(x.to_le_bytes()));
    }
    crate::haptics::measure::note(1, &all);
}

/// Tread speed of a wheel (m/s): as read, or calculated from its slip.
fn tread(w: &Wheel, read: f32) -> f32 {
    if read.is_finite() { read } else { (w.pace[1] + w.slip[1] * w.pace[1].abs().max(0.3)).abs() }
}

/// Speed of that tread over the ground (m/s).
fn over(w: &Wheel, read: f32) -> f32 {
    (tread(w, read) - w.pace[1].abs()).hypot(w.pace[0])
}

/// The engine, as read in the same update (telemetry.rs). None: it is off or electric, or the vehicle is an aircraft.
fn runs() -> Option<Runs> {
    let is = crate::telemetry::engine().filter(|e| e.on && !crate::pedals::electric(e))?;
    let sort = match crate::ride::kind() {
        Some(Kind::Motorcycle) => Sort::Motorcycle,
        None | Some(Kind::Other) => if crate::ride::heavy() { Sort::Truck } else { Sort::Car },
        _ => return None,
    };
    Some(Runs { rpm: is.rpm, idle: is.idle, redline: is.redline, sort: sort as u32 })
}

/// Whether the front wheels are steered against the ground: not those of an aircraft.
fn steerable() -> bool {
    matches!(crate::ride::kind(), None | Some(Kind::Other | Kind::Motorcycle | Kind::Bicycle))
}

/// Type of the records in the file of the measurements (measure.rs): the engine speed, idle speed and redline (rpm), the
/// pedals, the state of the rear wheels, the tread speed of each wheel, the angles of the front wheels (left, right; rad),
/// first by the title's value and then by their direction in the vehicle, and the speed at which they are turned.
const RECORD: u8 = 14;

/// Called by the hook in the title's vehicle update, once per frame and on the title's thread: reads and reports the
/// wheels of this vehicle, and its engine.
pub(crate) fn frame(vehicle: usize) {
    static ALL: Mutex<Wheels> = Mutex::new(Wheels::NEW);
    let (read, treads, now) = (crate::ground::wheels_by_steps(vehicle), crate::abs::treads(), now());
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    if crate::haptics::measure::ON {
        writes(&mut all.notes, &read, now);
    }
    all.steps = read.map(|w| w.map_or(Steps::default(), |w| w.1));
    (all.flat, all.turns) = (by_corner(TYRES.load(Relaxed)), crate::abs::turns());
    // In reverse, the accelerator is the brake.
    let brake = usize::from(crate::ride::rolls() == crate::ride::Rolls::Back);
    for (last, on) in all.braked.iter_mut().zip([crate::pad::for_triggers().1[brake] > BRAKES, HANDBRAKED.load(Relaxed)]) {
        if on { *last = now }
    }
    let (wheels, base) = (read.map(|w| w.map(|w| w.0)), crate::title::base());
    all.looks_up(base);
    all.crosses(base, &wheels, now);
    match all.step(vehicle, &wheels, treads, now, snow) {
        Some((rolls, springs)) => {
            // The title's sounds of unpaved ground are only known for the tyres of road vehicles.
            let on_road = !matches!(crate::ride::kind(), Some(Kind::Boat | Kind::Plane | Kind::Helicopter));
            let one = if rolls.one != 0 && crate::ride::kind() == Some(Kind::Bicycle) { BICYCLE } else { rolls.one };
            let rolls = Rolls { runs: runs().unwrap_or_default(), one, steers: if steerable() { rolls.steers } else { 0.0 }, loose: if on_road { rolls.loose } else { 0 }, ..rolls };
            let hears = hears_the_engine(&rolls.runs, rolls.rear.goes[0].hypot(rolls.rear.goes[1]), crate::settings::haptics_engine_until(), crate::haptics::roar::wanted().is_some());
            crate::haptics::motor::of(base, if hears { vehicle } else { 0 }, (1000.0 * now) as u64);
            if crate::haptics::measure::ON {
                let (Runs { rpm, idle, redline, .. }, Rear { goes, slides, slip }) = (rolls.runs, rolls.rear);
                let [brake, gas] = crate::pad::for_triggers().1.map(f32::from);
                let angles = [0, 1].map(|i| wheels[i].map_or(f32::NAN, |w| w.steered));
                let heads = [0, 1].map(|i| { let [right, ahead] = all.steps[i].heads; right.atan2(ahead) });
                let numbers = [rpm, idle, redline, brake, gas, goes[0], goes[1], slides, slip].into_iter().chain(treads).chain(angles).chain(heads).chain([rolls.steers]);
                crate::haptics::measure::note(RECORD, &numbers.flat_map(f32::to_le_bytes).collect::<Vec<_>>());
            }
            roll(rolls, springs);
        }
        None => no_wheels(),
    }
}

/// Whether the sound of the engine is needed at this speed (m/s): up to the configured one, and at any speed if its roar consists of it
/// (haptics/roar.rs).
fn hears_the_engine(runs: &Runs, goes: f32, until: f32, roars: bool) -> bool {
    runs.idle > 0.0 && (roars || goes < (until + 1.0).max(4.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NORTH: [f32; 2] = [0.0, 1.0];

    #[test]
    fn the_sound_of_the_engine_is_looked_for_where_it_is_felt() {
        let runs = Runs { rpm: 5000.0, idle: 900.0, redline: 6000.0, sort: 0 };
        let of = |goes: f32, high: bool| hears_the_engine(&runs, goes, 1.1, high);
        assert_eq!([of(0.0, false), of(3.9, false), of(20.0, false), of(20.0, true), of(60.0, true)], [true, true, false, true, true]);
        assert!(!hears_the_engine(&Runs::default(), 0.0, 1.1, true), "no engine");
    }

    /// A drive sampled `fps` times per second, at slightly irregular intervals. `goes`: velocity and direction of the
    /// front at a time (s). Returns the jolts, each with its maximum.
    fn drive(fps: f64, seconds: f64, goes: impl Fn(f32) -> (Vector, [f32; 2])) -> Vec<Vector> {
        let (mut jolts, mut all, mut n, mut at) = (Jolts::NEW, Vec::new(), 0, 0u32);
        let mut t = 0.0;
        while t < seconds {
            let (speed, nose) = goes(t as f32);
            jolts.step(Look { at: 100.0 + t, speed, nose }, || Touches::Nothing);
            if jolts.n != at {
                (at, n) = (jolts.n, n + 1);
                all.push(jolts.jolt);
            } else if n > 0 {
                all[n - 1] = jolts.jolt;
            }
            t += (1.0 + 0.25 * (t * 37.0).sin()) / fps;
        }
        all
    }

    const FPS: [f64; 5] = [22.0, 30.0, 60.0, 120.0, 240.0];

    #[test]
    fn driving_is_a_faint_jolt_at_most() {
        for fps in FPS {
            // Full throttle, constant speed, hard braking, standstill.
            let brakes = |t: f32| ([0.0, if t < 4.0 { 9.0 * t } else if t < 6.0 { 36.0 } else { (36.0 - 20.0 * (t - 6.0)).max(0.0) }, 0.0], NORTH);
            let all = drive(fps, 9.0, brakes);
            assert!(all.iter().all(|j| size(*j) < 2.4), "{fps}: {all:?}");
            // A turn at 1.5 g with the front pointing further inwards; and a spin while the vehicle moves straight on.
            let turns = |t: f32| { let (sin, cos) = (0.5 * t).sin_cos(); ([30.0 * sin, 30.0 * cos, 0.0], [(0.5 * t + 0.1).sin(), (0.5 * t + 0.1).cos()]) };
            let spins = |t: f32| ([0.0, 25.0 - 4.0 * t, 0.0], [(4.0 * t).sin(), (4.0 * t).cos()]);
            assert!(drive(fps, 5.0, turns).iter().chain(&drive(fps, 5.0, spins)).all(|j| size(*j) < 2.4), "{fps}");
        }
    }

    #[test]
    fn a_crash_is_one_jolt_and_as_large_however_fast_the_game_runs() {
        for fps in FPS {
            // Into an object at 20 m/s that takes 12 m/s within 30 ms.
            let hits = |t: f32| ([0.0, 20.0 - 12.0 * ((t - 2.0) / 0.03).clamp(0.0, 1.0), 0.0], NORTH);
            let all = drive(fps, 4.0, hits);
            let large: Vec<_> = all.iter().filter(|j| size(**j) > 1.0).collect();
            assert!(large.len() == 1 && (-12.1..-11.9).contains(&large[0][1]) && large[0][0].abs() < 0.1, "{fps}: {all:?}");
            // Hit from the left while going east: pushed to the right, which is south.
            let struck = |t: f32| ([15.0, if t > 2.0 { -5.0 } else { 0.0 }, 0.0], [1.0, 0.0]);
            let all = drive(fps, 4.0, struck);
            assert!(all.len() == 1 && (all[0][0] - 5.0).abs() < 0.3 && all[0][1].abs() < 0.3, "{fps}: {all:?}");
            // Along a wall for a second: several jolts, none of them large.
            let along = |t: f32| ([0.0, 25.0 - 8.0 * (t - 2.0).clamp(0.0, 1.0), if (2.0..3.0).contains(&t) { 0.9 * (90.0 * t).sin() } else { 0.0 }], NORTH);
            let all = drive(fps, 4.0, along);
            assert!((3..30).contains(&all.len()) && all.iter().all(|j| size(*j) < 2.6), "{fps}: {all:?}");
        }
        // A pause of the game, or a change of place during it, is not a jolt.
        let mut jolts = Jolts::NEW;
        for (at, north) in [(1.0, 30.0), (1.04, 30.0), (1.08, 30.0), (9.0, 0.0), (9.04, 0.0)] {
            jolts.step(Look { at, speed: [0.0, north, 0.0], nose: NORTH }, || Touches::Nothing);
        }
        assert_eq!(jolts.n, 0);
    }

    /// A fall of one second and the landing. In free fall, two frames change the velocity by more than the threshold of
    /// a jolt: without the correction by [`FALLING`], the landing would be lost within that jolt.
    #[test]
    fn a_fall_is_one_jolt_and_that_is_the_landing() {
        for fps in FPS {
            let falls = |t: f32| ([0.0, 2.0, if (1.0..2.0).contains(&t) { -9.8 * (t - 1.0) } else { 0.0 }], NORTH);
            let all = drive(fps, 3.0, falls);
            assert!(all.len() == 1 && (8.5..9.9).contains(&all[0][2]), "{fps}: {all:?}");
        }
        // An impact that throws the player down is still a jolt.
        let struck = |t: f32| ([0.0, 0.0, if t < 1.0 { 0.0 } else { -4.0 - 9.8 * (t - 1.0) }], NORTH);
        assert!(drive(30.0, 1.5, struck).iter().any(|j| j[2] < -3.5));
    }

    #[test]
    fn a_wall_stands_and_a_car_goes_along() {
        use Touches::*;
        let ahead = [0.0, 20.0, 0.0];
        for (touches, now, is) in [
            // Head-on into a wall, with a rebound, and along it at an angle; a parked car; a bin that flies off, and an
            // object that does not yield.
            (Map, [0.0, 0.0, 0.0], Met::Stone), (Map, [0.0, -3.0, 0.0], Met::Stone), (Map, [0.5, 19.0, 0.0], Met::Stone), (Vehicle, [0.0, 9.0, 0.0], Met::Metal),
            (Vehicle, [0.0, 0.0, 0.0], Met::Metal), (Other, [0.0, 18.0, 0.0], Met::Metal), (Other, [0.0, 0.5, 0.0], Met::Stone),
            // At the time of the query it no longer touches anything, or only the ground.
            (Nothing, [0.0, 9.0, 0.0], Met::Metal), (Nothing, [0.0, -1.0, 0.0], Met::Stone), (Nothing, [0.0, 3.5, 0.0], Met::Unknown), (Map, [0.0, 14.0, 0.0], Met::Unknown),
            // Another vehicle ran into it from behind.
            (Nothing, [0.0, 26.0, 0.0], Met::Metal),
        ] {
            assert_eq!(met(touches, ahead, now), is, "{touches:?} {now:?}");
        }
        assert_eq!((met(Nothing, [0.0; 3], [4.0, 0.0, 0.0]), met(Nothing, [0.0; 3], [0.0; 3])), (Met::Unknown, Met::Unknown));
    }

    /// A vector as returned by the title's natives.
    fn vector([x, y, z]: Vector) -> Option<[u64; 2]> {
        Some([u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32, z.to_bits().into()])
    }

    #[test]
    fn speed_and_heading_are_read_from_the_title() {
        let with = |nose: Option<[u64; 2]>| {
            crate::vh::fake::game(Box::new(move |id, of| match id {
                SPEED_VECTOR if of == [9, 1, 0] => vector([1.0, 10.0, 0.5]),
                FORWARD if of == [9, 1] => nose,
                _ => None,
            }))
        };
        let is = look(&with(vector([0.96, 0.0, 0.28])), [9, 1], 5.0);
        assert_eq!((is.at, is.speed, is.nose), (5.0, [1.0, 10.0, 0.5], [1.0, 0.0]));
        // No answer, an invalid one, or pointing straight up: north is assumed.
        for nose in [None, Some([u64::MAX; 2]), vector([5.0, 5.0, 0.0]), vector([0.0, 0.0, 1.0])] {
            assert_eq!(look(&with(nose), [9, 1], 5.0).nose, NORTH);
        }
    }

    /// The player on foot with the upward velocity `up` at a time (s), sampled `fps` times per second. Returns the
    /// reported fall speed at each of the given times.
    fn falls(fps: f64, up: impl Fn(f64) -> f32, at: &[f64]) -> Vec<f32> {
        let mut seen = Seen::NEW;
        let (mut t, mut z, mut all) = (0.0, 100.0f32, vec![]);
        for &until in at {
            let mut told = None;
            while t <= until {
                let up = up(t);
                z += up / fps as f32;
                let api = crate::vh::fake::game(Box::new(move |id, _| match id {
                    SPEED_VECTOR => vector([0.0, 2.0, up]),
                    COORDS => vector([10.0, 20.0, z]),
                    _ => None,
                }));
                told = seen.step(&api, [7, 1], ON_FOOT, false, 50.0 + t);
                t += 1.0 / fps;
            }
            let told = told.expect("another frame");
            assert_eq!(told.place, ON_FOOT);
            all.push(told.falls);
        }
        all
    }

    #[test]
    fn an_animation_is_no_faster_than_a_fall_over_the_same_height() {
        for fps in FPS {
            // A vault over a counter: up by one metre from 1 s on, along it, and down again within 0.16 s.
            let vault = |t: f64| match t {
                1.0..1.15 => 6.5,
                1.6..1.76 => -9.2 * (std::f64::consts::PI * (t - 1.6) / 0.16).sin() as f32,
                _ => 0.0,
            };
            let all = falls(fps, vault, &[1.5, 1.74, 1.9]);
            assert!(all[0] == 0.0 && all[1..].iter().all(|v| (3.0..4.55).contains(v)), "{fps}: {all:?}");
            // A real fall is not changed, nor is one that has begun before the player is on foot, with a speed.
            let real = falls(fps, |t: f64| if t < 1.0 { -0.4 } else { -9.8 * (t - 1.0) as f32 }, &[1.4, 1.78]);
            let begun = falls(fps, |t: f64| -3.0 - 9.8 * t as f32, &[0.4, 0.78]);
            for (all, began) in [(real, 0.0), (begun, 3.0)] {
                assert!((all[0] - began - 3.8).abs() < 0.5 && (all[1] - began - 7.5).abs() < 0.5, "{fps}, {began}: {all:?}");
            }
        }
    }

    #[test]
    fn the_speed_of_a_fall_is_known_before_and_shortly_after_landing() {
        for fps in FPS {
            // The player steps off a roof at 1 s and lands at 2 s.
            let roof = |t: f64| if (1.0..2.0).contains(&t) { -9.8 * (t - 1.0) as f32 } else { 0.0 };
            let all = falls(fps, roof, &[0.9, 1.5, 1.99, 2.1, 2.3, 2.5]);
            assert!(all[0] == 0.0 && (4.4..5.0).contains(&all[1]) && all[2..5].iter().all(|v| (9.2..9.9).contains(v)) && all[5] == 0.0, "{fps}: {all:?}");
            // Under a parachute the fall speed remains constant.
            let all = falls(fps, |t| -5.0 + 0.2 * (3.0 * t).sin() as f32, &[1.0, 3.0, 5.0]);
            assert!(all.iter().all(|v| (4.7..5.3).contains(v)), "{fps}: {all:?}");
        }
    }

    #[test]
    fn entering_and_leaving_a_vehicle_is_no_jolt() {
        let mut seen = Seen::NEW;
        let says = |up: f32| crate::vh::fake::game(Box::new(move |id, _| if id == SPEED_VECTOR { vector([0.0, 0.0, up]) } else { None }));
        assert_eq!(seen.step(&says(f32::NAN), [7, 1], ON_FOOT, false, 50.0), None);
        // Entering or leaving a vehicle is not a jolt, and the fall speed of one does not carry over to the other.
        for (i, (up, place)) in [(-9.0, ON_FOOT), (-9.0, ON_FOOT), (0.0, DRIVES), (-8.0, DRIVES), (-8.0, DRIVES), (0.0, ON_FOOT)].into_iter().enumerate() {
            let told = seen.step(&says(up), [7, 1], place, false, 51.0 + 0.04 * i as f64).unwrap();
            assert_eq!((told.place, told.falls), (place, [9.0, 9.0, 0.0, 8.0, 8.0, 0.0][i]));
            assert_eq!(told.jolts, u32::from(i >= 3), "{i}");
        }
    }

    /// The game at 25 FPS: at normal speed, slowed to 15%, and at normal speed again; and without the title's clocks.
    #[test]
    fn it_is_known_how_slowly_the_games_time_runs() {
        let at = |t: f64| (1000.0 * t.min(2.0) + 150.0 * (t.clamp(2.0, 4.0) - 2.0) + 1000.0 * (t - 4.0).max(0.0)) as u64;
        let run = |tells: bool, until: f64| {
            let (mut clock, mut slower) = (Clock::NEW, 0.0);
            for i in 0..=(until * 25.0) as u32 {
                let t = 0.04 * f64::from(i);
                let api = crate::vh::fake::game(Box::new(move |id, _| match id {
                    crate::pace::TIMER if tells => Some([at(t), 0]),
                    crate::pace::UNSCALED if tells => Some([(1000.0 * t) as u64, 0]),
                    _ => None,
                }));
                slower = clock.step(&api, 50.0 + t);
            }
            slower
        };
        assert_eq!([run(true, 1.9), run(true, 5.0), run(false, 3.0)], [0.0; 3]);
        assert!((0.80..0.90).contains(&run(true, 3.0)), "{}", run(true, 3.0));
    }

    /// The title is queried only during a fall, and only as far down as the player gets within a moment.
    #[test]
    fn the_landing_surface_is_searched_during_the_fall() {
        let rays = std::sync::Arc::new(Mutex::new(vec![]));
        let mut seen = Seen::NEW;
        for (i, (up, z)) in [(0.0, 30.0), (3.0, 30.0), (-0.8, 29.9), (-2.0, 29.7), (-6.0, 28.0), (0.0, 28.0)].into_iter().enumerate() {
            let rays = rays.clone();
            let api = crate::vh::fake::game(Box::new(move |id, of| match id {
                SPEED_VECTOR => vector([0.0, 0.0, up]),
                COORDS => vector([500.0, 900.0, z]),
                // The ray, by its native in cover.rs: from the player's centre down to that place.
                0x5CE1_AA79_C886_F927 => {
                    rays.lock().unwrap().push([of[1], of[3]].map(|z| f32::from_bits(z as u32)));
                    None
                }
                _ => None,
            }));
            seen.step(&api, [7, 1], ON_FOOT, false, 50.0 + 0.04 * i as f64).unwrap();
        }
        let rays = rays.lock().unwrap();
        assert!(rays.len() == 2 && rays[0][0] == 29.7 && rays[1][0] == 28.0 && (27.9..28.4).contains(&rays[0][1]) && (25.7..26.2).contains(&rays[1][1]), "{rays:?}");
        // After the landing it is kept for as long as the fall speed.
        (seen.under, seen.fell) = (SHEET_METAL, (6.0, 50.20));
        let mut stands = |at: f64| { let api = crate::vh::fake::game(Box::new(|id, _| if id == SPEED_VECTOR { vector([0.0; 3]) } else { None })); seen.step(&api, [7, 1], ON_FOOT, false, at).unwrap().met };
        assert_eq!([50.24, 50.50, 50.70].map(&mut stands), [SHEET_METAL, SHEET_METAL, 0]);
    }

    /// A spring over `seconds`, sampled `fps` times per second at slightly irregular intervals. Returns the severity of
    /// each knock.
    fn spring(fps: f64, seconds: f64, stop: f32, is: impl Fn(f64) -> f32) -> Vec<f32> {
        let (mut spring, mut t, mut all) = (Spring::NEW, 0.0, vec![]);
        while t < seconds {
            all.extend(spring.step(100.0 + t, is(t).min(stop), stop));
            t += (1.0 + 0.25 * (t * 37.0).sin()) / fps;
        }
        all
    }

    #[test]
    fn a_spring_is_knocked_in_by_a_kerb_and_not_by_the_brakes() {
        for fps in FPS {
            // Braking, and entering a turn: 5 cm within a third of a second, and back.
            let brakes = |t: f64| 0.08 + 0.05 * (((t - 1.0) / 0.33).clamp(0.0, 1.0) - ((t - 3.0) / 0.4).clamp(0.0, 1.0)) as f32;
            assert_eq!(spring(fps, 5.0, 0.2, brakes), Vec::<f32>::new(), "{fps}");
            // Up a kerb: the full height within 12 ms, then the vehicle follows.
            let kerb = |high: f32| move |t: f64| 0.08 + if t < 1.0 { 0.0 } else { high * (((t - 1.0) / 0.012).min(1.0) * (-(t - 1.0) / 0.15).exp()) as f32 };
            let [low, high] = [0.03, 0.08].map(|h| spring(fps, 3.0, 0.3, kerb(h)));
            assert!(low.len() == 1 && high.len() == 1 && (0.03..0.55).contains(&low[0]) && (0.50..=1.0).contains(&high[0]) && high[0] > 1.5 * low[0], "{fps}: {low:?} {high:?}");
            // Up to its end stop.
            assert!(spring(fps, 3.0, 0.12, kerb(0.08)).iter().any(|h| *h >= 0.8), "{fps}");
            // Stones at intervals of 0.3 s: each one is a knock.
            let stones = |t: f64| 0.08 + 0.05 * (-((t % 0.3) / 0.05)).exp() as f32;
            assert!((8..=10).contains(&spring(fps, 3.0, 0.3, stones).len()), "{fps}: {:?}", spring(fps, 3.0, 0.3, stones));
        }
        // A pause of the game is not a knock.
        let mut spring = Spring::NEW;
        assert!([(1.0, 0.05), (1.04, 0.05), (9.0, 0.15), (9.04, 0.15)].iter().all(|(at, is)| spring.step(*at, *is, 0.2).is_none()));
    }

    /// A wheel at `fast` (m/s) over ground with the height `high` (m) at a distance (m), sampled `fps` times per second
    /// at slightly irregular intervals; the title takes `steps` steps between two samples. Returns the time (s) and the
    /// height (mm) of each edge.
    fn rolls_over(fps: f64, steps: u32, fast: f32, metres: f32, high: impl Fn(f32) -> f32) -> Vec<(f32, i32)> {
        let (mut edges, mut found) = (Edges::NEW, vec![]);
        // The body of the vehicle follows the ground on its spring: 1.6 Hz, well damped.
        let (mut body, mut goes, mut t, mut last, mut is) = (high(0.0), 0.0f32, 0.0f64, 0.0f32, 0.10f32);
        while (t as f32) * fast < metres {
            let frame = (1.0 + 0.25 * (t * 37.0).sin()) / fps;
            let mut was = is;
            for step in 1..=steps {
                let dt = (frame / f64::from(steps)) as f32;
                let at = (t + frame * f64::from(step) / f64::from(steps)) as f32 * fast;
                let into = high(at) - body;
                goes += (101.0 * into + 7.0 * (into - last) / dt).clamp(-60.0, 60.0) * dt;
                body += goes * dt;
                (last, was, is) = (into, is, (0.10 + high(at) - body).max(0.0));
            }
            t += frame;
            found.extend(edges.step(0, 100.0 + t, fast, Some(was), Some(is)).map(|h| (t as f32, (1000.0 * h).round() as i32)));
        }
        found
    }

    /// Unevenness of a place, -1 to 1; always the same.
    fn uneven(at: f32) -> f32 {
        2.0 * depth(at, 7.0) - 1.0
    }

    #[test]
    fn an_edge_under_a_wheel_is_reported_once() {
        for (fps, steps) in [(22.0, 2), (27.0, 2), (30.0, 1), (60.0, 1), (120.0, 1)] {
            // An undulating and slightly uneven street, at any speed: no edges.
            let street = |at: f32| 0.025 * (at / 4.0).sin() + 0.0012 * (2.1 * at).sin() + 0.0008 * (9.7 * at).sin();
            for fast in [3.0, 14.0, 30.0] {
                assert_eq!(rolls_over(fps, steps, fast, 12.0 * fast, street), vec![], "{fps} {fast}");
            }
            // At 11 m, in turn: a slightly recessed grating, a low step up, and a low step down.
            let (mut all, mut twice) = (0, 0);
            for fast in [6.0, 12.0, 18.0] {
                for (deep, long) in [(-0.013, 0.6), (0.020, 40.0), (-0.016, 40.0)] {
                    let found = rolls_over(fps, steps, fast, 30.0, |at| street(at) + if (11.0..11.0 + long).contains(&at) { deep } else { 0.0 });
                    let within = |t: f32, from: f32| (0.0..0.09).contains(&(t - from / fast));
                    let there: Vec<_> = found.iter().filter(|f| within(f.0, 11.0)).collect();
                    // At low speed the far end of a grating is a separate edge.
                    (all, twice) = (all + there.len(), twice + found.iter().filter(|f| !within(f.0, 11.0) && !within(f.0, 11.0 + long)).count());
                    assert!(there.len() <= 1 && there.iter().all(|(_, h)| long < 1.0 || (*h > 0) == (deep > 0.0) && h.abs() < 26), "{fps} {fast} {deep}: {found:?}");
                }
            }
            // At 30 FPS and one step per frame, some edges fall between two samples.
            assert!(all >= if fps == 30.0 { 6 } else { 8 } && twice == 0, "{fps}: {all} of 9, {twice}");
        }
    }

    /// On uneven ground each wheel would run over ten edges per second: only those that clearly exceed the average
    /// count.
    #[test]
    fn on_bad_ground_only_what_stands_out_is_an_edge() {
        let field = |at: f32| 0.05 * uneven(at) + 0.03 * uneven(3.1 * at + 50.0);
        for (fps, steps) in [(27.0, 2), (30.0, 1), (60.0, 1)] {
            let found = rolls_over(fps, steps, 12.0, 360.0, field);
            assert!(found.iter().filter(|f| f.0 > 3.0).count() < 27, "{fps}: {} in 27 s", found.len());
            let stone = rolls_over(fps, steps, 12.0, 360.0, |at| field(at) + if (240.0..240.4).contains(&at) { 0.12 } else { 0.0 });
            assert!(stone.iter().any(|(t, h)| (19.99..20.08).contains(t) && *h > 50), "{fps}: {stone:?}");
        }
        // A change of place in the meantime, or a wheel in the air, is not an edge.
        let mut edges = Edges::NEW;
        let looks = [(1.0, Some(0.05)), (1.04, Some(0.05)), (9.0, Some(0.12)), (9.04, Some(0.12)), (9.08, None), (9.12, Some(0.02)), (9.16, Some(0.02))];
        assert!(looks.iter().all(|(at, is)| edges.step(1, *at, 10.0, None, *is).is_none()));
    }

    /// A wheel at this position in its vehicle, on this type of ground, rolling north at 10 m/s.
    fn wheel(right: f32, ahead: f32, kind: u32) -> Wheel {
        Wheel {
            place: [right, ahead, -0.3], at: [500.0 + right, 900.0 + ahead, 20.0], touching: true, kind, ground: known(kind).1, whose: crate::ground::Whose::Map, sinks: 0.0, wet: false,
            slip: [0.0; 2], slides: 0.0, pace: [0.0, 10.0], squeezed: 0.08, stop: 0.2, steered: 0.0,
        }
    }

    const UNKNOWN: [f32; WHEELS] = [f32::NAN; WHEELS];
    const GRASS: u32 = 55;
    const TARMAC: u32 = 3;
    const CONCRETE: u32 = 2;
    const METAL: u32 = 90;

    fn bare(_: Vector, _: On) -> [f32; 2] {
        [0.0; 2]
    }

    fn once(wheels: &[Option<Wheel>; WHEELS], treads: [f32; WHEELS], snow: impl Fn(Vector, On) -> [f32; 2]) -> Option<(Rolls, bool)> {
        let mut all = Wheels::NEW;
        all.step(1, wheels, treads, 5.0, snow)
    }

    #[test]
    fn each_hand_has_the_front_wheel_of_its_side_and_a_motorcycle_has_one_for_both() {
        let car = [wheel(-0.8, 1.4, GRASS), wheel(0.8, 1.4, TARMAC), wheel(-0.8, -1.4, TARMAC), wheel(0.8, -1.4, GRASS)].map(Some);
        let (rolls, springs) = once(&car, [10.0, 11.0, 12.0, 13.0], bare).unwrap();
        assert_eq!(rolls.sides.map(|s| (s.on, s.tread, s.along, s.touches, s.slides)), [(On::Grass as u32, 10.0, 10.0, 1, 0.0), (On::Asphalt as u32, 11.0, 10.0, 1, 0.0)]);
        assert!(rolls.flies == 0 && !springs, "none of them has moved yet");
        // The order in the title's list does not matter.
        let [a, b, c, d] = car;
        let (turned, _) = once(&[d, c, b, a], UNKNOWN, bare).unwrap();
        assert_eq!(turned.sides.map(|s| (s.on, s.tread)), [(On::Grass as u32, 10.0), (On::Asphalt as u32, 10.0)]);
        let bike = [Some(wheel(0.02, 0.7, GRASS)), Some(wheel(-0.01, -0.7, TARMAC)), None, None];
        let on_two = once(&bike, UNKNOWN, bare).unwrap().0;
        assert_eq!((on_two.sides.map(|s| s.on), on_two.one, on_two.long, rolls.one, rolls.long), ([On::Grass as u32; 2], 1, 1.4, 0, 2.8));
        assert!(once(&[None; WHEELS], UNKNOWN, bare).is_none(), "a boat");
        // On three wheels, one hand has no effect. On none, the vehicle is in the air.
        let mut three = car;
        three[0].as_mut().unwrap().touching = false;
        let (rolls, _) = once(&three, UNKNOWN, bare).unwrap();
        assert_eq!((rolls.sides.map(|s| s.touches), rolls.flies), ([0, 1], 0));
        let none = car.map(|w| w.map(|w| Wheel { touching: false, ..w }));
        assert_eq!(once(&none, UNKNOWN, bare).unwrap().0.flies, 1);
    }

    #[test]
    fn a_sliding_wheel_is_detected_by_the_titles_own_measure() {
        let of = |slides: f32, slip: [f32; 2], across: f32, tread: f32, snow: f32| {
            let mut car = [wheel(-0.8, 1.4, TARMAC), wheel(0.8, 1.4, TARMAC), wheel(-0.8, -1.4, TARMAC), wheel(0.8, -1.4, TARMAC)];
            (car[2].slides, car[2].slip, car[2].pace[0]) = (slides, slip, across);
            let sides = once(&car.map(Some), [f32::NAN, f32::NAN, tread, f32::NAN], |_, _| [snow, 1.0]).unwrap().0.sides;
            assert_eq!((sides[1].slides, sides[1].slip, sides[1].cover), (0.0, 0.0, snow));
            (sides[0].slides, sides[0].slip)
        };
        // The left rear wheel: locked, spinning (as read, and from its slip), pushed sideways.
        assert_eq!(of(2.5, [0.0, -1.0], 0.0, 0.0, 0.0), (1.0, 10.0));
        assert_eq!((of(1.5, [0.0, 0.8], 0.0, 18.0, 0.0), of(1.5, [0.0, 0.8], 0.0, f32::NAN, 0.0)), ((0.5, 8.0), (0.5, 8.0)));
        assert_eq!(of(3.0, [0.5, 0.0], 5.0, 10.0, 0.0), (1.0, 5.0));
        // It still holds; and in snow the same measure already counts as sliding.
        assert_eq!((of(0.95, [0.0, 0.1], 0.0, 11.0, 0.0).0, of(1.25, [0.0, 0.1], 0.0, 11.0, 1.0).0), (0.0, 0.5));
    }

    /// The front wheels are steered and may be damaged: only the rear ones show how the vehicle slides.
    #[test]
    fn the_slide_of_a_vehicle_follows_from_its_rear_wheels() {
        let mut car = [wheel(-0.8, 1.4, TARMAC), wheel(0.8, 1.4, TARMAC), wheel(-0.8, -1.4, TARMAC), wheel(0.8, -1.4, TARMAC)];
        car[0] = Wheel { pace: [-3.0, 12.0], slides: 9.0, ..car[0] };
        (car[2].pace, car[2].slides, car[3].pace, car[3].slides) = ([4.0, 9.0], 1.2, [6.0, 11.0], 1.6);
        let of = |car: [Wheel; 4], snow: f32| once(&car.map(Some), [12.0, 10.0, 9.0, 19.0], |_, _| [snow, 1.0]).unwrap().0.rear;
        assert_eq!(of(car, 0.0), Rear { goes: [5.0, 10.0], slides: 1.6, slip: 10.0 });
        assert_eq!(of(car, 1.0).slides, 3.2, "in snow they lose their grip earlier");
        car[3].touching = false;
        assert_eq!(of(car, 0.0), Rear { goes: [5.0, 10.0], slides: 1.2, slip: 4.0 });
    }

    /// How fast the front wheels are turned (rad/s, positive: to the right), by their angle; not while the vehicle moves.
    #[test]
    fn the_front_wheels_are_turned_at_a_standstill() {
        let car = |angle: f64, v: f32| [(-0.8, 1.4), (0.8, 1.4), (-0.8, -1.4), (0.8, -1.4)].map(|(right, ahead)| Some(Wheel { pace: [0.0, v], steered: if ahead > 0.0 { angle as f32 } else { 0.0 }, ..wheel(right, ahead, TARMAC) }));
        let turned = |fps: f64, does: &dyn Fn(f64) -> [Option<Wheel>; WHEELS]| {
            let mut all = Wheels::NEW;
            (0..(2.5 * fps) as u32).map(|i| f64::from(i) / fps).map(|t| (t, all.step(1, &does(t), [0.0; WHEELS], 5.0 + t, bare).unwrap().0.steers)).collect::<Vec<_>>()
        };
        // To the right at 1.5 rad/s up to the end stop at 0.6 rad, and after 1 s back at half that speed.
        let angle = |t: f64| if t < 1.0 { (1.5 * t).min(0.6) } else { (0.6 - 0.75 * (t - 1.0)).max(0.0) };
        // In the last case the title turns them in every other frame only.
        for (fps, step) in [(22.0, 0.0), (30.0, 0.0), (60.0, 0.0), (144.0, 0.0), (60.0, 1.0 / 30.0)] {
            let all = turned(fps, &|t| car(angle(if step > 0.0 { ((t + 1e-6) / step).floor() * step } else { t }), 0.0));
            for (from, to, is) in [(0.10, 0.39, 1.5), (0.50, 0.99, 0.0), (1.10, 1.79, -0.75), (1.92, 2.5, 0.0)] {
                let of: Vec<f32> = all.iter().filter(|(t, _)| (from..to).contains(t)).map(|x| x.1).collect();
                assert!(!of.is_empty() && of.iter().all(|x: &f32| (x - is).abs() < 0.03), "{fps} {from}: {of:?}");
            }
        }
        let none = |does: &dyn Fn(f64) -> [Option<Wheel>; WHEELS]| turned(30.0, does).iter().all(|x| x.1 == 0.0);
        assert!(!none(&|t| car(angle(t), 0.2)) && none(&|t| car(angle(t), 0.35)) && none(&|t| car(angle(t), -5.0)), "rolling");
        assert!(none(&|t| car(angle(t), 0.0).map(|w| w.map(|w| Wheel { touching: false, ..w }))), "in the air");
        // The single front wheel of a motorcycle or a bicycle, by its angle or, if the title gives none, by its direction.
        let bike = |angle: f64| [car(angle, 0.0)[0].map(|w| Wheel { place: [0.0, 0.7, -0.3], ..w }), car(0.0, 0.0)[2].map(|w| Wheel { place: [0.0, -0.7, -0.3], ..w }), None, None];
        let by_direction = |fps: f64| {
            let mut all = Wheels::NEW;
            (0..(2.5 * fps) as u32).map(|i| f64::from(i) / fps).map(|t| {
                let (right, ahead) = (angle(t) as f32).sin_cos();
                all.steps[0].heads = [right, ahead];
                (t, all.step(1, &bike(0.0), [0.0; WHEELS], 5.0 + t, bare).unwrap().0.steers)
            }).collect::<Vec<_>>()
        };
        for all in [turned(30.0, &|t| bike(angle(t))), by_direction(30.0), by_direction(60.0)] {
            for (from, to, is) in [(0.10, 0.39, 1.5), (0.50, 0.99, 0.0), (1.10, 1.79, -0.75), (1.92, 2.5, 0.0)] {
                assert!(all.iter().filter(|(t, _)| (from..to).contains(t)).all(|x| (x.1 - is).abs() < 0.03), "{from}: {all:?}");
            }
        }
        // Another vehicle whose wheels stand at another angle; and a pause of the game.
        let mut all = Wheels::NEW;
        let mut of = |vehicle: usize, at: f64, angle: f64| all.step(vehicle, &car(angle, 0.0), [0.0; WHEELS], at, bare).unwrap().0.steers;
        assert_eq!([of(1, 5.0, 0.0), of(1, 5.04, 0.0), of(2, 5.08, 0.5), of(2, 5.12, 0.5), of(2, 6.0, -0.5), of(2, 6.04, -0.5)], [0.0; 6]);
        assert!((of(2, 6.08, -0.48) - 0.5).abs() < 0.01);
    }

    #[test]
    fn the_snow_is_queried_ahead_of_the_wheel() {
        let asked = Mutex::new(vec![]);
        let snow = |at: Vector, on: On| { asked.lock().unwrap().push((at, on)); [1.0, 0.25] };
        let mut wheels = Wheels::NEW;
        let car = |y: f32| [wheel(-0.8, 1.4, GRASS), wheel(0.8, 1.4, TARMAC)].map(|w| Some(Wheel { at: [w.at[0], w.at[1] + y, w.at[2]], ..w }));
        for (i, y) in [0.0, 0.4, 0.4].into_iter().enumerate() {
            let [a, b] = car(y);
            let sides = wheels.step(1, &[a, b, None, None], UNKNOWN, 5.0 + 0.04 * i as f64, snow).unwrap().0.sides;
            assert_eq!(sides.map(|s| (s.cover, s.press)), [(1.0, 0.25); 2]);
        }
        let all = asked.into_inner().unwrap();
        let places: Vec<f32> = all.iter().step_by(2).map(|(at, _)| at[1] - 901.4).collect();
        assert!(places[0] == 0.0 && (places[1] - 0.85).abs() < 1e-3 && (places[2] - 0.4).abs() < 1e-3, "{places:?}");
        assert!(all.iter().map(|a| a.1).eq([On::Grass, On::Asphalt].into_iter().cycle().take(6)));
        // Without data about the snow: always the same at one place, and without steps.
        let line: Vec<f32> = (0..60_000).map(|i| depth(1200.0 + 0.05 * i as f32, -340.0)).collect();
        assert!(line.windows(2).all(|w| (w[1] - w[0]).abs() < 0.03) && line.iter().all(|d| (0.0..=1.0).contains(d)) && line[7] == depth(1200.35, -340.0));
        let of = |is: fn(&f32) -> bool| line.iter().filter(|d| is(d)).count() as f32 / line.len() as f32;
        let [trodden, fresh] = [of(|d| *d < 0.35), of(|d| *d > 0.65)];
        assert!((0.05..0.4).contains(&trodden) && (0.05..0.4).contains(&fresh), "trodden here, fresh there: {trodden} {fresh}");
    }

    #[test]
    fn a_knock_is_counted_at_its_corner() {
        let mut wheels = Wheels::NEW;
        let mut one = |i: usize, squeezed: [f32; 4], vehicle: usize| {
            let car = [wheel(-0.8, 1.4, TARMAC), wheel(0.8, 1.4, TARMAC), wheel(-0.8, -1.4, TARMAC), wheel(0.8, -1.4, TARMAC)];
            let car = std::array::from_fn(|n| Some(Wheel { squeezed: squeezed[n], ..car[n] }));
            wheels.step(vehicle, &car, UNKNOWN, 5.0 + 0.04 * i as f64, bare).unwrap()
        };
        assert_eq!(one(0, [0.08; 4], 1).0.knocks, [0; 4]);
        let (rolls, springs) = one(1, [0.08, 0.16, 0.08, 0.08], 1);
        assert!(rolls.knocks == [0, 1, 0, 0] && rolls.hard[1] > 0.6 && !springs, "one that moves is not enough");
        let (rolls, springs) = one(2, [0.08, 0.10, 0.08, 0.13], 1);
        assert!(rolls.knocks == [0, 1, 0, 1] && springs);
        // With another vehicle the state of the springs is reset.
        let (rolls, springs) = one(3, [0.20; 4], 2);
        assert!(rolls.knocks == [0, 1, 0, 1] && !springs);
    }

    #[test]
    fn events_are_reported_at_the_corner_of_the_wheel_and_for_a_motorcycle_on_both_sides() {
        let mut wheels = Wheels::NEW;
        let car = |kinds: [u32; 4], squeezed: [f32; 4]| {
            let places = [(-0.8, 1.4), (0.8, 1.4), (-0.8, -1.4), (0.8, -1.4)];
            std::array::from_fn(|i| Some(Wheel { squeezed: squeezed[i], ..wheel(places[i].0, places[i].1, kinds[i]) }))
        };
        let mut n = 0;
        let mut goes = |car: [Option<Wheel>; 4]| { n += 1; wheels.step(1, &car, UNKNOWN, 5.0 + 0.04 * f64::from(n), bare).unwrap().0 };
        let flat = [0.08; 4];
        (0..5).for_each(|_| { goes(car([TARMAC; 4], flat)); });
        // A low edge of 20 mm under the right front wheel, which is not yet a knock of the spring.
        let is = goes(car([TARMAC; 4], [0.08, 0.100, 0.08, 0.08]));
        assert_eq!((is.over, is.knocks, is.metal, is.beside), ([0, 1, 0, 0], [0; 4], [0; 4], [0; 2]));
        assert!((is.high[1] - 0.020).abs() < 1e-4, "{:?}", is.high);
        // Hard enough for a knock: only that is reported.
        (0..5).for_each(|_| { goes(car([TARMAC; 4], flat)); });
        let is = goes(car([TARMAC; 4], [0.14, 0.08, 0.08, 0.08]));
        assert_eq!((is.over, is.knocks), ([0, 1, 0, 0], [1, 0, 0, 0]));
        // A steel plate that is level with the street: one edge onto it and one off it.
        (0..5).for_each(|_| { goes(car([TARMAC; 4], flat)); });
        let on_it: Vec<_> = (0..6).map(|i| { let is = goes(car([TARMAC, TARMAC, if i < 4 { METAL } else { TARMAC }, TARMAC], flat)); (is.over[2], is.metal[2]) }).collect();
        assert_eq!(on_it, [(1, 1), (1, 1), (1, 1), (1, 1), (2, 1), (2, 1)]);
        // The right wheels are beside the road for a while, then all of them.
        assert_eq!((0..100).map(|_| goes(car([TARMAC, CONCRETE, TARMAC, CONCRETE], flat)).beside).collect::<Vec<_>>(), vec![[0, 1]; 100]);
        let all: Vec<_> = (0..60).map(|_| goes(car([CONCRETE; 4], flat)).beside).collect();
        assert!(all[0] == [1, 1] && all[20] == [1, 1] && all[30..].iter().all(|b| *b == [0, 0]), "{all:?}");
        // A motorcycle.
        let mut wheels = Wheels::NEW;
        let bike = |squeezed: [f32; 2]| [Some(Wheel { squeezed: squeezed[0], ..wheel(0.0, 0.7, TARMAC) }), Some(Wheel { squeezed: squeezed[1], ..wheel(0.01, -0.7, TARMAC) }), None, None];
        let over: Vec<_> = [[0.05, 0.05], [0.05, 0.05], [0.05, 0.05], [0.03, 0.05], [0.03, 0.05], [0.03, 0.07]].into_iter().enumerate()
            .map(|(i, s)| wheels.step(1, &bike(s), UNKNOWN, 5.0 + 0.05 * i as f64, bare).unwrap().0.over).collect();
        assert_eq!(over, [[0; 4], [0; 4], [0; 4], [1, 1, 0, 0], [1, 1, 0, 0], [1, 1, 1, 1]]);
    }

    /// A wheel that is torn off or remains in the air does not keep the ground that it has touched last.
    #[test]
    fn a_lost_wheel_forgets_its_ground() {
        const GRASS: u32 = 47;
        assert!(on(GRASS).loose());
        let mut comes = Comes::NEW;
        let mut goes = |now: f64, touching: bool| { comes.step(now, &Wheel { touching, ..wheel(0.0, 0.0, GRASS) }); comes.unpaved() };
        assert_eq!([goes(1.0, true), goes(1.5, false), goes(2.9, false), goes(3.1, false), goes(30.0, false), goes(30.1, true)], [true, true, true, false, false, true]);
    }

    /// A step on or beside a paved ground is a kerb, up or down, also if the wheel is in the air in between. One that is as high, unpaved
    /// ground on both sides and a vehicle that has been moved elsewhere are none.
    #[test]
    fn a_kerb_is_a_step_beside_a_paved_ground() {
        let earth = (0..256).find(|kind| on(*kind) == On::Earth).unwrap();
        assert!(!on(CONCRETE).loose() && !on(TARMAC).loose() && on(GRASS).loose());
        // The ground before and after, the step (m), and for how long the wheel is in the air (s).
        let kerb = |was: u32, is: u32, step: f32, flies: f64| {
            let mut comes = Comes::NEW;
            let mut goes = |now: f64, touching: bool, kind: u32, high: f32| {
                comes.step(now, &Wheel { touching, at: [0.0, 0.0, 20.0 + high], ..wheel(0.0, 0.0, kind) });
                comes.kerb(now)
            };
            assert!(!goes(1.0, true, was, 0.0) && !goes(1.03, true, was, 0.004) && !(flies > 0.0 && goes(1.03 + flies, false, was, 0.0)));
            let at = 1.06 + flies;
            let all = [0.0, 0.03, 0.2].map(|t| goes(at + t, true, is, step));
            assert!(all[1] == all[0] && !all[2]);
            all[0]
        };
        assert_eq!([(TARMAC, CONCRETE, 0.15, 0.0), (CONCRETE, TARMAC, -0.15, 0.0), (CONCRETE, TARMAC, -0.15, 0.06), (TARMAC, GRASS, 0.12, 0.0), (GRASS, TARMAC, -0.12, 0.0), (CONCRETE, CONCRETE, 0.14, 0.0)].map(|(a, b, c, d)| kerb(a, b, c, d)), [true; 6]);
        assert_eq!([(TARMAC, TARMAC, 0.04, 0.0), (TARMAC, CONCRETE, 0.03, 0.0), (GRASS, earth, 0.2, 0.0), (TARMAC, CONCRETE, 5.0, 0.0)].map(|(a, b, c, d)| kerb(a, b, c, d)), [false; 4]);
        // At any frame rate, and on a slope: of 10% at 40 m/s none, but a kerb on it.
        for fps in [24.0, 60.0, 144.0, 240.0f64] {
            let climbs = |kerb: f32| {
                let mut comes = Comes::NEW;
                (0..(2.0 * fps) as u32).filter(|i| {
                    let t = f64::from(*i) / fps;
                    let high = 4.0 * t as f32 + kerb * ((t - 1.0) / 0.012).clamp(0.0, 1.0) as f32;
                    comes.step(t, &Wheel { touching: true, at: [0.0, 0.0, high], ..wheel(0.0, 0.0, CONCRETE) });
                    comes.kerb(t)
                }).count()
            };
            assert!(climbs(0.0) == 0 && climbs(0.12) > 0, "{fps}: {} {}", climbs(0.0), climbs(0.12));
        }
    }

    #[test]
    fn what_counts_as_a_knock_or_an_edge_rises_with_the_speed() {
        // Severity of a knock and height of an edge from which on they are reported.
        assert_eq!([0.0, 3.0, 8.0, 35.0, 70.0].map(|v| least(v, false)), [LEAST[0], LEAST[0], LEAST[1], LEAST[2], LEAST[2]]);
        assert!((0..70).all(|v| least(v as f32 + 1.0, false).iter().zip(least(v as f32, false)).all(|(a, b)| *a >= b)));
        assert!((0..70).all(|v| least(v as f32, true).iter().zip(LEAST_THERE).all(|(a, b)| *a <= b)));
        // The left front wheel is lifted by this much (m) for a moment, on a road or as it comes onto another ground. Number
        // of knocks and of edges.
        let over = |fast: f32, by: f32, onto: u32| {
            let mut wheels = Wheels::NEW;
            let mut last = Rolls::default();
            for i in 0..12 {
                let up = i >= 6;
                let car = std::array::from_fn(|w| {
                    let (right, ahead) = [(-0.8, 1.4), (0.8, 1.4), (-0.8, -1.4), (0.8, -1.4)][w];
                    let first = up && w == 0;
                    Some(Wheel { pace: [0.0, fast], squeezed: 0.08 + if first { by } else { 0.0 }, ..wheel(right, ahead, if first { onto } else { TARMAC }) })
                });
                last = wheels.step(1, &car, UNKNOWN, 5.0 + f64::from(i) / 30.0, bare).unwrap().0;
            }
            (last.knocks[0], last.over[0])
        };
        // The same unevenness is felt at walking pace and not at speed.
        assert_eq!([2.0, 6.0, 12.0, 25.0, 45.0].map(|v| over(v, 0.014, TARMAC)), [(1, 0), (0, 1), (0, 0), (0, 0), (0, 0)]);
        assert_eq!([12.0, 25.0, 45.0].map(|v| over(v, 0.030, TARMAC)), [(1, 0), (0, 1), (0, 0)]);
        // A hole or a high edge is felt at any speed, and so is a kerb, where the ground changes.
        assert_eq!([3.0, 12.0, 25.0, 45.0].map(|v| over(v, 0.075, TARMAC)), [(1, 0); 4]);
        assert_eq!([3.0, 12.0, 25.0, 45.0].map(|v| over(v, 0.030, CONCRETE)), [(1, 0); 4]);
        // A metal cover that is level with the road.
        assert_eq!([3.0, 12.0, 25.0, 45.0].map(|v| over(v, 0.0, METAL)), [(0, 1); 4]);
    }

    /// Drives along a road at `fast` m/s and `fps` frames per second, two of the title's steps in each frame. `on`: number of
    /// the ground under the wheel `i` after this distance (m). Returns for each frame the distance and the sides on a strip.
    fn along(fps: f64, fast: f32, metres: f32, on: impl Fn(usize, f32) -> u32) -> Vec<(f32, [u32; 2])> {
        const PLACES: [(f32, f32); 4] = [(-0.8, 1.35), (0.8, 1.35), (-0.8, -1.35), (0.8, -1.35)];
        let mut wheels = Wheels::NEW;
        (wheels.special[0xAD], wheels.special[0xB1], wheels.special[0x9D], wheels.special[0xA4]) = (Special::Nothing, Special::Ridged, Special::Ridged, Special::Grating);
        let step = fast / fps as f32;
        (0..(metres / step) as u32).map(|n| {
            let far = n as f32 * step;
            let at = |i: usize, back: f32| on(i, far + PLACES[i].1 - back);
            wheels.steps = std::array::from_fn(|i| Steps { was: Some(0.08), grounds: [0x7_0000 | at(i, 0.0), at(i, 0.5 * step)], heads: [0.0; 2] });
            let car = std::array::from_fn(|i| Some(Wheel { pace: [0.0, fast], ..wheel(PLACES[i].0, PLACES[i].1, if [0x9D, 0xA4].contains(&at(i, 0.0)) { METAL } else { TARMAC }) }));
            (far, wheels.step(1, &car, UNKNOWN, 10.0 + f64::from(n) / fps, bare).unwrap().0.strip)
        }).collect()
    }

    #[test]
    fn ridges_along_the_road_are_a_strip_and_a_joint_across_it_is_not() {
        for (fps, fast) in [(30.0, 3.0), (30.0, 10.0), (30.0, 25.0), (60.0, 40.0)] {
            // The right wheels are on it for 6 m: the front one first, and the rear one at last.
            let is = along(fps, fast, 40.0, |i, y| if i % 2 == 1 && (12.0..18.0).contains(&y) { 0xB1 } else { 0xAD });
            assert!(is.iter().all(|(_, strip)| strip[0] == 0), "{fps} {fast}");
            let there: Vec<f32> = is.iter().filter(|(_, strip)| strip[1] != 0).map(|(far, _)| *far).collect();
            let (step, [first, last]) = (fast / fps as f32, [there[0], there[there.len() - 1]]);
            assert!(first - (12.0 - 1.35) <= STRIP + 1.5 * step && (18.0 + 1.35 - last) <= 1.01 * step && last < 18.0 + 1.35, "{fps} {fast}: {first} to {last}");
            assert!(there.windows(2).all(|w| w[1] - w[0] < 1.01 * step), "one strip for both wheels");
        }
        // A joint of 4 cm, and a metal cover of 0.7 m.
        assert!(along(60.0, 6.0, 40.0, |_, y| if (12.0..12.04).contains(&(y % 13.0)) { 0xB1 } else { 0xAD }).iter().all(|(_, strip)| *strip == [0; 2]));
        assert!(along(60.0, 6.0, 40.0, |_, y| if (12.0..12.7).contains(&y) { 0x9D } else { 0xAD }).iter().all(|(_, strip)| *strip == [0; 2]));
        // The deck of a bridge is a grating, and one of 0.7 m over a drain is not.
        let deck = |long: f32| along(60.0, 20.0, 80.0, move |_, y| if (12.0..12.0 + long).contains(&y) { 0xA4 } else { 0xAD });
        assert!(deck(50.0).iter().all(|(far, strip)| *strip == if (16.0..60.0).contains(far) { [GRATED; 2] } else { [0; 2] } || !(16.0..60.0).contains(far) && (10.0..64.0).contains(far)));
        assert!(deck(0.7).iter().all(|(_, strip)| *strip == [0; 2]));
        // The numbers of the grounds are not limited to those that are known.
        assert!(along(60.0, 6.0, 5.0, |_, _| 0xFFFF).iter().all(|(_, strip)| *strip == [0; 2]));
    }

    #[test]
    fn standing_water_is_reported_for_the_front_wheel_of_a_side_or_else_for_the_rear_one() {
        let car = |wet: [bool; 4]| {
            let places = [(-0.8, 1.4), (0.8, 1.4), (-0.8, -1.4), (0.8, -1.4)];
            let car: [Option<Wheel>; 4] = std::array::from_fn(|i| Some(Wheel { wet: wet[i], ..wheel(places[i].0, places[i].1, TARMAC) }));
            once(&car, UNKNOWN, bare).unwrap().0.sides.map(|s| s.wet)
        };
        assert_eq!([[false; 4], [true, false, true, false], [false, false, true, true]].map(car), [[0, 0], [FRONT, 0], [REAR, REAR]]);
        // Deep mud is like water, soft mud is not.
        assert_eq!([45, 46, 47, 51, 52].map(|kind| wades(&wheel(0.8, 1.4, kind))), [false, true, true, false, true]);
        assert!(!wades(&Wheel { touching: false, wet: true, ..wheel(0.8, 1.4, 46) }));
    }

    #[test]
    fn a_wheel_in_the_air_is_still_above_the_ground_that_it_touched_last() {
        let mut wheels = Wheels::NEW;
        let places = [(-0.8, 1.4), (0.8, 1.4), (-0.8, -1.4), (0.8, -1.4)];
        let car = |on: [u32; 4], down: [bool; 4]| std::array::from_fn(|i| Some(Wheel { touching: down[i], kind: if down[i] { on[i] } else { 0 }, ..wheel(places[i].0, places[i].1, TARMAC) }));
        let mut n = 0;
        let mut goes = |on: [u32; 4], down: [bool; 4], frames: u32| {
            let mut last = Rolls::default();
            for _ in 0..frames { n += 1; last = wheels.step(1, &car(on, down), UNKNOWN, 5.0 + 0.04 * f64::from(n), bare).unwrap().0; }
            (last.sides.map(|s| s.on), last.loose, last.tracks)
        };
        let [grass, road, wood] = [On::Grass as u32, On::Asphalt as u32, On::Wood as u32];
        assert_eq!(goes([TARMAC; 4], [true; 4], 5), ([road; 2], 0, 0));
        assert_eq!(goes([GRASS; 4], [true; 4], 2), ([grass; 2], 1, 0));
        assert_eq!(goes([GRASS; 4], [false, false, true, true], 3), ([grass; 2], 1, 0));
        // Half a second after the last contact with it the vehicle is on the road again.
        assert_eq!((goes([TARMAC; 4], [true; 4], 5), goes([TARMAC; 4], [true; 4], 10)), (([road; 2], 1, 0), ([road; 2], 0, 0)));
        // Wood between stones is a sleeper, and a bridge is not.
        const PLANKS: u32 = 93;
        const STONES: u32 = 27;
        assert_eq!((goes([STONES; 4], [true; 4], 3), goes([PLANKS; 4], [true; 4], 2)), (([On::Gravel as u32; 2], 1, 0), ([wood; 2], 1, 1)));
        assert_eq!(goes([PLANKS; 4], [true; 4], 14), ([wood; 2], 0, 0));
    }

    /// Drives at `fast` m/s and `fps` frames per second. `on`: whether the wheel `i` is on a rail after this distance (m).
    /// `steps`: number of the title's steps in each frame. Returns how many rails each wheel has met, and the last report.
    fn over_rails(fps: f64, steps: u32, fast: f32, metres: f32, on: impl Fn(usize, f32) -> bool) -> ([u32; 4], Rolls) {
        const PLACES: [(f32, f32); 4] = [(-0.8, 1.35), (0.8, 1.35), (-0.8, -1.35), (0.8, -1.35)];
        let mut wheels = Wheels::NEW;
        (wheels.special[0xEE], wheels.special[0xED]) = (Special::Rail, Special::Nothing);
        let (step, mut last) = (fast / fps as f32, Rolls::default());
        for n in 0..(metres / step) as u32 {
            let at = |i: usize, back: f32| if on(i, n as f32 * step + PLACES[i].1 - back) { 0xEE } else { 0xED };
            wheels.steps = std::array::from_fn(|i| Steps { was: Some(0.08), grounds: [at(i, 0.0), at(i, step / steps as f32)], heads: [0.0; 2] });
            let car = std::array::from_fn(|i| Some(Wheel { pace: [0.0, fast], ..wheel(PLACES[i].0, PLACES[i].1, if at(i, 0.0) == 0xEE { METAL } else { 27 }) }));
            last = wheels.step(1, &car, UNKNOWN, 10.0 + f64::from(n) / fps, bare).unwrap().0;
        }
        (last.rails, last)
    }

    #[test]
    fn a_wheel_that_meets_a_rail_is_reported_once_for_each() {
        // Two rails 1.5 m apart and 12 cm wide, across: at low speed no wheel misses one of them.
        for (fps, steps, fast) in [(30.0, 2, 2.0), (30.0, 2, 6.5), (60.0, 1, 1.0), (60.0, 1, 6.0)] {
            assert_eq!(over_rails(fps, steps, fast, 30.0, |_, y| (12.0..12.12).contains(&y) || (13.5..13.62).contains(&y)).0, [2; 4], "{fps} {fast}");
        }
        // Wider contacts at any speed.
        for (fps, steps, fast) in [(30.0, 2, 20.0), (60.0, 1, 25.0)] {
            assert_eq!(over_rails(fps, steps, fast, 60.0, |_, y| (12.0..12.45).contains(&y) || (13.5..13.95).contains(&y)).0, [2; 4], "{fps} {fast}");
        }
        // Along the tracks with the right wheels on the rail, and with short interruptions.
        for fast in [3.0, 20.0, 45.0] {
            assert_eq!(over_rails(30.0, 2, fast, 90.0, |i, y| i % 2 == 1 && y > 12.0).0, [0, 1, 0, 1], "{fast}");
        }
        let (met, last) = over_rails(30.0, 2, 20.0, 90.0, |i, y| i == 1 && y > 12.0 && (y % 9.0) > 2.0);
        assert!(met[1] <= 4 && last.tracks == 1, "{met:?}");
        // The tracks end 1.5 s after the last contact.
        assert_eq!(over_rails(30.0, 2, 20.0, 60.0, |_, y| (12.0..14.0).contains(&y)).1.tracks, 0);
    }

    /// Between the sleepers the wheels touch the ballast, and on a bridge its beams: the side remains on the sleepers for 2 m.
    /// The left wheels are on them for 60 m, the right ones only for the first 20 m.
    #[test]
    fn sleepers_are_reported_for_the_sides_whose_wheels_are_on_them() {
        const PLACES: [(f32, f32); 4] = [(-0.8, 1.35), (0.8, 1.35), (-0.8, -1.35), (0.8, -1.35)];
        for (fps, fast) in [(20.0, 1.5), (30.0, 9.0), (20.0, 32.0), (60.0, 20.0)] {
            let mut wheels = Wheels::NEW;
            (wheels.special[0xED], wheels.special[0xEC]) = (Special::Sleeper, Special::Nothing);
            for n in 0..(90.0 / fast * fps as f32) as u32 {
                let way = n as f32 * fast / fps as f32;
                let on = |i: usize| { let y = way + PLACES[i].1; (10.0..if i % 2 == 0 { 70.0 } else { 30.0 }).contains(&y) && y % 0.605 > 0.15 };
                wheels.steps = std::array::from_fn(|i| Steps { was: Some(0.08), grounds: [if on(i) { 0xED } else { 0xEC }; 2], heads: [0.0; 2] });
                let car = std::array::from_fn(|i| Some(Wheel { pace: [0.0, fast], ..wheel(PLACES[i].0, PLACES[i].1, 27) }));
                let last = wheels.step(1, &car, UNKNOWN, 10.0 + f64::from(n) / fps, bare).unwrap().0;
                let more = fast / fps as f32 + 0.3;
                for (side, end) in [(0, 70.0), (1, 30.0)] {
                    let is = last.ties[side] != 0;
                    assert!(if (10.0 - 1.35 + more..end + 1.35 - more).contains(&way) { is } else if !(8.65..end + 1.35 + 2.0 + more).contains(&way) { !is } else { true }, "{fps} {fast}: side {side} at {way}");
                    assert!(!is || last.tracks != 0);
                }
            }
        }
    }

    #[test]
    fn a_damaged_tyre_is_reported_at_its_corner() {
        // The title's answers: wheel 1 is flat; wheel 4, a rear one on the left, has lost its tyre.
        let api = |of: fn(u64, bool) -> bool| crate::vh::fake::game(Box::new(move |id, cells| (id == BURST).then(|| { assert_eq!(cells[..2], [7, 9]); [u64::from(of(cells[2], cells[3] != 0)), 0] })));
        let damaged = api(|wheel, completely| wheel == 1 && !completely || wheel == 4);
        assert_eq!(tyres(&damaged, [7, 9], false), [0, FLAT, RIM, 0]);
        assert_eq!(tyres(&api(|_, _| false), [7, 9], false), [0; 4]);
        // A motorcycle: each wheel belongs to both sides.
        assert_eq!(tyres(&api(|wheel, completely| wheel == 0 && !completely), [7, 9], true), [FLAT, FLAT, 0, 0]);
        for rear in [1, 4] {
            let is = if rear == 1 { tyres(&api(|wheel, _| wheel == 1), [7, 9], true) } else { tyres(&api(|wheel, _| wheel == 4), [7, 9], true) };
            assert_eq!(is, [0, 0, RIM, RIM]);
        }
        assert_eq!((by_corner(0b10_00_01_00), by_corner(NOT_KNOWN)), ([0, FLAT, 0, RIM], [super::UNKNOWN; 4]));
    }

    /// The tyres and the rotation speeds are reported by corner. The state of the tyres is unknown at first, as it may
    /// still be that of the previous vehicle.
    #[test]
    fn a_wheel_is_reported_with_its_tyre_and_its_rotation_speed() {
        let mut wheels = Wheels { flat: [0, 0, FLAT, RIM], turns: [5.0, f32::NAN, 6.0, 7.0], ..Wheels::NEW };
        let mut car = [wheel(-0.8, 1.4, TARMAC), wheel(0.8, 1.4, TARMAC), wheel(-0.8, -1.4, TARMAC), wheel(0.8, -1.4, TARMAC)];
        car[2].touching = false;
        let mut step = |vehicle: usize, at: f64| wheels.step(vehicle, &car.map(Some), [10.0; 4], at, bare).unwrap().0;
        let first = step(1, 5.0);
        assert_eq!((first.flat, first.turns), ([super::UNKNOWN; 4], [5.0, 0.0, 0.0, 7.0]));
        assert_eq!((step(1, 5.2).flat, step(2, 5.24).flat), ([0, 0, FLAT, RIM], [super::UNKNOWN; 4]));
        // An edge under a rim is one of metal.
        let mut squeezed = 0.08;
        for i in 0..8 {
            if i == 6 { squeezed += 0.020 }
            car[3].squeezed = squeezed;
            let is = wheels.step(3, &car.map(Some), [10.0; 4], 6.0 + 0.04 * f64::from(i), bare).unwrap().0;
            assert_eq!((is.over, is.metal), if i < 6 { ([0; 4], [0; 4]) } else { ([0, 0, 0, 1], [0, 0, 0, 1]) }, "{i}");
        }
    }

    #[test]
    fn a_wheel_that_does_not_turn_is_blocked_unless_the_player_brakes() {
        // Treads and time since the last use of the brake and of the handbrake (s); whether each side has a blocked wheel and
        // one that a brake locks after five frames, and the degree of sliding on the left.
        let of = |treads: [f32; 4], fast: f32, ago: [f64; 2]| {
            let mut wheels = Wheels::NEW;
            let car = [wheel(-0.8, 1.4, TARMAC), wheel(0.8, 1.4, TARMAC), wheel(-0.8, -1.4, TARMAC), wheel(0.8, -1.4, TARMAC)].map(|w| Some(Wheel { pace: [0.0, fast], slides: 1.35, ..w }));
            let mut last = Rolls::default();
            for i in 0..5 {
                let now = 5.0 + 0.04 * f64::from(i);
                wheels.braked = ago.map(|ago| now - ago);
                last = wheels.step(1, &car, treads, now, bare).unwrap().0;
            }
            (last.stuck, last.locked, last.sides[0].slides)
        };
        let blocked = [0.3, 12.0, 12.0, 12.0];
        let is = of(blocked, 12.0, [9.0; 2]);
        assert!(is.0 == [1, 0] && is.1 == [0; 2] && (is.2 - 0.35).abs() < 1e-5, "{is:?}");
        assert_eq!(of([12.0; 4], 12.0, [9.0; 2]).0, [0; 2], "it turns");
        // A tread speed of 0 that the title's measure of sliding does not confirm.
        let car = [wheel(-0.8, 1.4, TARMAC), wheel(0.8, 1.4, TARMAC), wheel(-0.8, -1.4, TARMAC), wheel(0.8, -1.4, TARMAC)].map(Some);
        let mut wheels = Wheels::NEW;
        assert!((0..9).all(|i| wheels.step(1, &car, [0.0; 4], 5.0 + 0.04 * f64::from(i), bare).unwrap().0.stuck == [0; 2]));
        for (treads, fast, ago) in [(blocked, 12.0, [0.0, 9.0]), (blocked, 1.0, [9.0; 2]), ([f32::NAN; 4], 12.0, [9.0; 2]), ([12.0, 12.0, 0.0, 0.0], 12.0, [9.0, 0.0])] {
            assert_eq!(of(treads, fast, ago).0, [0; 2], "{treads:?} {fast} {ago:?}");
        }
        assert_eq!((of(blocked, 12.0, [0.0, 9.0]).1, of([12.0, 12.0, 0.0, 0.0], 12.0, [9.0, 0.0]).1, of([0.0; 4], 1.0, [0.0, 9.0]).1), ([1, 0], [1, 1], [0; 2]));
        // The handbrake does not lock the front wheels.
        let is = of([12.0, 0.0, 12.0, 0.0], 12.0, [9.0, 0.0]);
        assert_eq!((is.0, is.1), ([0, 1], [0, 1]));
        // One that is blocked before the player brakes remains so. One that a brake has locked is blocked if it still does not
        // turn a while after that.
        let car = [wheel(-0.8, 1.4, TARMAC), wheel(0.8, 1.4, TARMAC), wheel(-0.8, -1.4, TARMAC), wheel(0.8, -1.4, TARMAC)].map(|w| Some(Wheel { pace: [0.0, 12.0], slides: 1.35, ..w }));
        let each = |brakes: std::ops::Range<i32>| {
            let mut wheels = Wheels::NEW;
            [5, 15, 35].map(|until| (0..=until).fold([[0; 2]; 2], |_, i| {
                let now = 5.0 + 0.04 * f64::from(i);
                if brakes.contains(&i) { wheels.braked[0] = now }
                let is = wheels.step(1, &car, blocked, now, bare).unwrap().0;
                [is.stuck, is.locked]
            }))
        };
        assert_eq!((each(10..16), each(0..16)), ([[[1, 0], [0; 2]]; 3], [[[0; 2], [1, 0]], [[0; 2], [1, 0]], [[1, 0], [0; 2]]]));
    }

    #[test]
    fn every_kind_of_ground_is_one_that_can_be_rolled_on() {
        for (name, is) in [("tarmac", On::Asphalt), ("concrete", On::Asphalt), ("brick", On::Cobbles), ("sand_compact", On::Earth), ("sand_loose", On::Sand), ("gravel_dirt", On::Gravel), ("dirt_loose", On::Earth), ("grass_short", On::Grass), ("mud_deep", On::Mud), ("ice", On::Ice), ("wood", On::Wood), ("metal", On::Metal), ("rubber", On::Asphalt)] {
            let kind = (0..178).find(|&k| known(k).0 == name).expect(name);
            assert_eq!(on(kind), is, "{name}");
        }
        assert_eq!((on(177), on(200), on(99_999)), (On::Asphalt, On::Asphalt, On::Asphalt));
        assert_eq!(known(DIRT).0, "dirt_dry");
    }

    /// The beds of a field under plastic film are soil: no knock of a spring there is that of a road.
    #[test]
    fn a_field_under_plastic_is_soil() {
        let film = (0..178).find(|&k| known(k).0 == "plastic").unwrap();
        let rolls = |special: Special| {
            let mut wheels = Wheels::NEW;
            wheels.special[0x5A] = special;
            wheels.steps = std::array::from_fn(|_| Steps { was: Some(0.08), grounds: [0x7_005A; 2], heads: [0.0; 2] });
            let car = [(-0.8, 1.35), (0.8, 1.35), (-0.8, -1.35), (0.8, -1.35)].map(|(x, y)| Some(Wheel { pace: [0.0, 15.0], ..wheel(x, y, film) }));
            (0..5).map(|n| wheels.step(1, &car, UNKNOWN, 10.0 + 0.03 * f64::from(n), bare).unwrap().0.sides.map(|side| side.on)).last().unwrap()
        };
        assert_eq!(rolls(Special::Nothing), [On::Wood as u32; 2]);
        assert!(rolls(Special::Soil) == [On::Earth as u32; 2] && On::Earth.loose());
    }

    /// 90 s at 25 FPS: two periodic summaries, one line per slide, and no excess.
    #[test]
    fn a_diagnostic_build_logs_a_few_lines_per_minute() {
        let (mut notes, mut all) = (Notes::NEW, vec![]);
        let mut springs = [Spring::NEW; WHEELS];
        for i in 0..2250 {
            let now = 100.0 + 0.04 * f64::from(i);
            let mut car = [wheel(-0.8, 1.4, if i < 200 { GRASS } else { TARMAC }), wheel(0.8, 1.4, TARMAC), wheel(-0.8, -1.4, TARMAC), wheel(0.8, -1.4, TARMAC)];
            // A short slide every 4 s.
            car[2].slides = if i % 100 < 5 { 1.6 } else { 0.3 };
            for (spring, w) in springs.iter_mut().zip(&car) {
                spring.step(now, w.squeezed + 0.01 * (0.3 * f64::from(i)).sin() as f32, w.stop);
            }
            let fronts = [Some(car[0]), Some(car[1])];
            all.extend(notes.frame(now, fronts, &car.map(Some), [10.0, 10.0, f32::NAN, 10.0], 0.0, (&springs, true)).into_iter().flatten());
        }
        let [slides, halves] = [true, false].map(|slides| all.iter().filter(|l| l.contains("slides:") == slides).count());
        assert!((7..=9).contains(&slides) && halves == 2, "{all:#?}");
        let first = all.iter().find(|l| !l.contains("slides:")).unwrap();
        for part in ["30 s; the left one in front on tarmac 22 s, ", "; the right one on tarmac 30 s; 0 s in snow; slid 1.60 at most", "springs 0.070-0.090", "of 0.200 m, gone by; 4 wheels read, 3 treads; 7"] {
            assert!(first.contains(part), "{part}: {first}");
        }
        // The limit applies for any duration.
        let many = (0..200_000).filter(|i| notes.has_room(i % APART.len(), 1000.0 + f64::from(*i as u32))).count();
        assert!(many <= 320 && notes.lines.iter().zip(APART).all(|(l, most)| l.1 == most.1), "{many}");
    }
}
