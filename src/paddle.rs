//! Strokes of the paddle in a kayak, on the trigger that is held: resistance while a blade is pulled through the water,
//! and none of it between the strokes. The title reports no strokes. They are derived in every frame from the positions
//! of the player's hands relative to the kayak:
//!
//! - Both hands are on the shaft, so the line between them gives its tilt. The blade on the side of the lower hand is in
//!   the water once the shaft is tilted far enough, relative to the tilt that the strokes usually reach.
//! - The blade is pulled if it moves along the kayak while it is in the water: backwards in a stroke ahead (R2), forwards
//!   in a stroke astern or to brake (L2).
//!
//! The first strokes from rest are the heaviest: at speed the water passes the blade in the direction of the stroke. As a
//! blade goes in, haptics/footing.rs adds a splash in the grip on its side. If the hands cannot be read or do not hold
//! the shaft, there are no strokes.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use crate::ammo::PLAYER_PED_ID;
use crate::craft::Over;
use crate::haptics::footing::{Moment, What, moment};
use crate::haptics::measure::{self, ON};
use crate::pedals::ticks;
use crate::vh::Api;

/// GET_PED_BONE_INDEX, GET_PED_BONE_COORDS, GET_FRAME_TIME (as in steps.rs), and
/// GET_OFFSET_FROM_ENTITY_GIVEN_WORLD_COORDS (as in doors.rs): offset to the right, forward and up (m).
const BONE_INDEX: u64 = 0x41A5_51CE_C0BD_72F7;
const BONE_COORDS: u64 = 0xBF17_94B1_E83F_8039;
const FRAME_TIME: u64 = 0xEB31_C3C7_A18D_FDD6;
const SEEN_FROM: u64 = 0xD365_1963_B683_94E5;
/// Left and right hand (slam.rs).
const HANDS: [u64; 2] = [34606, 22798];

type Place = [f32; 3];

/// Distance between the hands on a shaft (m).
const GRIP: std::ops::Range<f32> = 0.35..1.25;
/// Distance from a hand to the middle of the blade on its side (m).
const REACH: f32 = 0.75;
/// Tilt of the shaft (sine of its angle) from which on a blade is in the water: this share of the highest tilt of the
/// strokes, within these limits. The blade is out again below `OUT` of that value.
const IN: f32 = 0.5;
const LIMITS: [f32; 2] = [0.20, 0.42];
const OUT: f32 = 0.7;
/// Highest tilt that is assumed at first, and by how much the observed one decreases per second.
const TILT: f32 = 0.6;
const FORGETS: f32 = 0.05;
/// Speed of the blade along the kayak (m/s) at which a stroke begins, and below which it is over after `RESTS` (s).
const PULLS: f32 = 0.35;
const STOPS: f32 = 0.12;
const RESTS: f64 = 0.08;
/// Rates are measured over at least this time (s), as the positions change irregularly from frame to frame.
const SPAN: f64 = 0.03;
/// The tilt is predicted by one frame, at most by this time (s): a stroke is detected up to one frame late.
const LEAD: f32 = 0.04;
/// After a frame longer than this (s) the positions are tracked anew.
const HITCH: f32 = 0.25;
/// Force of a stroke relative to the first one from rest, at the speed `FAST` (m/s) and above.
const ROLLING: f32 = 0.75;
const FAST: f32 = 3.0;
/// Rate of the tilt (1/s) at which a blade goes in with full force, and the smallest force of a splash.
const PLUNGES: f32 = 3.0;
const SOFTEST: f32 = 0.4;
/// Minimum interval between two splashes of the same blade (s).
const SPLASHES: f64 = 0.3;

/// Resistance of the first stroke at each level of the option (half steps of the controller). R2 is held at the end of
/// its travel, where a small or slow change of the resistance is not perceptible.
const ADDS: [u8; 4] = [0, 8, 12, 14];
/// The resistance rises and falls in steps, which feel like water and not like a wall: the time from which on each part
/// applies (ms).
const RISES: [(u64, f32); 2] = [(0, 0.7), (20, 1.0)];
/// It decreases during the stroke, so that the next one stands out from it even at a high rate, where the other blade
/// goes in right after this one.
const EASES: [(u64, f32); 4] = [(0, 1.0), (170, 0.7), (250, 0.45), (330, 0.25)];
const FALLS: [(u64, f32); 3] = [(0, 0.6), (30, 0.3), (65, 0.0)];
/// Time (ms) from a report to the response of the trigger; the grips have a higher latency.
pub(crate) const TRIGGER_MS: f32 = 10.0;
/// A state that was not updated for this long (ms) is no longer valid, as in the pause menu.
const STALE: u64 = 250;
/// A trigger counts as held above this position (0 to 255).
const HELD: u8 = 20;
const L2: usize = 0;
const R2: usize = 1;

/// What happens in a frame. `blade`: 0 left, 1 right.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Does {
    /// A blade goes in with this force (0 to 1).
    Splash { blade: usize, hard: f32 },
    /// It is pulled, against this trigger and with this force (0 to 1).
    Begins { blade: usize, slot: usize, hard: f32 },
    /// It comes out after so many seconds.
    Ends { blade: usize, lasted: f32 },
}

/// The shaft in one frame: how far the right blade is lower than the left one (sine of the angle), and the position of
/// each blade along the kayak (m, forward).
#[derive(Clone, Copy, Debug)]
struct Shaft {
    at: f64,
    tilt: f32,
    along: [f32; 2],
}

impl Shaft {
    /// None: the hands are not at the distance that they have on a shaft.
    fn new(at: f64, [left, right]: [Place; 2]) -> Option<Self> {
        let line: Place = std::array::from_fn(|i| right[i] - left[i]);
        let apart = line.iter().map(|x| x * x).sum::<f32>().sqrt();
        GRIP.contains(&apart).then(|| {
            let reach = REACH * line[1] / apart;
            Self { at, tilt: -line[2] / apart, along: [left[1] - reach, right[1] + reach] }
        })
    }
}

/// A stroke in progress: its blade, its direction (1 backwards along the kayak, -1 forwards), its beginning, and since
/// when the blade has hardly moved.
#[derive(Clone, Copy, Debug)]
struct Stroke {
    blade: usize,
    way: f32,
    began: f64,
    still: Option<f64>,
}

/// Detects the strokes from the positions of the hands.
struct Paddle {
    now: f64,
    /// The last frames, the latest one at the end.
    looks: [Option<Shaft>; 6],
    /// Highest tilt of the recent strokes.
    most: f32,
    stroke: Option<Stroke>,
    /// Time of the last splash of each blade.
    splashed: [f64; 2],
    /// Rates in the latest frame, for the log: of the tilt (1/s), and of the lower blade backwards (m/s).
    rates: [f32; 2],
}

impl Paddle {
    const NEW: Self = Self { now: 0.0, looks: [None; 6], most: TILT, stroke: None, splashed: [-9.0; 2], rates: [0.0; 2] };

    /// The positions are not usable. A stroke in progress ends.
    fn forget(&mut self) -> Option<Does> {
        self.looks = [None; 6];
        self.rates = [0.0; 2];
        self.stroke.take().map(|s| Does::Ends { blade: s.blade, lasted: (self.now - s.began) as f32 })
    }

    /// One frame of `dt` seconds. `hands`: left and right, relative to the kayak. `speed`: of the kayak ahead (m/s).
    /// `held`: whether L2 and R2 are held.
    fn step(&mut self, dt: f32, hands: [Place; 2], speed: f32, held: [bool; 2]) -> [Option<Does>; 2] {
        self.now += f64::from(dt);
        let usable = dt < HITCH && hands.iter().flatten().all(|x| x.is_finite());
        let Some(is) = Shaft::new(self.now, hands).filter(|_| usable) else { return [self.forget(), None] };
        let was = self.looks.iter().rev().flatten().find(|was| is.at - was.at >= SPAN).copied();
        self.looks.rotate_left(1);
        self.looks[5] = Some(is);
        self.most = (self.most - FORGETS * dt).max(is.tilt.abs()).min(1.0);
        let Some(was) = was else { return [None; 2] };
        let over = (is.at - was.at) as f32;
        let rate = (is.tilt - was.tilt) / over;
        let soon = is.tilt + rate * dt.min(LEAD);
        let limit = (IN * self.most).clamp(LIMITS[0], LIMITS[1]);
        let low = usize::from(soon > 0.0);
        let back = [0, 1].map(|i| (was.along[i] - is.along[i]) / over);
        self.rates = [rate, back[low]];
        let mut does = [None; 2];
        if let Some(stroke) = self.stroke.as_mut() {
            if stroke.way * back[stroke.blade] >= STOPS {
                stroke.still = None;
            }
            let still = stroke.way * back[stroke.blade] < STOPS && self.now - *stroke.still.get_or_insert(self.now) >= RESTS;
            if still || stroke.blade != low || soon.abs() < OUT * limit {
                does[0] = Some(Does::Ends { blade: stroke.blade, lasted: (self.now - stroke.began) as f32 });
                self.stroke = None;
            }
        }
        if self.stroke.is_some() || soon.abs() < limit {
            return does;
        }
        // With one trigger held, only strokes in its direction count: a blade that is brought back low above the water
        // moves in the other one.
        let way = match held {
            [true, false] => -1.0,
            [true, true] => back[low].signum(),
            _ => 1.0,
        };
        if way * back[low] < PULLS {
            return does;
        }
        self.stroke = Some(Stroke { blade: low, way, began: self.now, still: None });
        // The water slows the blade by its speed relative to the blade, which is the less the faster the kayak moves in
        // the direction of the stroke. A stroke that brakes has the full force.
        let hard = 1.0 - (1.0 - ROLLING) * (way * speed / FAST).clamp(0.0, 1.0);
        does[1] = Some(Does::Begins { blade: low, slot: if way > 0.0 { R2 } else { L2 }, hard });
        does
    }

    /// The splash of a stroke that begins. None: this blade went in just before.
    fn splash(&mut self, blade: usize) -> Option<Does> {
        let last = std::mem::replace(&mut self.splashed[blade], self.now);
        (self.now - last >= SPLASHES).then(|| Does::Splash { blade, hard: (self.rates[0].abs() / PLUNGES).clamp(SOFTEST, 1.0) })
    }
}

/// The stroke of one blade as felt on a trigger: its beginning and its end (ms).
#[derive(Clone, Copy, Debug)]
struct Pull {
    slot: usize,
    hard: f32,
    began: u64,
    ended: Option<u64>,
}

impl Pull {
    /// Resistance added at `ms` (half steps of the controller). Always whole steps: half steps reduce the power of the
    /// motors.
    fn adds(&self, level: u8, ms: u64) -> u8 {
        let part = |steps: &[(u64, f32)], since: u64| steps.iter().rev().find(|s| since >= s.0).map_or(0.0, |s| s.1);
        let Some(since) = ms.checked_sub(self.began) else { return 0 };
        let falls = self.ended.and_then(|end| ms.checked_sub(end)).map_or(1.0, |since| part(&FALLS, since));
        (f32::from(ADDS[usize::from(level.min(3))]) * self.hard * part(&RISES, since).min(part(&EASES, since)).min(falls) / 2.0).round() as u8 * 2
    }
}

/// State for the triggers: the strokes of the two blades, and when the script last updated them (ms).
struct Felt {
    pulls: [Option<Pull>; 2],
    at: u64,
}
static FELT: Mutex<Felt> = Mutex::new(Felt { pulls: [None; 2], at: 0 });

impl Felt {
    fn now(&self, level: u8, held: [bool; 2], ms: u64) -> [Option<Over>; 2] {
        if level == 0 || ms.saturating_sub(self.at) > STALE {
            return [None; 2];
        }
        std::array::from_fn(|slot| {
            let adds = self.pulls.iter().flatten().filter(|p| p.slot == slot && held[slot]).map(|p| p.adds(level, ms)).max().unwrap_or(0);
            (adds > 0).then_some(Over::Beat(0, adds))
        })
    }
}

fn felt() -> std::sync::MutexGuard<'static, Felt> {
    FELT.lock().unwrap_or_else(|e| e.into_inner())
}

/// Resistance that the strokes add on L2 and R2 at these positions. None: no blade is pulled against that trigger.
pub(crate) fn now(pulls: [u8; 2]) -> [Option<Over>; 2] {
    let level = crate::settings::kayak_strokes();
    if level == 0 { [None; 2] } else { felt().now(level, pulls.map(|p| p > HELD), ticks()) }
}

/// Whether the splashes are enabled and have an output.
pub(crate) fn splashes() -> bool {
    crate::haptics::plays() && crate::haptics::is_new() && crate::settings::haptics_water() > 0.0
}

/// A blade or a hand pushes the water on this side (0 left, 1 right), with this force (0 to 1).
pub(crate) fn splash(side: usize, hard: f32) {
    moment(Moment { what: What::Blade, hard, right: side == 1, on: Default::default(), deep: 0.0, trodden: false });
}

/// Diagnostic builds: summary of the last seconds of a ride.
struct Told {
    /// Duration (s), frames, and frames without usable positions.
    seconds: f32,
    frames: [u32; 2],
    /// Smallest and largest: distance between the hands, tilt, position of the right hand to the right, forward and up,
    /// and position of the right blade along the kayak (m).
    range: [[f32; 2]; 6],
    /// Strokes on L2 and on R2, the times between their beginnings and their durations (sums, s).
    strokes: [u32; 2],
    between: f32,
    lasted: f32,
    last: f64,
}

impl Told {
    const NEW: Self = Self { seconds: 0.0, frames: [0; 2], range: [[f32::MAX, f32::MIN]; 6], strokes: [0; 2], between: 0.0, lasted: 0.0, last: 0.0 };

    fn frame(&mut self, dt: f32, [left, right]: [Place; 2], shaft: Option<Shaft>) {
        self.seconds += dt;
        self.frames[0] += 1;
        self.frames[1] += u32::from(shaft.is_none());
        let apart = left.iter().zip(right).map(|(l, r)| (r - l) * (r - l)).sum::<f32>().sqrt();
        let [tilt, along] = shaft.map_or([f32::NAN; 2], |s| [s.tilt, s.along[1]]);
        for (range, x) in self.range.iter_mut().zip([apart, tilt, right[0], right[1], right[2], along]) {
            // NaN leaves the range unchanged.
            *range = [range[0].min(x), range[1].max(x)];
        }
    }

    fn line(&self) -> String {
        let n = (self.strokes[0] + self.strokes[1]).max(1) as f32;
        let [apart, tilt, x, y, z, blade] = self.range;
        format!(
            "TEST paddle: {:.0} s, {} frames, {} without the hands on a shaft; hands {apart:.2?} m apart, tilt {tilt:.2?}, right hand {x:.2?} {y:.2?} {z:.2?}, right blade {blade:.2?}; {} strokes on L2, {} on R2, each {:.2} s, one every {:.2} s",
            self.seconds, self.frames[0], self.frames[1], self.strokes[0], self.strokes[1], self.lasted / n, self.between / (n - 1.0).max(1.0)
        )
    }
}

/// Complete state of the script's side.
struct Ride {
    /// The kayak ([0, 0]: none), the player's ped, and whether its hands are available.
    kayak: [u64; 2],
    who: [u64; 2],
    known: bool,
    paddle: Paddle,
    told: Told,
    /// Number of strokes that have been logged.
    lines: u32,
}
static RIDE: Mutex<Ride> = Mutex::new(Ride::NEW);
/// Whether [`RIDE`] is in use, so that nothing is locked in other vehicles.
static RIDES: AtomicBool = AtomicBool::new(false);
/// Number of strokes that are logged, and the interval of the summaries (s).
const LINES: u32 = 40;
const EVERY: f32 = 20.0;

impl Ride {
    const NEW: Self = Self { kayak: [0; 2], who: [0; 2], known: false, paddle: Paddle::NEW, told: Told::NEW, lines: 0 };

    fn ends(&mut self) {
        if ON && self.told.frames[0] > 0 {
            tracing::info!("{}", self.told.line());
            tracing::info!("TEST paddle: the ride ends");
        }
        *self = Self { lines: self.lines, ..Self::NEW };
        felt().pulls = [None; 2];
    }

    /// One frame. Returns what happens in it.
    fn look(&mut self, api: &Api, kayak: [u64; 2], speed: f32, pulls: [u8; 2]) -> [Option<Does>; 3] {
        let who = api.ask(PLAYER_PED_ID, &[]);
        if (kayak, who) != (self.kayak, self.who) {
            if self.kayak != [0; 2] {
                self.ends();
            }
            (self.kayak, self.who) = (kayak, who);
            let needed = [BONE_INDEX, BONE_COORDS, FRAME_TIME, SEEN_FROM].map(|id| api.has(id));
            let found = HANDS.map(|hand| needed[0] && api.ask(BONE_INDEX, &[who[0], who[1], hand])[0] as i32 > 0);
            self.known = who != [0; 2] && needed == [true; 4] && found == [true; 2];
            if ON {
                tracing::info!("TEST paddle: a ride begins; natives {needed:?}, hands found {found:?}");
            }
        }
        if !self.known {
            return [None; 3];
        }
        let place = |[xy, z]: [u64; 2]| [xy as u32, (xy >> 32) as u32, z as u32].map(f32::from_bits);
        let hands = HANDS.map(|hand| {
            let [xy, z] = api.ask(BONE_COORDS, &[who[0], who[1], hand, 0, 0]);
            place(api.ask(SEEN_FROM, &[kayak[0], kayak[1], xy, z]))
        });
        // Game time, which follows slow motion. It is 0 while the game is paused.
        let dt = f32::from_bits(api.ask(FRAME_TIME, &[])[0] as u32);
        if !(0.0005..10.0).contains(&dt) {
            return [None; 3];
        }
        let [ends, begins] = self.paddle.step(dt, hands, speed, pulls.map(|p| p > HELD));
        let splash = if let Some(Does::Begins { blade, .. }) = begins { self.paddle.splash(blade) } else { None };
        if ON {
            self.log(dt, hands, speed, pulls, [ends, begins]);
        }
        [ends, begins, splash]
    }

    fn log(&mut self, dt: f32, hands: [Place; 2], speed: f32, pulls: [u8; 2], does: [Option<Does>; 2]) {
        let (paddle, told) = (&self.paddle, &mut self.told);
        let shaft = paddle.looks[5];
        told.frame(dt, hands, shaft);
        for does in does.into_iter().flatten() {
            match does {
                Does::Begins { blade, slot, hard } => {
                    if told.strokes != [0; 2] {
                        told.between += (paddle.now - told.last) as f32;
                    }
                    told.last = paddle.now;
                    told.strokes[slot] += 1;
                    self.lines += 1;
                    if self.lines <= LINES {
                        tracing::info!(
                            "TEST paddle: {} blade in at {:.2} s on {}, force {hard:.2}; kayak {speed:.1} m/s, tilt {:.2} of {:.2} at {:.1}/s, blade {:.1} m/s back, triggers {pulls:?}",
                            ["left", "right"][blade], paddle.now, ["L2", "R2"][slot], shaft.map_or(0.0, |s| s.tilt), paddle.most, paddle.rates[0], paddle.rates[1]
                        );
                    }
                }
                Does::Ends { blade, lasted } => {
                    told.lasted += lasted;
                    if self.lines <= LINES {
                        tracing::info!("TEST paddle: {} blade out after {lasted:.2} s", ["left", "right"][blade]);
                    }
                }
                Does::Splash { .. } => {}
            }
        }
        // Record: the hands relative to the kayak, its speed, the frame time, the triggers, and the blade in the water
        // (0 none, 1 left, 2 right).
        let [[a, b, c], [d, e, f]] = hands;
        let blade = paddle.stroke.map_or(0, |s| s.blade as u8 + 1);
        measure::note(11, &[&[a, b, c, d, e, f, speed, dt].map(f32::to_le_bytes).concat()[..], &[pulls[0], pulls[1], blade]].concat());
        if told.seconds >= EVERY {
            tracing::info!("{}", told.line());
            *told = Told::NEW;
        }
    }
}

/// Called by the script in every frame in a vehicle. `speed`: ahead (m/s).
pub(crate) fn poll(api: &Api, vehicle: [u64; 2], speed: f32) {
    if !crate::ride::hull().0 || crate::settings::kayak_strokes() == 0 && !splashes() {
        return leaves();
    }
    RIDES.store(true, Relaxed);
    let does = RIDE.lock().unwrap_or_else(|e| e.into_inner()).look(api, vehicle, speed, crate::pad::for_triggers().1);
    let splashes = splashes();
    // The resistance begins together with the splash in the grips, which respond later.
    let later = if splashes { (crate::haptics::latency::output_ms() - TRIGGER_MS).max(0.0) as u64 } else { 0 };
    let mut felt = felt();
    felt.at = ticks();
    let at = felt.at + later;
    for does in does.into_iter().flatten() {
        match does {
            Does::Begins { blade, slot, hard } => felt.pulls[blade] = Some(Pull { slot, hard, began: at, ended: None }),
            Does::Ends { blade, .. } => {
                if let Some(pull) = felt.pulls[blade].as_mut() {
                    pull.ended = Some(at);
                }
            }
            Does::Splash { blade, hard } if splashes => splash(blade, hard),
            Does::Splash { .. } => {}
        }
    }
}

/// Called by the script when the player is not in a kayak.
pub(crate) fn leaves() {
    if RIDES.swap(false, Relaxed) {
        RIDE.lock().unwrap_or_else(|e| e.into_inner()).ends();
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use super::*;

    /// A simulated player with a paddle: strokes per second of both blades together, highest tilt of the shaft (sine), and
    /// its largest angle to the side (sine).
    #[derive(Clone, Copy)]
    struct Player {
        rate: f32,
        tilt: f32,
        sweep: f32,
    }
    const USUAL: Player = Player { rate: 1.6, tilt: 0.7, sweep: 0.5 };

    impl Player {
        /// The hands relative to the kayak at the phase `x` (1 is a stroke on each side). The right blade is in the water in
        /// the first half. `way`: -1 for strokes astern.
        fn hands(self, x: f32, way: f32) -> [Place; 2] {
            let (up, along) = (-self.tilt * (TAU * x).sin(), way * self.sweep * (TAU * x).cos());
            let line = [(1.0 - up * up - along * along).max(0.0).sqrt(), along, up].map(|v| 0.35 * v);
            let [x, y, z] = line;
            [[-x, 0.4 - y, 0.35 - z], [x, 0.4 + y, 0.35 + z]]
        }
    }

    const AHEAD: [bool; 2] = [false, true];
    const ASTERN: [bool; 2] = [true, false];

    /// Runs `seconds` at the frame rate; `of` returns the hands and the speed at a time. Returns what happens, with its time.
    fn run(fps: f32, seconds: f32, held: [bool; 2], of: impl Fn(f32) -> ([Place; 2], f32)) -> Vec<(f32, Does)> {
        let (mut paddle, mut all) = (Paddle::NEW, Vec::new());
        for n in 0..(seconds * fps) as usize {
            // Frames of uneven length.
            let dt = (1.0 + if n % 3 == 0 { 0.2 } else { -0.1 }) / fps;
            let t = paddle.now as f32 + dt;
            let (hands, speed) = of(t);
            all.extend(paddle.step(dt, hands, speed, held).into_iter().flatten().map(|does| (t, does)));
        }
        all
    }

    fn begins(all: &[(f32, Does)]) -> Vec<(f32, usize, usize, f32)> {
        all.iter().filter_map(|&(t, does)| if let Does::Begins { blade, slot, hard } = does { Some((t, blade, slot, hard)) } else { None }).collect()
    }

    fn lasted(all: &[(f32, Does)]) -> Vec<f32> {
        all.iter().filter_map(|&(_, does)| if let Does::Ends { lasted, .. } = does { Some(lasted) } else { None }).collect()
    }

    #[test]
    fn each_blade_is_one_stroke_in_time_at_every_frame_rate() {
        for fps in [27.0, 40.0, 60.0, 120.0] {
            for rate in [0.8, 1.6, 2.4] {
                let player = Player { rate, ..USUAL };
                // Level shaft at first.
                let all = run(fps, 12.0, AHEAD, |t| (player.hands(t * rate / 2.0, 1.0), 0.0));
                let strokes = begins(&all);
                assert!((12.0 * rate - strokes.len() as f32).abs() <= 2.0, "{fps} {rate}: {}", strokes.len());
                assert!(strokes.windows(2).all(|w| w[0].1 != w[1].1) && strokes.iter().all(|s| s.2 == R2), "{fps} {rate}: the sides alternate");
                // The tilt is half of the highest one at 1/12 of the cycle after the shaft was level.
                for (t, blade, ..) in &strokes[1..] {
                    let x = (t * rate / 2.0 - 0.5 * (1 - blade) as f32).rem_euclid(1.0);
                    let late = (x - 1.0 / 12.0) * 2.0 / rate;
                    assert!((-0.055..0.05).contains(&late), "{fps} {rate}: {late:.3} s late");
                }
                let part = lasted(&all).iter().sum::<f32>() / lasted(&all).len() as f32 * rate;
                assert!((0.6..0.9).contains(&part), "{fps} {rate}: in the water for {part:.2} of the time of a stroke");
            }
        }
    }

    #[test]
    fn strokes_astern_are_on_l2_and_lighter_strokes_follow_with_speed() {
        let hands = |t: f32, way: f32| USUAL.hands(t * USUAL.rate / 2.0, way);
        let astern = begins(&run(60.0, 5.0, ASTERN, |t| (hands(t, -1.0), -1.0)));
        assert!(astern.len() >= 7 && astern.iter().all(|s| s.2 == L2), "{astern:?}");
        // Both triggers are held: the direction of the blade decides.
        let both = begins(&run(60.0, 5.0, [true; 2], |t| (hands(t, -1.0), 3.0)));
        assert!(both.len() >= 7 && both.iter().all(|s| s.2 == L2 && s.3 == 1.0), "braking has the full force: {both:?}");
        // Setting off.
        let ahead = begins(&run(60.0, 8.0, AHEAD, |t| (hands(t, 1.0), t.min(4.0))));
        assert!(ahead[0].3 > 0.9 && ahead.windows(2).all(|w| w[1].3 <= w[0].3) && ahead.last().unwrap().3 == ROLLING, "{ahead:?}");
    }

    #[test]
    fn a_shaft_at_rest_or_in_the_air_has_no_strokes() {
        for fps in [27.0, 60.0] {
            // Level on the lap, moving a little; held in the water like a rudder; brought back low above the water.
            let level = run(fps, 10.0, AHEAD, |t| (Player { rate: 0.3, tilt: 0.12, sweep: 0.05 }.hands(t * 0.15, 1.0), 2.0));
            let rudder = run(fps, 10.0, AHEAD, |_| (USUAL.hands(0.25, 1.0), 2.0));
            let back = run(fps, 10.0, AHEAD, |t| (USUAL.hands(t * USUAL.rate / 2.0, -1.0), 2.0));
            assert!([&level, &rudder, &back].iter().all(|all| all.is_empty()), "{fps}: {level:?} {rudder:?} {back:?}");
            // Slowing down and stopping in the middle of a stroke: it ends, and no other one begins.
            let phase = |t: f32| if t < 3.0 { t * 0.8 } else { 2.4 + 0.15 * (1.0 - (-(t - 3.0) * 5.0).exp()) };
            let stops = run(fps, 8.0, AHEAD, |t| (USUAL.hands(phase(t), 1.0), 1.0));
            assert_eq!(begins(&stops).len(), lasted(&stops).len(), "{fps}");
            assert!(stops.last().unwrap().0 < 3.8, "{fps}: {:?}", stops.last());
        }
    }

    #[test]
    fn a_shallow_style_is_detected_after_a_few_seconds() {
        let shallow = Player { tilt: 0.3, ..USUAL };
        let strokes = begins(&run(30.0, 12.0, AHEAD, |t| (shallow.hands(t * 0.8, 1.0), 1.0)));
        let later = strokes.iter().filter(|s| s.0 > 4.0).count();
        assert!((11..=14).contains(&later), "{strokes:?}");
    }

    #[test]
    fn lost_hands_end_the_stroke() {
        let lost = |t: f32| (2.2..4.0).contains(&t);
        for (name, instead) in [("at one point", [[0.0; 3]; 2]), ("not a number", [[f32::NAN; 3]; 2]), ("apart", [[-1.0, 0.0, 0.3], [1.0, 0.0, 0.0]])] {
            let all = run(60.0, 6.0, AHEAD, |t| (if lost(t) { instead } else { USUAL.hands(t * 0.8, 1.0) }, 1.0));
            assert!(all.iter().all(|a| !(2.3..4.0).contains(&a.0)), "{name}: {all:?}");
            assert!(begins(&all).iter().any(|s| s.0 > 4.0), "{name}: they go on afterwards");
        }
        // A long frame.
        let mut paddle = Paddle::NEW;
        (0..14).for_each(|n| { paddle.step(0.02, USUAL.hands(n as f32 * 0.016, 1.0), 0.0, AHEAD); });
        assert!(paddle.stroke.is_some());
        assert!(matches!(paddle.step(0.6, USUAL.hands(0.7, 1.0), 0.0, AHEAD), [Some(Does::Ends { blade: 1, .. }), None]));
    }

    /// Waves tilt the player with the kayak; what remains is a small, slow movement of the hands and noise.
    #[test]
    fn waves_and_turns_add_no_strokes() {
        let mut dice = 1u32;
        let mut noise = move || { dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (dice >> 16) as f32 / 65_536.0 - 0.5 };
        let shakes: Vec<f32> = (0..1000).map(|_| 0.02 * noise()).collect();
        for fps in [27.0, 60.0] {
            let all = run(fps, 10.0, AHEAD, |t| {
                let n = (t * fps) as usize * 6;
                let roll = 0.06 * (TAU * 0.4 * t).sin();
                let mut hands = USUAL.hands(t * 0.8, 1.0);
                hands.iter_mut().flatten().enumerate().for_each(|(i, x)| *x += shakes[(n + i) % 1000]);
                (hands.map(|[x, y, z]| [x, y, z + roll * x]), 2.0)
            });
            let strokes = begins(&all);
            assert!((14..=17).contains(&strokes.len()) && strokes.windows(2).all(|w| w[0].1 != w[1].1), "{fps}: {strokes:?}");
        }
    }

    #[test]
    fn the_resistance_rises_within_20_ms_and_slips_away() {
        let pull = Pull { slot: R2, hard: 1.0, began: 1000, ended: None };
        for level in 1..=3 {
            let full = ADDS[usize::from(level)];
            let rises = [999, 1000, 1020, 1045, 1160].map(|ms| pull.adds(level, ms));
            assert!(rises[0] == 0 && rises[1] > 0 && rises.is_sorted() && rises[3] == full && rises[4] == full, "{rises:?}");
            let falls = [1149, 1150, 1180, 1215, 3000].map(|ms| Pull { ended: Some(1150), ..pull }.adds(level, ms));
            assert!(4 * pull.adds(level, 1400) <= full + 4, "little is left of a long stroke");
            assert!(falls[0] == full && falls[1] < full && falls[2] > 0 && falls[2] < falls[1] && falls[3..] == [0; 2], "{falls:?}");
            assert!(Pull { hard: ROLLING, ..pull }.adds(level, 1100) >= 6, "noticeable at speed");
        }
        let felt = Felt { pulls: [None, Some(pull)], at: 1100 };
        assert_eq!(felt.now(2, [true; 2], 1110), [None, Some(Over::Beat(0, 12))]);
        assert_eq!([felt.now(0, [true; 2], 1110), felt.now(2, ASTERN, 1110), felt.now(2, [true; 2], 1100 + STALE + 1)], [[None; 2]; 3], "off, not held, paused");
    }

    /// Through the natives: the hands of the player in the world, the kayak turned and tilted.
    #[test]
    fn the_hands_are_read_relative_to_the_kayak() {
        static AT: Mutex<f32> = Mutex::new(0.0);
        let cells = |p: Place| [u64::from(p[0].to_bits()) | u64::from(p[1].to_bits()) << 32, u64::from(p[2].to_bits())];
        // World positions carry the number of the hand; the offset is what the title would calculate.
        let api = crate::vh::fake::game(Box::new(move |id, given| match id {
            PLAYER_PED_ID => Some([7, 1]),
            BONE_INDEX => Some([5, 0]),
            BONE_COORDS => Some(cells([100.0 + HANDS.iter().position(|h| *h == given[2]).unwrap() as f32, 200.0, 3.0])),
            FRAME_TIME => Some([(1.0f32 / 60.0).to_bits().into(), 0]),
            SEEN_FROM => {
                assert_eq!((given.len(), &given[..2], given[3] as u32), (4, &[9, 1][..], 3.0f32.to_bits()));
                let hand = (f32::from_bits(given[2] as u32) - 100.0) as usize;
                Some(cells(USUAL.hands(*AT.lock().unwrap() * 0.8, 1.0)[hand]))
            }
            _ => None,
        }));
        let mut ride = Ride::NEW;
        let mut all = Vec::new();
        for n in 0..300 {
            *AT.lock().unwrap() = n as f32 / 60.0;
            all.extend(ride.look(&api, [9, 1], 1.0, [0, 255]).into_iter().flatten());
        }
        let count = |of: fn(&Does) -> bool| all.iter().filter(|d| of(d)).count();
        assert!(ride.known && (7..=9).contains(&count(|d| matches!(d, Does::Begins { slot: R2, .. }))), "{all:?}");
        assert_eq!(count(|d| matches!(d, Does::Splash { .. })), count(|d| matches!(d, Does::Begins { .. })));
        assert!(ride.look(&crate::vh::fake::game(Box::new(|_, _| None)), [9, 1], 1.0, [0, 255]) == [None; 3] && !ride.known, "no hands, no strokes");
    }
}
