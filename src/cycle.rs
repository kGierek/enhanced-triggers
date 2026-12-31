//! R2 on a bicycle: a short resistance for each stroke of the pedals, in time with the feet of the rider.
//!
//! R2 is held for as long as the player pedals, so the strokes have to come from the trigger. The line from the left
//! foot to the right one turns with the cranks. In the plane of the bicycle its direction is the angle of the cranks,
//! independent of the position, the direction and the pitch of the bicycle. A foot pushes hardest where its crank points
//! forwards; the resistance is centred there and is gone at the dead centre. While the feet are still and the bicycle
//! rolls, R2 is free; as they start again, the chain catches with one short beat.
//!
//! If the feet cannot be read, the plain resistance of the pedals remains (`bicycle_pedals`).
//!
//! The same frame reports the freewheel and the bell for the grips (haptics/hub.rs).

use std::collections::VecDeque;
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use crate::ammo::PLAYER_PED_ID;
use crate::craft::Over;
use crate::haptics::measure;
use crate::ride::{PRESSED, SPEED_VECTOR};
use crate::vh::Api;
use crate::wheels::FORWARD;

type Place = [f32; 3];

/// GET_PED_BONE_INDEX, GET_PED_BONE_COORDS, and the left and the right foot (as in steps.rs).
const BONE_INDEX: u64 = 0x41A5_51CE_C0BD_72F7;
const BONE_COORDS: u64 = 0xBF17_94B1_E83F_8039;
const FEET: [u64; 2] = [45454, 33646];

/// Distance between the feet in the plane of the bicycle, twice the length of a crank (m), and across it at most (m).
/// Outside of these the feet are not on the pedals.
const APART: [f32; 2] = [0.15, 0.66];
const ACROSS: f32 = 0.50;
/// Largest plausible turn of the cranks in one frame (rad).
const JUMP: f32 = 1.2;
/// Longest time between two frames (s). After it the movement is evaluated anew.
const GAP: f64 = 0.25;
/// Period over which the speed of the cranks is measured, and the minimum one (s).
const OVER: f64 = 0.13;
const LEAST: f64 = 0.045;
/// Speeds of the cranks (rad/s) above which the feet start, and below which they are still after [`STILL`] (s).
const TURNS: [f32; 2] = [2.0, 1.2];
const STILL: f64 = 0.2;
/// Turn of the cranks before the first stroke (rad): getting on and off moves the feet as well.
const FIRST: f64 = 0.6;
/// Duration of a stroke: share of half a turn, and its limits (s). In the last third the resistance is half as strong.
const SHARE: f32 = 0.32;
const LONG: [f32; 2] = [0.09, 0.14];
const FULL: f64 = 0.66;
/// Time from the command to the controller to the resistance under the finger (s).
const LAG: f32 = 0.020;
/// Duration of the beat as the chain catches, and the pause before the first stroke (s).
const CATCH: f64 = 0.035;
const PAUSE: f64 = 0.050;
/// Speed (m/s) from which on the bicycle rolls: below it, still feet do not free R2.
const ROLLS: f32 = 0.5;
/// INPUT_VEH_HORN (see `PRESSED` in ride.rs), with which a bicycle rings its bell; L3 by default.
const HORN: u64 = 0x63A0_D258;

/// Resistance of a stroke at the level "normal", in half steps of the controller: rolling; added at a standstill, down
/// to 0 at the speed [`ROLLING`] (m/s); added at a fast cadence, between the two values of [`FAST`] (turns per second);
/// added uphill for each unit of the slope, and at most.
const PUSH: f32 = 4.0;
const START: f32 = 2.4;
const ROLLING: f32 = 4.0;
const SPRINT: f32 = 1.6;
const FAST: [f32; 2] = [1.2, 2.0];
const UPHILL: [f32; 2] = [20.0, 3.2];
/// Slopes between which the strokes fade downhill.
const DOWNHILL: [f32; 2] = [-0.06, -0.02];
/// Factors for the levels of the option, and the range of the result. The beat of the chain.
const LEVELS: [f32; 3] = [0.6, 1.0, 1.4];
const RANGE: [f32; 2] = [2.0, 8.0];
const CHAIN: [u8; 3] = [2, 4, 6];
/// At the end of the travel, where R2 is held, these resistances are not noticed: the finger already presses against the
/// stop. In the last zone a stroke therefore begins with this resistance at the levels of the option, for this time (s).
/// The motors need up to 25 ms to reach it.
const HELD: [u8; 3] = [6, 8, 10];
const KNOCK: f64 = 0.050;
/// Speed (m/s) from which on the slope is that of the movement instead of the pitch; time constant of the slope (s).
const MOVES: f32 = 1.5;
const SMOOTH: f32 = 0.4;

/// Limits of the diagnostic lines.
const STROKES: u32 = 40;
const LINES: u32 = 200;

/// Why there are no strokes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lost {
    Unread,
    Close,
    Far,
    Across,
    Jumped,
}
const WHYS: usize = 5;

/// The line from the left foot to the right one, relative to the bicycle (m): ahead, up, to the right.
fn line([left, right]: [Place; 2], nose: Place) -> Option<Place> {
    let [x, y, z] = nose;
    let flat = x.hypot(y);
    if !left.iter().chain(&right).chain(&nose).all(|v| v.is_finite()) || flat < 0.2 {
        return None;
    }
    let d: Place = std::array::from_fn(|i| right[i] - left[i]);
    let aside = [y / flat, -x / flat, 0.0];
    let up = [aside[1] * z, -aside[0] * z, aside[0] * y - aside[1] * x];
    Some([nose, up, aside].map(|axis| (0..3).map(|i| axis[i] * d[i]).sum()))
}

/// Angle of the cranks (rad): 0 with the right foot at the top, increasing as it moves forwards and down.
fn angle(line: Option<Place>) -> Result<f32, Lost> {
    let [ahead, up, aside] = line.ok_or(Lost::Unread)?;
    match ahead.hypot(up) {
        d if d < APART[0] => Err(Lost::Close),
        d if d > APART[1] => Err(Lost::Far),
        _ if aside.abs() > ACROSS => Err(Lost::Across),
        _ => Ok(ahead.atan2(up)),
    }
}

/// A resistance: when it begins, how long it lasts (s), its strength, and that at the beginning in the last zone (half
/// steps).
#[derive(Clone, Copy, PartialEq, Debug)]
struct Push {
    at: f64,
    long: f64,
    firm: u8,
    held: u8,
}

/// What a frame has begun.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Event {
    Catch(Push),
    Stroke { right: bool, push: Push },
}

/// Resistance of a stroke at this level (1 to 3); 0: none. Always whole steps: half steps need a lower power of the
/// motors, and changing it with each stroke delays the stroke.
fn firm(level: u8, speed: f32, slope: f32, turns: f32) -> u8 {
    let share = |x: f32, [from, to]: [f32; 2]| ((x - from) / (to - from)).clamp(0.0, 1.0);
    let start = START * (1.0 - share(speed, [0.0, ROLLING]));
    let all = PUSH + start + SPRINT * share(turns, FAST) + (UPHILL[0] * slope).clamp(0.0, UPHILL[1]);
    let down = share(slope, DOWNHILL);
    let push = all * down * LEVELS[usize::from(level.clamp(1, 3)) - 1];
    if down < 0.25 { 0 } else { (push.clamp(RANGE[0], RANGE[1]) / 2.0).round() as u8 * 2 }
}

/// The cranks, followed from frame to frame. Independent of the game.
struct Crank {
    /// Time and angle of the last frames; the angle is counted on beyond a full turn.
    looks: VecDeque<(f64, f64)>,
    /// Speed (rad/s), and whether the feet turn; the angle at which they started, and since when they have been slow.
    fast: f32,
    turning: bool,
    from: f64,
    slow: Option<f64>,
    /// Number of the half turn of the last stroke; and the end of the pause after the chain has caught (s).
    last: i64,
    after: f64,
    slope: f32,
    lost: Option<Lost>,
}

impl Crank {
    const NEW: Self = Self { looks: VecDeque::new(), fast: 0.0, turning: false, from: 0.0, slow: None, last: i64::MIN, after: 0.0, slope: 0.0, lost: None };

    /// The feet are not on the pedals, or cannot be read.
    fn loses(&mut self, why: Lost) {
        *self = Self { slope: self.slope, lost: Some(why), ..Self::NEW };
    }

    /// Whether the feet are still, in the position for pedalling.
    fn still(&self) -> bool {
        !self.turning && self.slow.is_some() && self.looks.back().zip(self.slow).is_some_and(|((now, _), since)| now - since >= STILL)
    }

    /// One frame: the time (s), the line between the feet, the direction and the velocity of the bicycle (m/s).
    fn step(&mut self, now: f64, line: Option<Place>, nose: Place, goes: Place, level: u8) -> Option<Event> {
        let took = self.looks.back().map_or(0.0, |l| now - l.0);
        let speed = goes[0].hypot(goes[1]);
        let slope = if speed > MOVES { goes[2] / speed } else { nose[2] / nose[0].hypot(nose[1]).max(0.2) };
        if slope.is_finite() {
            self.slope += (slope - self.slope) * if took > 0.0 { (took as f32 / SMOOTH).min(1.0) } else { 1.0 };
        }
        let is = match angle(line) {
            Ok(is) => is,
            Err(why) => {
                self.loses(why);
                return None;
            }
        };
        if took > GAP {
            self.loses(Lost::Jumped);
        }
        let at = match self.looks.back() {
            None => f64::from(is),
            Some(&(_, was)) => {
                let by = (is - was.rem_euclid(f64::from(TAU)) as f32 + PI).rem_euclid(TAU) - PI;
                if by.abs() > JUMP {
                    self.loses(Lost::Jumped);
                    return None;
                }
                was + f64::from(by)
            }
        };
        self.lost = None;
        self.looks.push_back((now, at));
        while self.looks.len() > 2 && self.looks.front().is_some_and(|l| now - l.0 > OVER) {
            self.looks.pop_front();
        }
        let (then, was) = self.looks[0];
        if now - then < LEAST {
            return None;
        }
        self.fast = ((at - was) / (now - then)) as f32;
        let (mut caught, index) = (None, usize::from(level.clamp(1, 3)) - 1);
        if self.fast > TURNS[0] && !self.turning {
            // The chain catches only after the feet were still while the bicycle rolled.
            if self.still() && speed > ROLLS && firm(level, speed, self.slope, 0.0) > 0 {
                let push = Push { at: now, long: CATCH, firm: CHAIN[index], held: HELD[index] };
                self.after = now + CATCH + PAUSE;
                caught = Some(Event::Catch(push));
            }
            (self.turning, self.from, self.last) = (true, was, i64::MIN);
        }
        if self.fast >= TURNS[1] {
            self.slow = None;
        } else if now - *self.slow.get_or_insert(now) >= STILL {
            self.turning = false;
        }
        if caught.is_some() || !self.turning || self.fast < TURNS[1] {
            return caught;
        }
        self.stroke(now, took, at, speed, level)
    }

    /// The stroke that begins before the next frame.
    fn stroke(&mut self, now: f64, took: f64, at: f64, speed: f32, level: u8) -> Option<Event> {
        let half = f64::from(PI);
        let long = (SHARE * PI / self.fast).clamp(LONG[0], LONG[1]);
        let n = (at / half).floor();
        let begins = f64::from(FRAC_PI_2 - self.fast * (long / 2.0 + LAG));
        let until = (n * half + begins - at) / f64::from(self.fast);
        let middle = n * half + f64::from(FRAC_PI_2);
        // One frame in advance, and somewhat more, as the next frame may take longer; not if half of it has already
        // passed.
        if n as i64 <= self.last || until > 1.3 * took || until < -f64::from(long) / 2.0 || middle - self.from < FIRST {
            return None;
        }
        self.last = n as i64;
        let begins = (now + until.max(0.0)).max(self.after);
        let ends = now + until + f64::from(long);
        let firm = firm(level, speed, self.slope, self.fast / TAU);
        if firm == 0 || ends - begins < f64::from(LONG[0]) / 2.0 {
            return None;
        }
        Some(Event::Stroke { right: (n as i64).rem_euclid(2) == 0, push: Push { at: begins, long: ends - begins, firm, held: HELD[usize::from(level.clamp(1, 3)) - 1] } })
    }
}

/// What R2 does, as read by the thread that writes to the controller.
struct Play {
    /// Time of the last frame of the script on a bicycle.
    seen: f64,
    /// The bicycle rolls with still feet.
    free: bool,
    push: Option<Push>,
}

static PLAY: Mutex<Play> = Mutex::new(Play::NEW);

impl Play {
    const NEW: Self = Self { seen: -9.0, free: false, push: None };

    fn frame(&mut self, now: f64, crank: &Crank, speed: f32, event: Option<Event>) {
        self.seen = now;
        self.free = crank.still() && speed > ROLLS;
        if crank.lost.is_some() {
            self.push = None;
        }
        if let Some(Event::Catch(push) | Event::Stroke { push, .. }) = event {
            self.push = Some(push);
        }
    }

    fn at(&self, now: f64) -> Option<Over> {
        // The script does not run, as in the pause menu or while loading.
        if now - self.seen > GAP {
            return None;
        }
        if let Some(Push { at, long, firm, held }) = self.push
            && (at..at + long).contains(&now)
        {
            let (since, half) = (now - at, 2 * firm.div_ceil(4));
            return Some(Over::Held(if since < long * FULL { firm } else { half }, if since < KNOCK { held } else { half }));
        }
        self.free.then_some(Over::Free)
    }
}

fn play() -> MutexGuard<'static, Play> {
    PLAY.lock().unwrap_or_else(|e| e.into_inner())
}

fn clock() -> f64 {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    BEGAN.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// The current effect on R2 of a bicycle, over the resistance of its pedals. None: that resistance alone.
pub(crate) fn now() -> Option<Over> {
    if crate::settings::bicycle_strokes() == 0 {
        return None;
    }
    let play = play();
    play.at(clock())
}

/// Diagnostic builds: a line for the log.
fn note(say: impl FnOnce() -> String) {
    static SAID: AtomicU32 = AtomicU32::new(0);
    if measure::ON && SAID.fetch_add(1, Relaxed) < LINES {
        tracing::info!("cycle: {}", say());
    }
}

/// Diagnostic values of a ride.
struct Told {
    since: f64,
    frames: u32,
    strokes: [u32; 2],
    catches: u32,
    /// Frames without the angle of the cranks, by reason.
    lost: [u32; WHYS],
    /// Range of the line between the feet (m).
    range: [Place; 2],
    /// Fastest cadence (turns per second), range of the slope, time of the last stroke, and sum and number of the times
    /// between two strokes (s).
    top: f32,
    slopes: [f32; 2],
    last: f64,
    apart: (f64, u32),
    /// The path of the feet: until when it is recorded, and its text.
    until: f64,
    path: String,
}

impl Told {
    const NEW: Self = Self {
        since: 0.0, frames: 0, strokes: [0; 2], catches: 0, lost: [0; WHYS], range: [[f32::MAX; 3], [f32::MIN; 3]], top: 0.0, slopes: [0.0; 2], last: -9.0, apart: (0.0, 0), until: 0.0,
        path: String::new(),
    };
    /// Duration of a recorded path and time from one to the next (s).
    const PATH: f64 = 3.0;
    const NEXT: f64 = 40.0;

    fn step(&mut self, now: f64, took: f64, line: Option<Place>, crank: &Crank, speed: f32, event: Option<Event>) {
        use std::fmt::Write;
        self.frames += 1;
        if let Some(line) = line {
            self.range = [std::array::from_fn(|i| self.range[0][i].min(line[i])), std::array::from_fn(|i| self.range[1][i].max(line[i]))];
        }
        if let Some(why) = crank.lost {
            self.lost[why as usize] += 1;
            if self.lost[why as usize] == 1 {
                note(|| format!("no strokes: {why:?}; from the left to the right foot, ahead, up, right (m): {line:.2?}"));
            }
        }
        self.top = self.top.max(crank.fast / TAU);
        self.slopes = [self.slopes[0].min(crank.slope), self.slopes[1].max(crank.slope)];
        match event {
            Some(Event::Catch(push)) => {
                self.catches += 1;
                note(|| format!("the chain catches, {} half steps, at {speed:.1} m/s", push.firm));
            }
            Some(Event::Stroke { right, push }) => {
                let n = self.strokes[0] + self.strokes[1];
                self.strokes[usize::from(right)] += 1;
                let apart = push.at - std::mem::replace(&mut self.last, push.at);
                if apart < 2.0 {
                    self.apart = (self.apart.0 + apart, self.apart.1 + 1);
                }
                if n < STROKES {
                    note(|| {
                        let ((pressed, which), ms) = (crate::pad::face_pressed(), crate::pedals::ticks());
                        format!(
                            "stroke {} {}: in {:.0} ms for {:.0} ms, {} half steps, {apart:.2} s after the last, {:.2} turns/s, {speed:.1} m/s, slope {:.2}, R2 {}, face button {which:#x} {} ms ago",
                            n + 1, ["left", "right"][usize::from(right)], (push.at - now) * 1000.0, push.long * 1000.0, push.firm, crank.fast / TAU, crank.slope, crate::pad::for_triggers().1[1],
                            ms.saturating_sub(pressed).min(99_999),
                        )
                    });
                }
            }
            None => {}
        }
        // The path is recorded from the first movement of the feet on, and again at intervals.
        if self.path.is_empty() && crank.turning && now >= self.until {
            self.until = now + Self::PATH;
        }
        if now < self.until {
            let [ahead, up, aside] = line.unwrap_or([f32::NAN; 3]).map(|v| v * 100.0);
            let mark = match event { Some(Event::Stroke { .. }) => "*", Some(Event::Catch(_)) => "c", None => "" };
            let _ = write!(self.path, " {:.0} {ahead:.0} {up:.0} {aside:.0}{mark};", took * 1000.0);
        } else if !self.path.is_empty() {
            self.shows(now);
        }
    }

    fn shows(&mut self, now: f64) {
        let path = std::mem::take(&mut self.path);
        self.until = now + Self::NEXT;
        note(|| format!("path of the feet, per frame ms, ahead, up, right (cm), * stroke, c chain:{path}"));
    }

    fn ends(&mut self, now: f64) {
        if !self.path.is_empty() {
            self.shows(now);
        }
        let ([low, high], frames) = (self.range, self.frames.max(1));
        note(|| {
            format!(
                "end after {:.0} s, {:.0} frames/s: {} left and {} right strokes, {:.2} s apart, at most {:.2} turns/s, {} times the chain; feet ahead {:.2} to {:.2}, up {:.2} to {:.2}, right {:.2} to {:.2} m; slope {:.2} to {:.2}; frames without: unread, close, far, across, jumped {:?} of {frames}",
                now - self.since, f64::from(frames) / (now - self.since).max(0.001), self.strokes[0], self.strokes[1], self.apart.0 / f64::from(self.apart.1.max(1)), self.top, self.catches,
                low[0], high[0], low[1], high[1], low[2], high[2], self.slopes[0], self.slopes[1], self.lost,
            )
        });
    }
}

struct Watch {
    vehicle: [u64; 2],
    /// Whether both feet are available.
    known: bool,
    /// The button of the bell is held.
    rings: bool,
    last: f64,
    crank: Crank,
    told: Told,
}

static WATCH: Mutex<Watch> = Mutex::new(Watch { vehicle: [0; 2], known: false, rings: true, last: 0.0, crank: Crank::NEW, told: Told::NEW });

/// Called by the script in every frame in which the player is in `vehicle`.
pub(crate) fn poll(api: &Api, vehicle: [u64; 2]) {
    let rides = crate::ride::kind() == Some(crate::ride::Kind::Bicycle) && crate::title::class() != 7;
    let level = crate::settings::bicycle_strokes();
    let grips = crate::haptics::is_new() && crate::settings::haptics_bicycle() > 0.0;
    if !rides || level == 0 && !grips {
        return leaves();
    }
    WATCH.lock().unwrap_or_else(|e| e.into_inner()).look(api, vehicle, level, clock());
}

/// Called by the script when the player is not on a bicycle.
pub(crate) fn leaves() {
    let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    if watch.vehicle != [0; 2] {
        watch.told.ends(clock());
        (watch.vehicle, watch.crank, watch.told) = ([0; 2], Crank::NEW, Told::NEW);
        *play() = Play::NEW;
        crate::haptics::hub::coasts(None);
    }
}

impl Watch {
    fn look(&mut self, api: &Api, vehicle: [u64; 2], level: u8, now: f64) {
        let there = [PLAYER_PED_ID, BONE_INDEX, BONE_COORDS, FORWARD, SPEED_VECTOR].map(|id| api.has(id));
        let player = if there == [true; 5] { api.ask(PLAYER_PED_ID, &[]) } else { [0; 2] };
        if vehicle != self.vehicle {
            let found = FEET.map(|foot| player != [0; 2] && api.ask(BONE_INDEX, &[player[0], player[1], foot])[0] as i32 > 0);
            (self.vehicle, self.known, self.crank, self.told) = (vehicle, found == [true; 2], Crank::NEW, Told { since: now, ..Told::NEW });
            // A button that is held while the player gets on does not ring.
            self.rings = true;
            *play() = Play::NEW;
            note(|| {
                // INPUT_VEH_PUSHBIKE_SPRINT, INPUT_VEH_PUSHBIKE_PEDAL: whether the title has controls of these names.
                let controls = crate::title::controls(&[0xF03E_E151, 0xFD8D_64A7]).map(|all| all.iter().map(Option::is_some).collect::<Vec<_>>());
                format!("a ride begins, level {level}; natives {there:?}, left and right foot {found:?}, controls sprint and pedal {controls:?}")
            });
        }
        let pressed = crate::pad::held() & crate::pad::L3 != 0 || api.has(PRESSED) && api.ask(PRESSED, &[0, HORN])[0] & 0xFF != 0;
        if pressed && !std::mem::replace(&mut self.rings, pressed) {
            crate::haptics::hub::rings();
        }
        self.rings = pressed;
        let took = now - std::mem::replace(&mut self.last, now);
        if !self.known || player == [0; 2] || took <= 0.0005 {
            return;
        }
        // A vector is returned as x and y in the first cell, z in the second.
        let place = |c: [u64; 2]| [c[0] as u32, (c[0] >> 32) as u32, c[1] as u32].map(f32::from_bits);
        let feet = FEET.map(|foot| place(api.ask(BONE_COORDS, &[player[0], player[1], foot, 0, 0])));
        let [nose, goes] = [api.ask(FORWARD, &vehicle), api.ask(SPEED_VECTOR, &[vehicle[0], vehicle[1], 0])].map(place);
        let (line, speed) = (line(feet, nose), goes[0].hypot(goes[1]));
        let event = self.crank.step(now, line, nose, goes, level);
        play().frame(now, &self.crank, speed, event);
        crate::haptics::hub::coasts((self.crank.still() && speed > ROLLS).then_some(speed));
        if measure::ON {
            self.told.step(now, took, line, &self.crank, speed, event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ride: cadence (turns per second) and speed (m/s) at a time, slope, direction (rad), frame rate.
    struct Ride<'a> {
        turns: &'a dyn Fn(f64) -> f64,
        speed: f32,
        slope: f32,
        way: f32,
        fps: f64,
        level: u8,
    }
    const PLAIN: Ride = Ride { turns: &|_| 1.0, speed: 6.0, slope: 0.0, way: 0.0, fps: 60.0, level: 2 };

    /// Position of the feet with the cranks at `angle`: cranks of 17 cm, 26 cm apart, on a bicycle at `at`.
    fn pose(angle: f64, nose: Place, at: Place) -> [Place; 2] {
        let flat = nose[0].hypot(nose[1]);
        let aside = [nose[1] / flat, -nose[0] / flat, 0.0];
        let up = [-nose[0] * nose[2] / flat, -nose[1] * nose[2] / flat, flat];
        [-1.0f32, 1.0].map(|side| {
            let [ahead, high] = [angle.sin() as f32, angle.cos() as f32].map(|v| 0.17 * side * v);
            std::array::from_fn(|i| at[i] + ahead * nose[i] + high * up[i] + 0.13 * side * aside[i])
        })
    }

    impl Ride<'_> {
        /// Runs for this long. Returns the events with the angle of the cranks (turns) at the centre of the resistance,
        /// and what R2 does in every millisecond. `broken`: times at which the feet cannot be read.
        fn run(&self, seconds: f64, broken: impl Fn(f64) -> bool) -> (Vec<(Event, f64)>, Vec<Option<Over>>) {
            let (mut crank, mut play, mut events, mut felt) = (Crank::NEW, Play::NEW, vec![], vec![]);
            let angles: Vec<f64> = (0..(seconds * 1000.0) as usize + 500).scan(0.0, |a, ms| { *a += (self.turns)(ms as f64 / 1000.0) / 1000.0; Some(*a) }).collect();
            let mut frame = 0.0;
            for ms in 0..(seconds * 1000.0) as usize {
                let now = ms as f64 / 1000.0;
                if now >= frame {
                    // Every third frame takes longer.
                    frame += [0.9, 0.9, 1.2][(now * self.fps) as usize % 3] / self.fps;
                    let way = self.way * now as f32;
                    let tilt = self.slope.atan();
                    let nose = [way.sin() * tilt.cos(), way.cos() * tilt.cos(), tilt.sin()];
                    let feet = if broken(now) { [[f32::NAN; 3]; 2] } else { pose(angles[ms] * f64::from(TAU), nose, [100.0 + 5.0 * now as f32, 7.0, 3.0]) };
                    let goes = nose.map(|v| v * self.speed);
                    let event = crank.step(now, line(feet, nose), nose, goes, self.level);
                    play.frame(now, &crank, self.speed, event);
                    if let Some(event @ (Event::Catch(push) | Event::Stroke { push, .. })) = event {
                        events.push((event, angles[((push.at + push.long / 2.0 + f64::from(LAG)) * 1000.0) as usize]));
                    }
                }
                felt.push(play.at(now));
            }
            (events, felt)
        }
    }

    fn strokes(of: &[(Event, f64)]) -> Vec<(bool, Push, f64)> {
        of.iter().filter_map(|&(e, at)| if let Event::Stroke { right, push } = e { Some((right, push, at)) } else { None }).collect()
    }

    #[test]
    fn each_half_turn_is_one_stroke_with_the_crank_forwards() {
        for fps in [27.0, 40.0, 60.0] {
            for turns in [0.6, 1.0, 1.5, 2.2] {
                let (events, felt) = Ride { turns: &|_| turns, fps, ..PLAIN }.run(10.0, |_| false);
                let all = strokes(&events);
                assert_eq!(all.len(), events.len(), "the chain does not catch");
                assert!((all.len() as f64 - 20.0 * turns).abs() <= 1.5, "{fps} {turns}: {}", all.len());
                assert!(all.windows(2).all(|w| w[0].0 != w[1].0), "left and right in turn");
                for (right, push, at) in &all[1..] {
                    let off = (at - if *right { 0.25 } else { 0.75 } + 0.5).rem_euclid(1.0) - 0.5;
                    assert!(off.abs() < 0.05, "{fps} {turns}: {off} turns beside the middle");
                    assert!((0.085..0.145).contains(&push.long), "{push:?}");
                }
                // A gap at each dead centre: the resistance is there for less than half of the time.
                let share = felt.iter().filter(|f| f.is_some()).count() as f64 / felt.len() as f64;
                assert!((0.1..0.45).contains(&share), "{fps} {turns}: {share}");
            }
        }
    }

    #[test]
    fn turning_and_hills_change_nothing_about_the_rhythm() {
        let many = |ride: Ride| strokes(&ride.run(8.0, |_| false).0).len();
        assert_eq!(many(PLAIN), 16);
        for (way, slope) in [(1.5, 0.0), (-2.0, 0.0), (0.0, 0.25), (0.8, 0.12)] {
            assert_eq!(many(Ride { way, slope, ..PLAIN }), 16, "{way} {slope}");
        }
    }

    #[test]
    fn still_feet_free_the_trigger_and_the_chain_catches_once() {
        // Pedals for 3 s, coasts for 2 s, and pedals again.
        let turns = |t: f64| if (3.0..5.0).contains(&t) { 0.0 } else { 1.2 };
        for fps in [27.0, 60.0] {
            let (events, felt) = Ride { turns: &turns, fps, ..PLAIN }.run(8.0, |_| false);
            let catches: Vec<f64> = events.iter().filter_map(|e| if let Event::Catch(push) = e.0 { Some(push.at) } else { None }).collect();
            assert!(catches.len() == 1 && (5.0..5.2).contains(&catches[0]), "{fps}: {catches:?}");
            assert!(felt[3500..4990].iter().all(|f| *f == Some(Over::Free)), "{fps}");
            let next = strokes(&events).iter().map(|s| s.1.at).find(|&at| at > 3.3).unwrap();
            assert!(next - catches[0] >= CATCH + PAUSE - 0.001 && next < 5.7, "{fps}: {next}");
            // Standing still: the plain resistance stays.
            let (events, felt) = Ride { turns: &turns, fps, speed: 0.0, ..PLAIN }.run(5.0, |_| false);
            assert!(felt[3500..].iter().all(Option::is_none) && events.iter().all(|e| matches!(e.0, Event::Stroke { .. })));
        }
    }

    #[test]
    fn slowing_down_makes_the_strokes_rarer_until_they_stop() {
        let (events, _) = Ride { turns: &|t| (1.6 - 0.2 * t).max(0.0), ..PLAIN }.run(10.0, |_| false);
        let at: Vec<f64> = strokes(&events).iter().map(|s| s.1.at).collect();
        let apart: Vec<f64> = at.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(apart.windows(2).all(|w| w[1] > w[0] - 0.02), "{apart:?}");
        assert!(*at.last().unwrap() < 8.0 && at.len() > 8, "{at:?}");
    }

    #[test]
    fn without_the_feet_there_are_no_strokes() {
        let (events, felt) = PLAIN.run(8.0, |t| (3.0..5.0).contains(&t));
        assert!(felt[3050..5000].iter().all(Option::is_none));
        assert!(strokes(&events).iter().all(|s| !(3.0..5.0).contains(&s.1.at)));
        assert!(strokes(&events).iter().any(|s| s.1.at > 5.0), "they return");
        // Feet that are too close, too far apart or beside each other, and a jump.
        let nose = [0.0, 1.0, 0.0];
        let of = |right: Place| angle(line([[0.0; 3], right], nose));
        assert_eq!([of([0.2, 0.05, 0.0]), of([0.2, 0.9, 0.0]), of([0.7, 0.3, 0.0]), of([f32::NAN; 3])], [Err(Lost::Close), Err(Lost::Far), Err(Lost::Across), Err(Lost::Unread)]);
        assert!(of([0.2, 0.34, 0.0]).is_ok_and(|a| (a - FRAC_PI_2).abs() < 1e-3), "the right foot is ahead");
        let mut crank = Crank::NEW;
        crank.step(0.0, line([[0.0; 3], [0.2, 0.34, 0.0]], nose), nose, [0.0; 3], 2);
        crank.step(0.02, line([[0.0; 3], [0.2, -0.34, 0.0]], nose), nose, [0.0; 3], 2);
        assert_eq!(crank.lost, Some(Lost::Jumped));
    }

    #[test]
    fn pedalling_backwards_is_no_stroke() {
        let (events, _) = Ride { turns: &|_| -1.0, ..PLAIN }.run(5.0, |_| false);
        assert!(events.is_empty(), "{events:?}");
    }

    #[test]
    fn nothing_while_the_script_does_not_run() {
        let mut play = Play { seen: 1.0, free: true, push: Some(Push { at: 1.0, long: 0.1, firm: 6, held: 8 }) };
        assert_eq!([1.02, 1.06, 1.08, 1.15, 1.3].map(|now| play.at(now)), [Some(Over::Held(6, 8)), Some(Over::Held(6, 4)), Some(Over::Held(4, 4)), Some(Over::Free), None]);
        (play.free, play.push) = (false, None);
        assert_eq!(play.at(1.1), None);
    }

    #[test]
    fn setting_off_hills_and_sprints_are_heavier() {
        let normal = |speed, slope, turns| firm(2, speed, slope, turns);
        assert_eq!([normal(0.0, 0.0, 1.0), normal(2.0, 0.0, 1.0), normal(6.0, 0.0, 1.0)], [6, 6, 4]);
        assert_eq!([normal(6.0, 0.02, 1.0), normal(6.0, 0.10, 1.0), normal(6.0, 0.4, 1.0)], [4, 6, 8]);
        assert_eq!([normal(6.0, -0.02, 1.0), normal(6.0, -0.06, 1.0), normal(6.0, -0.3, 2.0)], [4, 0, 0]);
        assert_eq!([normal(8.0, 0.0, 1.6), normal(8.0, 0.0, 2.5)], [4, 6]);
        for (speed, slope, turns) in [(0.0, 0.0, 1.0), (6.0, 0.0, 1.0), (6.0, 0.1, 1.0), (9.0, 0.0, 2.0)] {
            let all = [1, 2, 3].map(|level| firm(level, speed, slope, turns));
            assert!(all[0] < all[1] && all[1] < all[2] && all[0] >= 2 && all[2] <= 8, "{all:?}");
        }
    }

    /// What the controller receives, over the default resistance of the pedals. In the last zone, where R2 is held, each
    /// stroke begins with four of the eight steps more than between two strokes, for 50 ms, and with one step more or less
    /// at the other levels; the rest of the travel remains lighter. The power of the motors never changes.
    #[test]
    fn a_stroke_is_noticed_where_r2_is_held() {
        use crate::feel::FREE;
        use crate::trigger::{THROTTLE, encode, settle, strengths};
        let pedals = encode(THROTTLE);
        for (level, at_the_end) in [(1, 4), (2, 5), (3, 6)] {
            for (speed, slope) in [(0.0, 0.0), (6.0, 0.0), (6.0, 0.1), (12.0, 0.3)] {
                let (events, felt) = Ride { level, speed, slope, ..PLAIN }.run(6.0, |_| false);
                let steps = |ms: usize| {
                    let (to, cut) = settle([Some(FREE), Some(felt[ms].map_or(pedals, |over| over.on(pedals)))], true);
                    assert_eq!(cut, 0, "{level} {speed} {slope}: half steps");
                    strengths(&to[1].unwrap())
                };
                for (_, push, _) in &strokes(&events)[1..] {
                    let begins = (push.at * 1000.0).ceil() as usize;
                    assert_eq!([steps(begins - 2)[9], steps(begins)[9], steps(begins + 48)[9]], [1, at_the_end, at_the_end], "{level} {speed} {slope}");
                    assert!(steps(begins)[1..9].iter().all(|&s| (2..=5).contains(&s) && s <= at_the_end), "{:?}", steps(begins));
                    assert!(steps(begins + 60)[9] < at_the_end && steps(begins + 160) == [1; 10]);
                }
            }
        }
    }

    /// The effect on the trigger: over the pedals; not in the pause menu, and not on the trigger of a gun.
    #[test]
    fn the_stroke_is_added_to_the_pedals() {
        use crate::feel::{Now, wanted};
        use crate::trigger::{Options, Style, THROTTLE, Trigger, encode};
        let rides = Now { titles: [Some(Trigger::Off); 2], in_vehicle: true, kind: crate::ride::Kind::Bicycle, ..Now::default() };
        let r2 = |now: Now| wanted(&now, Style::Enhanced, Options { pedals: 1, ..Options::default() })[1];
        let stroke = Now { craft: [None, Some(Over::Held(4, 8))], ..rides };
        assert_eq!([r2(rides), r2(stroke)], [encode(THROTTLE), encode(Trigger::MultiFeedback([1, 3, 3, 3, 3, 3, 3, 3, 3, 5]))].map(Some));
        assert_eq!(r2(Now { craft: [None, Some(Over::Free)], ..rides }), Some(encode(Trigger::Off)));
        assert_eq!(r2(Now { paused: true, ..stroke }), r2(Now { paused: true, ..rides }));
        // The trigger of a gun, and a gun that is aimed with L2.
        let aim = Some(Trigger::MultiFeedback([1, 1, 1, 1, 1, 1, 1, 2, 2, 1]));
        let fires = Some(Trigger::Vibration { position: 1, amplitude: 4, frequency: 10 });
        for titles in [[Some(Trigger::Off), fires], [aim, Some(Trigger::Off)]] {
            let gun = |now: Now| r2(Now { titles, group: crate::trigger::group::PISTOL, ..now });
            assert_eq!(gun(stroke), gun(rides), "{titles:?}");
        }
    }

    /// From the natives to the strokes, and an entity without feet.
    #[test]
    fn a_ride_by_the_natives() {
        use std::sync::Arc;
        use std::sync::atomic::AtomicU64;
        let at = Arc::new(AtomicU64::new(0));
        let ms = at.clone();
        let cells = |[x, y, z]: Place| Some([u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32, u64::from(z.to_bits())]);
        let nose = [0.0, 1.0, 0.0];
        let game = |feet: bool| {
            let ms = ms.clone();
            crate::vh::fake::game(Box::new(move |id, of| {
                let turned = f64::from(TAU) * ms.load(Relaxed) as f64 / 1000.0;
                match id {
                    PLAYER_PED_ID => Some([7, 1]),
                    BONE_INDEX => Some([u64::from(feet) * 5, 0]),
                    BONE_COORDS => cells(pose(turned, nose, [1.0, 2.0, 3.0])[usize::from(of[2] == FEET[1])]),
                    FORWARD if of[..2] == [9, 1] => cells(nose),
                    SPEED_VECTOR => cells([0.0, 5.0, 0.0]),
                    _ => None,
                }
            }))
        };
        for (feet, many) in [(true, 8), (false, 0)] {
            let mut watch = Watch { vehicle: [0; 2], known: false, rings: false, last: 0.0, crank: Crank::NEW, told: Told::NEW };
            let api = game(feet);
            let mut strokes = 0;
            for frame in 1..240u64 {
                at.store(frame * 1000 / 60, Relaxed);
                let was = watch.crank.last;
                watch.look(&api, [9, 1], 2, frame as f64 / 60.0);
                strokes += i32::from(watch.crank.last > was);
            }
            assert!((strokes - many).abs() <= 1, "{feet}: {strokes}");
        }
        *play() = Play::NEW;
    }
}
