//! The fishing line as the title's script handles it, for the haptics (haptics/fishing.rs): the speed of the reel, the
//! tension of the line, the pull of the fish, and the positions of lure and fish.
//!
//! The script passes most of these values to natives of the title. Watchers (`Api::watch`) read them along; nothing is
//! changed. The names of these natives are estimates, their parameters were read in the title's code (build 1.0.2.1).
//! What is not available is replaced: the reel by the rotation of the right stick, the pull of the fish by the title's
//! haptic sound of a tug, the flight of the lure by its whirr and by the phases that fishing.rs detects.
//!
//! Whether a fish is on the line is shown by the sounds that the script loops ([`LOOPS`]).

use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Instant;

use crate::haptics::fishing::{Event, happens};
use crate::haptics::measure::ON;
use crate::vh::Api;

/// _GET_FISHING_REEL_INPUT (ped, float*) -> bool, called by the script in each frame. The value is a share of the full
/// speed, negative while line is let out. It is the same for each way of reeling: turning the stick, holding a button
/// or pushing the stick.
const REEL_INPUT: u64 = 0x790A_5E64_74E3_089F;
/// _SET_FISHING_ROD_LINE_TENSION (ped, float): from 0 to 1, where the line breaks.
const LINE_TENSION: u64 = 0x7340_6ED1_1F40_30B6;
/// _UPDATE_FISHING_ROD_FISH_STRENGTH (ped, float): jumps up when the fish pulls, then decays by a tenth per step.
const FISH_STRENGTH: u64 = 0x1327_1B19_192B_EE83;
/// _SET_ACTIVE_FISHING_LINE_TARGET (ped, fish, float, float): the fish on the hook.
const LINE_TARGET: u64 = 0x13BA_7A0C_1198_78CD;
/// _STAT_FISH_CAUGHT (ped, size class, weight in pounds).
const FISH_CAUGHT: u64 = 0x2147_1241_3F4F_66B0;
/// _GET_FISHING_TACKLE_ENTITY (ped) -> entity: the lure.
const LURE: u64 = 0x516C_CA3A_3FB3_7DC3;
/// GET_ENTITY_COORDS (entity, bool) -> vector.
const COORDS: u64 = 0x6C66_0BB2_5792_A0F9;

/// The set of the two sounds that the script loops while the rod is in the player's hands: one from the first tug of a
/// fish to the end of the fight, the other one for the rest of the time.
const LOOPS: u32 = 0x7F34_AB73;
const FISH_ON: u32 = 0xFA84_C3FC;
const NO_FISH: u32 = 0x71C2_1326;

type Place = [f32; 3];

/// Shortest and longest time between two positions (s): closer ones are too noisy for a speed, more distant ones do not
/// provide it.
const SAMPLES: [f64; 2] = [0.024, 0.25];
/// Speed of the lure (m/s) from which on the line goes out; above the second value it has been moved by the title.
const OUT: [f32; 2] = [6.0, 90.0];
/// The lure is down once its speed is below this share of the highest one and below this value (m/s), no earlier than
/// this after the line went out (s).
const DOWN: (f32, f32, f64) = (0.35, 3.5, 0.25);

/// The flight of the lure.
#[derive(Clone, Copy)]
struct Flight {
    last: Option<(f64, Place)>,
    /// Highest speed (m/s; 0: the line has not gone out yet), and when it went out.
    most: f32,
    since: f64,
}

impl Flight {
    const NEW: Self = Self { last: None, most: 0.0, since: 0.0 };

    /// The next position. Returns when the line goes out, and when the lure is down.
    fn step(&mut self, at: f64, place: Place) -> Option<Event> {
        let Some((before, was)) = self.last else {
            self.last = Some((at, place));
            return None;
        };
        let passed = at - before;
        if passed < SAMPLES[0] {
            return None;
        }
        self.last = Some((at, place));
        let speed = far(place, was) / passed as f32;
        if passed > SAMPLES[1] || !(speed <= OUT[1]) {
            return None;
        }
        if self.most == 0.0 {
            if speed < OUT[0] {
                return None;
            }
            (self.most, self.since) = (speed, at);
            return Some(Event::Cast);
        }
        self.most = self.most.max(speed);
        let (share, slow, least) = DOWN;
        (speed < share * self.most && speed < slow && at - self.since >= least).then_some(Event::Splash)
    }
}

fn far(a: Place, b: Place) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

/// A pull of the fish: the strength rises by this factor and by this amount; and the shortest time between two (s).
const RISES: (f32, f32) = (1.25, 0.02);
const APART: f64 = 0.35;
/// A strength below this share of the fish's highest one is no pull.
const WEAK: f32 = 0.15;
/// Tension above which the line can break, and below which the script has reset it.
const BREAKS: [f32; 2] = [0.95, 0.05];
/// Weight in pounds of the smallest and the largest fish, and the size that is used if it is not known.
const POUNDS: [f32; 2] = [1.0, 60.0];
const MEDIUM: f32 = 0.4;
/// Time (s) after the end of a fight at which the line counts as broken if the fish has not been landed; and the time
/// after the strike within which the fish has only got away.
const WAITS: f64 = 0.25;
const EARLY: f64 = 1.0;
/// Time (s) for which a landing is accepted after the player has stopped reeling, and after the line has broken: the
/// same animation is played when the rod is taken out.
const LANDS: [f64; 2] = [5.0, 2.0];
/// Before every time of [`now`], which begins at 0 with the first call.
const NEVER: f64 = -1.0;

/// The fish on the hook.
#[derive(Clone, Copy)]
struct Fight {
    /// The strike has been made; the fish is on the hook; and until when its landing is accepted (s; [`NEVER`]: not at all).
    struck: bool,
    hooked: bool,
    lands: f64,
    /// The line has broken or the fish has been landed: the script may go on reporting its strength for a while.
    over: bool,
    /// Time of the strike, and time since which the fish is no longer on the line (s; 0: it still is).
    since: f64,
    gone: f64,
    /// Last strength, the highest one, and the time of the last pull (s); last tension.
    strength: f32,
    most: f32,
    pulled: f64,
    tense: f32,
    /// Side of the fish as seen by the camera, -1 to 1; weight in pounds, 0: unknown.
    side: f32,
    pounds: f32,
}

impl Fight {
    const NEW: Self = Self { struck: false, hooked: false, lands: NEVER, over: false, since: 0.0, gone: 0.0, strength: 0.0, most: 0.0, pulled: 0.0, tense: 0.0, side: 0.0, pounds: 0.0 };

    /// The fish is on the hook. Returns an event the first time.
    fn hook(&mut self, at: f64) -> Option<Event> {
        if self.hooked || self.over {
            return None;
        }
        (self.struck, self.hooked, self.lands, self.pulled, self.since, self.gone) = (true, true, f64::MAX, at, at, 0.0);
        Some(Event::Hooked)
    }

    /// The script reports the strength of the fish.
    fn pulls(&mut self, at: f64, strength: f32) -> Option<Event> {
        let was = std::mem::replace(&mut self.strength, strength);
        self.most = self.most.max(strength);
        if !self.struck || strength <= 0.0 {
            return None;
        }
        if !self.hooked {
            return self.hook(at);
        }
        let (by, least) = RISES;
        let rises = strength > by * was + least && strength > WEAK * self.most;
        if rises { self.pull(at, strength / self.most) } else { None }
    }

    /// The title plays its haptic sound of a tug.
    fn tugs(&mut self, at: f64) -> Option<Event> {
        if self.hooked { self.pull(at, 0.7) } else { None }
    }

    fn pull(&mut self, at: f64, strength: f32) -> Option<Event> {
        if at - self.pulled < APART {
            return None;
        }
        self.pulled = at;
        Some(Event::Pull { strength, side: self.side })
    }

    /// The script reports the tension of the line. A reset from the highest tension means that the line has broken.
    fn tension(&mut self, at: f64, tension: f32) -> Option<Event> {
        let was = std::mem::replace(&mut self.tense, tension);
        if !self.hooked || was < BREAKS[0] || tension > BREAKS[1] {
            return None;
        }
        (self.hooked, self.over, self.lands) = (false, true, at + LANDS[1]);
        Some(Event::Breaks)
    }

    /// The script no longer plays the sound of a fish on the line.
    fn lost(&mut self, at: f64) {
        if self.hooked && at - self.since < EARLY {
            (self.hooked, self.over, self.lands) = (false, true, NEVER);
        } else if self.hooked {
            self.gone = at;
        }
    }

    /// Each frame: the line has broken if nothing else explains the end of the fight.
    fn breaks(&mut self, at: f64) -> Option<Event> {
        if !self.hooked || self.gone == 0.0 || at - self.gone < WAITS && self.tense < BREAKS[0] {
            return None;
        }
        (self.hooked, self.over, self.lands) = (false, true, at + LANDS[1]);
        Some(Event::Breaks)
    }

    /// The player no longer reels.
    fn ends(&mut self, at: f64) {
        if self.hooked {
            (self.hooked, self.lands) = (false, at + LANDS[0]);
        }
        self.struck = false;
    }

    /// The player holds the fish.
    fn landed(&mut self, at: f64) -> Option<Event> {
        if at > self.lands {
            return None;
        }
        (self.hooked, self.over, self.lands) = (false, true, NEVER);
        let size = if self.pounds > 0.0 { ((self.pounds / POUNDS[0]).ln() / (POUNDS[1] / POUNDS[0]).ln()).clamp(0.0, 1.0) } else { MEDIUM };
        Some(Event::Landed(size))
    }
}

/// Speeds (m/s) at which the fish takes line: the lowest that counts, and the one for the fastest clicks.
const TAKES: [f32; 2] = [0.6, 3.0];
/// Time constant (s) of the speed of the fish.
const SMOOTH: f64 = 0.20;

/// The distance of the fish: how fast it takes line.
#[derive(Clone, Copy)]
struct Distance {
    last: Option<(f64, f32)>,
    speed: f32,
}

impl Distance {
    const NEW: Self = Self { last: None, speed: 0.0 };

    fn step(&mut self, at: f64, distance: f32) {
        let Some((before, was)) = self.last else {
            self.last = Some((at, distance));
            return;
        };
        let passed = at - before;
        if passed < SAMPLES[0] {
            return;
        }
        self.last = Some((at, distance));
        let speed = (distance - was) / passed as f32;
        if passed > SAMPLES[1] || !(speed.abs() < OUT[1]) {
            self.speed = 0.0;
        } else {
            self.speed += (speed - self.speed) * (passed / (passed + SMOOTH)) as f32;
        }
    }

    /// Speed of the line that runs out, as a share of the fastest; 0: none.
    fn runs(&self) -> f32 {
        if self.speed < TAKES[0] { 0.0 } else { (self.speed / TAKES[1]).min(1.0) }
    }
}

/// Full speed of the reel by the stick (turns per second), and the deflection (of 127) from which on its direction
/// counts.
const TURNS: f32 = 2.0;
const DEFLECTED: f32 = 60.0;

/// The reel by the rotation of the right stick, where the title's value is not available.
#[derive(Clone, Copy)]
struct Crank {
    last: Option<(f64, f32)>,
    speed: f32,
}

impl Crank {
    const NEW: Self = Self { last: None, speed: 0.0 };

    /// Share of the full speed, for the position (x, y) of the stick, 128 in the middle.
    fn step(&mut self, at: f64, stick: [u8; 2]) -> f32 {
        use std::f32::consts::{PI, TAU};
        let [x, y] = stick.map(|v| f32::from(v) - 128.0);
        if x.hypot(y) < DEFLECTED {
            *self = Self::NEW;
            return 0.0;
        }
        let angle = y.atan2(x);
        let Some((before, was)) = self.last else {
            self.last = Some((at, angle));
            return 0.0;
        };
        let passed = at - before;
        if passed >= SAMPLES[0] {
            self.last = Some((at, angle));
            let turned = (angle - was + PI).rem_euclid(TAU) - PI;
            let speed = turned.abs() / TAU / passed as f32 / TURNS;
            self.speed += (speed - self.speed) * (passed / (passed + 0.06)) as f32;
        }
        self.speed.min(1.0)
    }
}

/// All that is known about the line.
struct Line {
    flight: Option<Flight>,
    /// The line of this cast has not gone out yet; its splash is still to come.
    cast: bool,
    splash: bool,
    fight: Fight,
    distance: Distance,
    crank: Crank,
    /// The fish as an entity, and when it was last reported (s).
    fish: ([u64; 2], f64),
}

static LINE: Mutex<Line> =
    Mutex::new(Line { flight: None, cast: false, splash: false, fight: Fight::NEW, distance: Distance::NEW, crank: Crank::NEW, fish: ([0; 2], 0.0) });
/// Speed of the reel as last reported by the script (bits of a float), and when (ms, from 1 on; 0: never).
static REEL: AtomicU32 = AtomicU32::new(0);
static REEL_AT: AtomicU64 = AtomicU64::new(0);
/// Validity of that report (s).
const FRESH: f64 = 0.15;
/// Whether a fish is on the line (0: not known, 1: no, 2: yes), and time of the last report (ms, from 1 on).
static FISH: AtomicU8 = AtomicU8::new(0);
static FISH_AT: AtomicU64 = AtomicU64::new(0);

fn line() -> MutexGuard<'static, Line> {
    LINE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Clock of this module and of the trigger's movement (s).
pub(crate) fn now() -> f64 {
    static BEGAN: LazyLock<Instant> = LazyLock::new(Instant::now);
    BEGAN.elapsed().as_secs_f64()
}

fn tell(event: Option<Event>) {
    if let Some(event) = event {
        happens(event);
    }
}

impl Line {
    /// An event that fishing.rs has detected by the phases of the line.
    fn sees(&mut self, at: f64, event: Event) -> Option<Event> {
        match event {
            // Reported when the lure leaves (`Flight`) or when the title plays the whirr of the line.
            Event::Cast => {
                (self.flight, self.cast, self.splash) = (Some(Flight::NEW), true, true);
                (self.fight, self.distance, self.fish) = (Fight::NEW, Distance::NEW, ([0; 2], 0.0));
                None
            }
            Event::Hooked => self.fight.hook(at),
            Event::Cut => {
                (self.flight, self.cast, self.splash, self.fight) = (None, false, false, Fight::NEW);
                Some(event)
            }
            _ => Some(event),
        }
    }

    /// The position of the lure; None: not available.
    fn lure(&mut self, at: f64, place: Option<Place>) -> Option<Event> {
        let Some(place) = place else {
            self.flight = None;
            return None;
        };
        match self.flight.as_mut()?.step(at, place)? {
            Event::Splash => {
                self.flight = None;
                self.splashes()
            }
            _ => self.leaves(),
        }
    }

    fn leaves(&mut self) -> Option<Event> {
        std::mem::take(&mut self.cast).then_some(Event::Cast)
    }

    fn splashes(&mut self) -> Option<Event> {
        std::mem::take(&mut self.splash).then_some(Event::Splash)
    }

    /// The positions of the player and of the fish, and the camera's direction (degrees from north, counterclockwise).
    fn fish(&mut self, at: f64, player: Place, fish: Place, turned: f32) {
        let [x, y] = [fish[0] - player[0], fish[1] - player[1]];
        let far = x.hypot(y);
        self.distance.step(at, far);
        let (sin, cos) = turned.to_radians().sin_cos();
        self.fight.side = if far > 0.5 && turned.is_finite() { ((x * cos + y * sin) / far).clamp(-1.0, 1.0) } else { 0.0 };
    }
}

/// From fishing.rs, on the sending thread: an event that the phases of the line show.
pub(crate) fn sees(event: Event) {
    tell(line().sees(now(), event));
}

/// From fishing.rs: the title plays its haptic sound of a tug. `splash`: the lure has only just reached the water, so
/// this is its splash.
pub(crate) fn tugs(splash: bool) {
    let mut line = line();
    let event = if splash {
        line.flight = None;
        line.splashes()
    } else {
        line.fight.tugs(now())
    };
    tell(event);
}

/// From fishing.rs: the title plays the whirr of a line that goes out.
pub(crate) fn whirs() {
    tell(line().leaves());
}

/// From fishing.rs, while the lure is in the water. `long`: for more than a second, so that no splash is to come any
/// more.
pub(crate) fn floats(long: bool) {
    let mut line = line();
    (line.fight.over, line.cast) = (false, false);
    if long {
        (line.flight, line.splash) = (None, false);
    } else if line.flight.is_none_or(|f| f.most == 0.0) {
        // The flight could not be observed, or it was too slow.
        line.flight = None;
        tell(line.splashes());
    }
}

/// From fishing.rs: the player no longer reels, because the line is in, the fish is landed or the rod is put away.
pub(crate) fn ends() {
    line().fight.ends(now());
}

/// From fishing.rs, while the player reels in: speed of the reel (share of the full speed, negative: line runs out),
/// and the tension of the line.
pub(crate) fn reels(struck: bool, stick: [u8; 2]) -> [f32; 2] {
    let (at, mut line) = (now(), line());
    line.fight.struck |= struck;
    let crank = line.crank.step(at, stick);
    let reported = REEL_AT.load(Relaxed);
    let speed = if reported != 0 && at - (reported - 1) as f64 / 1000.0 < FRESH { f32::from_bits(REEL.load(Relaxed)) } else { crank };
    let runs = if line.fight.hooked { line.distance.runs() } else { 0.0 };
    [if runs > 0.0 { -runs } else { speed.clamp(-1.0, 1.0) }, line.fight.tense.clamp(0.0, 1.0)]
}

/// Whether a fish is on the line, from its first tug to the end of the fight; None: not known.
pub(crate) fn fish_on() -> Option<bool> {
    let at = FISH_AT.load(Relaxed);
    if at == 0 || now() - (at - 1) as f64 / 1000.0 > 1.0 { None } else { [None, Some(false), Some(true)][usize::from(FISH.load(Relaxed)).min(2)] }
}

/// The sounds that the script loops, in each of its frames.
fn loops(at: f64, sounds: impl Iterator<Item = u32>) {
    let is = sounds.fold(0, |is, sound| match sound {
        FISH_ON => 2,
        NO_FISH => is.max(1),
        _ => is,
    });
    if is == 0 {
        return;
    }
    let was = FISH.swap(is, Relaxed);
    let known = FISH_AT.swap((at * 1000.0) as u64 + 1, Relaxed) != 0;
    if is == 2 && was != 2 {
        // It begins with the first tug.
        crate::fishing::tugged();
    } else if is == 1 && was == 2 {
        line().fight.lost(at);
    }
    if ON && known && is != was {
        tracing::info!("TEST fishing: {at:.3} s: a fish is on the line: {}", is == 2);
    }
}

/// Whether the script reports that the player is reeling, by whichever input.
pub(crate) fn turns() -> bool {
    let reported = REEL_AT.load(Relaxed);
    reported != 0 && now() - (reported - 1) as f64 / 1000.0 < FRESH && f32::from_bits(REEL.load(Relaxed)).abs() > 0.04
}

/// Watcher of the natives above, on the threads of the game's scripts.
unsafe extern "C" fn called(id: u64, cells: *const u64, many: i32, _: *const u64) {
    if cells.is_null() || many < 3 {
        return;
    }
    // SAFETY: that many cells, by contract. An entity is two of them.
    let cell = |i: i32| if i < many { unsafe { *cells.add(i as usize) } } else { 0 };
    let (at, value) = (now(), f32::from_bits(cell(2) as u32));
    if ON {
        trace::keep(id, at, std::array::from_fn(|i| cell(i as i32)));
    }
    match id {
        REEL_INPUT => {
            let to = cell(2) as *const f32;
            if !to.is_null() && to.is_aligned() {
                // SAFETY: the native has just written its result there.
                let speed = unsafe { to.read() };
                if speed.is_finite() {
                    REEL.store(speed.to_bits(), Relaxed);
                    REEL_AT.store((at * 1000.0) as u64 + 1, Relaxed);
                }
            }
        }
        LINE_TENSION if value.is_finite() => tell(line().fight.tension(at, value)),
        FISH_STRENGTH if value.is_finite() => tell(line().fight.pulls(at, value)),
        LINE_TARGET => line().fish = ([cell(2), cell(3)], at),
        FISH_CAUGHT => {
            let (mut line, pounds) = (line(), f32::from_bits(cell(3) as u32));
            if pounds.is_finite() {
                line.fight.pounds = pounds;
            }
            tell(line.fight.landed(at));
        }
        _ => {}
    }
}

/// Registers for the reel, the line and the catch; the result is whether each of them is reported. Also called in the
/// script's first frame (lib.rs).
pub(crate) fn listen(api: &Api) -> [bool; 5] {
    [REEL_INPUT, LINE_TENSION, FISH_STRENGTH, LINE_TARGET, FISH_CAUGHT].map(|id| api.has(id) && api.watch(id, called))
}

/// From the script, in each frame with the rod in the player's hands. `holds`: the player holds up a fish.
pub(crate) fn poll(api: &Api, player: [u64; 2], holds: bool) {
    /// When the watchers were registered last (s): a reload drops them.
    static WATCHED: Mutex<Option<f64>> = Mutex::new(None);
    let at = now();
    {
        let mut watched = WATCHED.lock().unwrap_or_else(|e| e.into_inner());
        if watched.is_none_or(|w| at - w >= 10.0) {
            let first = watched.replace(at).is_none();
            let heard = listen(api);
            if ON {
                trace::watch(api);
            }
            if first {
                tracing::info!("fishing: natives of the title's script: reel, tension, strength, fish, catch: {heard:?}");
            }
        }
    }
    if ON {
        trace::tell();
    }
    loops(at, crate::phone::from_set(crate::title::base(), LOOPS));
    let known = |of: [u64; 2]| of != [0; 2];
    let place = |of: [u64; 2]| {
        // A vector is returned as x and y in the first cell and z in the second.
        let [xy, z] = api.ask(COORDS, &[of[0], of[1], 1]);
        let place = [xy as u32, (xy >> 32) as u32, z as u32].map(f32::from_bits);
        (place.iter().all(|x| x.is_finite()) && place != [0.0; 3]).then_some(place)
    };
    let (flies, fish) = {
        let mut line = line();
        if holds {
            let landed = line.fight.landed(at);
            if let Some(Event::Landed(size)) = landed {
                crate::haptics::rod::landed(size);
            }
            tell(landed);
        }
        tell(line.fight.breaks(at));
        (line.flight.is_some(), Some(line.fish.0).filter(|f| line.fight.hooked && known(*f)))
    };
    let can = api.has(COORDS);
    if flies {
        let lure = Some(()).filter(|_| can && api.has(LURE)).map(|_| api.ask(LURE, &player)).filter(|l| known(*l)).and_then(place);
        tell(line().lure(at, lure));
    }
    if let Some(fish) = fish.filter(|_| can)
        && let (Some(player), Some(fish)) = (place(player), place(fish))
    {
        let turned = crate::camera::heading(api);
        line().fish(at, player, fish, turned);
    }
}

/// Diagnostic builds only: writes to the log file what the script reports about the line, whenever it changes clearly.
mod trace {
    use super::*;

    /// The natives above, and further ones whose meaning for the haptics is not known yet; and the change of a value
    /// from which on it is written down again.
    const NATIVES: [(&str, u64, f32); 10] = [
        ("reel input", REEL_INPUT, 0.3),
        ("tension", LINE_TENSION, 0.1),
        ("strength", FISH_STRENGTH, 0.15),
        ("line target", LINE_TARGET, 0.5),
        ("fish caught", FISH_CAUGHT, 0.01),
        ("activity", 0xD24B_F2C8_F2E8_7588, 0.1),
        ("flags", 0x0F45_6975_F690_39B3, 0.5),
        ("line disabled", 0x778A_1EDA_835E_6355, 0.5),
        ("line data", 0xE0F7_7EF5_F108_143D, 1.0),
        ("animation rate", 0x8CFC_4B14_6284_F076, 0.1),
    ];

    /// One call: which native, when, and its cells.
    #[derive(Clone, Copy)]
    struct Call(usize, f64, [u64; 6]);
    static CALLS: Mutex<Vec<Call>> = Mutex::new(Vec::new());

    pub(super) fn watch(api: &Api) {
        for (_, id, _) in NATIVES[5..].iter().filter(|_| !crate::vh::slow()) {
            let _ = api.has(*id) && api.watch(*id, called);
        }
    }

    pub(super) fn keep(id: u64, at: f64, mut cells: [u64; 6]) {
        let Some(which) = NATIVES.iter().position(|n| n.1 == id) else { return };
        let to = cells[2] as *const f32;
        if matches!(NATIVES[which].0, "reel input" | "line data") && !to.is_null() && to.is_aligned() {
            let many = if NATIVES[which].0 == "line data" { 3 } else { 1 };
            // SAFETY: the native has just written that many floats there.
            (0..many).for_each(|i| cells[3 + i] = unsafe { to.add(i).read() }.to_bits().into());
        }
        if let Ok(mut calls) = CALLS.try_lock()
            && calls.len() < 256
        {
            calls.push(Call(which, at, cells));
        }
    }

    /// Writes down the calls whose value has changed clearly.
    pub(super) fn tell() {
        static LAST: Mutex<([Option<[f32; 3]>; NATIVES.len()], u32)> = Mutex::new(([None; NATIVES.len()], 0));
        let calls = CALLS.try_lock().map(|mut calls| std::mem::take(&mut *calls)).unwrap_or_default();
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        for Call(which, at, cells) in calls {
            let (name, _, step) = NATIVES[which];
            let floats: [f32; 3] = match name {
                "reel input" | "line data" => std::array::from_fn(|i| f32::from_bits(cells[3 + i] as u32)),
                "flags" => [cells[2] as u32 as f32, cells[3] as u32 as f32, 0.0],
                "line target" => [cells[2] as u32 as f32, f32::from_bits(cells[4] as u32), f32::from_bits(cells[5] as u32)],
                "fish caught" => [f32::from_bits(cells[3] as u32), 0.0, 0.0],
                "line disabled" => [cells[2] as u32 as f32, 0.0, 0.0],
                _ => [f32::from_bits(cells[2] as u32), 0.0, 0.0],
            };
            let equal = |a: f32, b: f32| a.to_bits() == b.to_bits() || (a - b).abs() < step && (a == 0.0) == (b == 0.0);
            let same = last.0[which].is_some_and(|was| was.iter().zip(floats).all(|(a, b)| equal(*a, b)));
            if same || last.1 >= 1500 {
                continue;
            }
            last.0[which] = Some(floats);
            last.1 += 1;
            tracing::info!("TEST fishing: {at:.3} s: {name} {floats:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Line {
        const NEW: Self = Self { flight: None, cast: false, splash: false, fight: Fight::NEW, distance: Distance::NEW, crank: Crank::NEW, fish: ([0; 2], 0.0) };

        /// A fish on the hook since 1 s.
        fn hooked() -> Self {
            let mut line = Self::NEW;
            assert_eq!((line.sees(0.5, Event::Cast), line.sees(1.0, Event::Hooked)), (None, Some(Event::Hooked)));
            line
        }
    }

    /// Position of the lure over time: at rest beside the player, swung back slowly, thrown at 2 s with this speed
    /// (m/s) and angle (degrees), braked by the air, and floating once it has reached the water 1.5 m below. Also
    /// returns the time of the splash.
    fn thrown(speed: f32, angle: f32) -> (impl Fn(f64) -> Place, f64) {
        let (mut path, mut place) = (vec![[0.0f32, 0.0, 0.0]], [0.0f32, 0.0, 0.0]);
        let mut goes = [speed * angle.to_radians().cos(), speed * angle.to_radians().sin()];
        while place[2] > -1.5 {
            let air = 1.0 - 0.001 * 0.25;
            goes = [goes[0] * air, goes[1] * air - 0.001 * 9.81];
            place = [place[0] + 0.001 * goes[0], 0.0, place[2] + 0.001 * goes[1]];
            path.push(place);
        }
        let lands = 2.0 + 0.001 * path.len() as f64;
        let place = move |t: f64| {
            if t < 2.0 {
                // The swing: 0.8 m in 1.5 s.
                return [-0.8 * (t / 1.5).min(1.0) as f32, 0.0, 0.0];
            }
            let i = (((t - 2.0) * 1000.0) as usize).min(path.len() - 1);
            let floats = if t > lands { 0.04 * ((t - lands) * 7.0).sin() as f32 } else { 0.0 };
            [path[i][0], path[i][1], path[i][2] + floats]
        };
        (place, lands)
    }

    #[test]
    fn a_cast_goes_out_and_comes_down_once() {
        for fps in [24.0, 30.0, 45.0, 60.0, 120.0, 144.0] {
            for (speed, angle) in [(12.0, 45.0), (18.0, 30.0), (9.0, 60.0), (25.0, 20.0)] {
                let (place, lands) = thrown(speed, angle);
                let mut line = Line::NEW;
                line.sees(0.0, Event::Cast);
                let all: Vec<_> = (0..(fps * 7.0) as usize).filter_map(|i| {
                    let at = i as f64 / fps;
                    line.lure(at, Some(place(at))).map(|event| (event, at))
                }).collect();
                let [(Event::Cast, out), (Event::Splash, down)] = all[..] else { panic!("{fps} {speed} {angle}: {all:?}") };
                assert!((2.0..2.1).contains(&out) && (lands..lands + 0.1).contains(&down), "{fps} {speed} {angle}: {out:.3}, {down:.3} instead of {lands:.3}");
            }
        }
    }

    #[test]
    fn a_cast_that_cannot_be_observed_has_its_events_too() {
        let _one = crate::haptics::fishing::alone();
        // Without a position: with the whirr of the line, and as the lure is in the water.
        let mut line = Line::NEW;
        line.sees(0.0, Event::Cast);
        assert_eq!([line.lure(0.0, None), line.leaves(), line.leaves(), line.splashes(), line.splashes()], [None, Some(Event::Cast), None, Some(Event::Splash), None]);
        // Too slow to be a throw: only the splash; none is left over for later.
        crate::haptics::fishing::waiting();
        for (long, meant) in [(false, vec![Event::Splash]), (true, vec![])] {
            sees(Event::Cast);
            super::line().lure(0.0, Some([0.0; 3]));
            super::line().lure(0.1, Some([0.2, 0.0, 0.0]));
            floats(long);
            floats(false);
            assert_eq!(crate::haptics::fishing::waiting(), meant, "{long}");
        }
        // The title's own sound of the splash comes first: no second one follows.
        sees(Event::Cast);
        tugs(true);
        floats(false);
        assert_eq!(crate::haptics::fishing::waiting(), [Event::Splash]);
        *super::line() = Line::NEW;
    }

    /// The script reports a value that jumps up when the fish pulls and then decays by a tenth per frame.
    #[test]
    fn each_pull_of_the_fish_is_one_event() {
        for fps in [30.0, 60.0] {
            let mut fight = Fight::NEW;
            // The values before the strike do not count.
            assert_eq!([0.0, 0.5, 0.4].map(|x| fight.pulls(0.1, x)), [None; 3]);
            fight.struck = true;
            let (mut value, mut all) = (0.0f32, vec![]);
            for i in 0..(fps * 6.0) as usize {
                let at = 1.0 + i as f64 / fps;
                // Pulls of different strength 1.2 s apart, the last one very weak.
                value = match i as f64 / fps % 1.2 {
                    t if t < 1.0 / fps - 1e-9 => [1.0, 0.6, 0.8, 0.3, 0.05][(i as f64 / fps / 1.2) as usize % 5],
                    _ => value * 0.9,
                };
                all.extend(fight.pulls(at, value).map(|event| (event, at)));
            }
            assert_eq!(all[0].0, Event::Hooked, "{fps}: the first one shows that the fish is on the hook");
            let pulls: Vec<f32> = all[1..].iter().map(|(event, _)| if let Event::Pull { strength, .. } = event { *strength } else { panic!("{all:?}") }).collect();
            assert!(pulls.len() == 3 && pulls.iter().zip([0.6, 0.8, 0.3]).all(|(is, meant)| (is - meant).abs() < 0.01), "{fps}: {all:?}");
            // The title's haptic sound of the same pull does not add another one.
            let last = all.last().unwrap().1;
            assert_eq!((fight.tugs(last + 0.2), fight.tugs(last + 2.0)), (None, Some(Event::Pull { strength: 0.7, side: 0.0 })));
        }
    }

    #[test]
    fn the_line_breaks_only_at_the_highest_tension() {
        // Raised by 0.02 and lowered by 0.03 per step.
        let mut line = Line::hooked();
        for i in 0..50 {
            assert_eq!(line.fight.tension(2.0, 0.02 * i as f32), None);
        }
        assert_eq!([1.0, 0.97, 0.94, 0.91].map(|x| line.fight.tension(3.0, x)), [None; 4], "it eases");
        assert_eq!(line.fight.tension(3.1, 0.0), None, "the line is slack: the fish is close");
        assert_eq!([0.98, 0.0, 0.0].map(|x| line.fight.tension(4.0, x)), [None, Some(Event::Breaks), None]);
        // The script goes on reporting the strength; the next cast starts anew.
        assert_eq!((line.fight.pulls(4.1, 0.8), line.fight.pulls(5.0, 1.0), line.fight.tugs(6.0)), (None, None, None));
        line.sees(9.0, Event::Cast);
        line.fight.struck = true;
        assert_eq!(line.fight.pulls(12.0, 0.4), Some(Event::Hooked));
    }

    /// The script's sound of a fish ends: the line has broken, unless something else explains it.
    #[test]
    fn the_end_of_a_fight_without_a_landing_is_a_broken_line() {
        let run = |then: &dyn Fn(&mut Line, f64) -> Option<Event>| {
            let mut line = Line::hooked();
            line.fight.lost(9.0);
            let all: Vec<_> = (0..120).filter_map(|i| {
                let at = 9.0 + f64::from(i) / 30.0;
                then(&mut line, at).or_else(|| line.fight.breaks(at)).map(|event| (event, (100.0 * (at - 9.0)).round()))
            }).collect();
            all
        };
        assert_eq!(run(&|_, _| None), [(Event::Breaks, 27.0)]);
        assert_eq!(run(&|line, at| if at >= 9.1 { line.fight.landed(at) } else { None }), [(Event::Landed(MEDIUM), 10.0)]);
        assert_eq!(run(&|line, at| (at == 9.0).then(|| line.sees(at, Event::Cut)).flatten()), [(Event::Cut, 0.0)]);
        // At the highest tension at once; and nothing if the fish gets away right after the strike.
        let mut line = Line::hooked();
        line.fight.tense = 0.98;
        line.fight.lost(9.0);
        assert_eq!(line.fight.breaks(9.0), Some(Event::Breaks));
        let mut line = Line::hooked();
        line.fight.lost(1.6);
        assert!((0..60).all(|i| line.fight.breaks(1.6 + f64::from(i) / 30.0).is_none()) && line.fight.pulls(2.0, 1.0).is_none());
    }

    /// The two sounds that the script loops show whether a fish is on the line; its beginning is a tug.
    #[test]
    fn the_loops_of_the_script_show_the_fish() {
        let _one = crate::haptics::fishing::alone();
        FISH_AT.store(0, Relaxed);
        FISH.store(0, Relaxed);
        assert_eq!(fish_on(), None);
        let at = now();
        let told = |sounds: &[u32]| {
            loops(at, sounds.iter().copied());
            fish_on()
        };
        assert_eq!([told(&[]), told(&[0x1234]), told(&[NO_FISH]), told(&[]), told(&[FISH_ON]), told(&[NO_FISH, FISH_ON]), told(&[NO_FISH])], [None, None, Some(false), Some(false), Some(true), Some(true), Some(false)]);
        FISH_AT.store(0, Relaxed);
    }

    #[test]
    fn a_fish_is_landed_once_and_only_after_a_fight() {
        let mut line = Line::NEW;
        assert_eq!([0.0, 1.0].map(|at| line.fight.landed(at)), [None; 2], "the rod is taken out, also in the first call of all");
        let mut line = Line::hooked();
        line.fight.pounds = 8.0;
        let Some(Event::Landed(size)) = line.fight.landed(9.0) else { panic!() };
        assert!((size - 0.51).abs() < 0.01 && line.fight.landed(9.1).is_none(), "{size}");
        // Shortly after the end of the fight, but not when the rod is taken out much later.
        for (after, meant) in [(1.0, true), (60.0, false)] {
            let mut line = Line::hooked();
            line.fight.ends(9.0);
            assert_eq!(line.fight.landed(9.0 + after), meant.then_some(Event::Landed(MEDIUM)), "{after}");
        }
        // The player cuts the line.
        let mut line = Line::hooked();
        assert_eq!((line.sees(9.0, Event::Cut), line.fight.landed(9.5)), (Some(Event::Cut), None));
    }

    #[test]
    fn the_stick_turns_the_reel() {
        for (turns, share) in [(0.5, 0.25), (-1.0, 0.5), (2.0, 1.0), (4.0, 1.0)] {
            let mut crank = Crank::NEW;
            let mut last = 0.0;
            for i in 0..400 {
                let at = i as f64 * 0.004;
                let angle = std::f64::consts::TAU * turns * at;
                last = crank.step(at, [angle.cos(), angle.sin()].map(|x| (128.0 + 120.0 * x) as u8));
            }
            assert!((last - share).abs() < 0.05, "{turns}: {last}");
            assert_eq!(crank.step(1.7, [128; 2]), 0.0, "released");
        }
        // Pushed to one side, or at rest.
        for stick in [[250, 128], [130, 126]] {
            let mut crank = Crank::NEW;
            assert!((0..100).all(|i| crank.step(i as f64 * 0.004, stick) == 0.0));
        }
    }

    #[test]
    fn a_fish_that_swims_away_takes_line() {
        for fps in [24.0, 60.0, 144.0] {
            let mut line = Line::hooked();
            // To the north-east of a player whose camera points north, then away at 2 m/s for 1 s, then back.
            let place = |t: f64| { let far = 10.0 + if t < 1.0 { 0.0 } else if t < 2.0 { 2.0 * (t - 1.0) } else { 2.0 - (t - 2.0) } as f32; [far * 0.6, far * 0.8, -1.0] };
            let runs: Vec<f32> = (0..(fps * 3.0) as usize).map(|i| {
                let at = i as f64 / fps;
                line.fish(at, [0.0; 3], place(at), 0.0);
                line.distance.runs()
            }).collect();
            let at = |t: f64| runs[(t * fps) as usize];
            assert!(at(0.9) == 0.0 && (0.55..0.68).contains(&at(1.95)) && at(2.9) == 0.0, "{fps}: {} {} {}", at(0.9), at(1.95), at(2.9));
            assert!((line.fight.side - 0.6).abs() < 0.01, "{}", line.fight.side);
            // The camera points east: the fish is on the left.
            line.fish(3.1, [0.0; 3], [6.0, 8.0, -1.0], -90.0);
            assert!((line.fight.side + 0.8).abs() < 0.01, "{}", line.fight.side);
        }
    }

    /// The natives as the title's script calls them: an entity is two cells; the reel is returned through a pointer.
    #[test]
    fn the_natives_of_the_script_are_read_along() {
        let _one = crate::haptics::fishing::alone();
        *super::line() = Line::NEW;
        crate::haptics::fishing::waiting();
        let call = |id: u64, cells: &[u64]| unsafe { called(id, cells.as_ptr(), cells.len() as i32, std::ptr::null()) };
        let float = |x: f32| u64::from(x.to_bits());
        let speed = -0.6f32;
        call(REEL_INPUT, &[7, 9, (&raw const speed) as u64]);
        assert_eq!((reels(false, [128; 2]), turns()), ([-0.6, 0.0], true));
        // A strike, a pull, tension until the line breaks.
        sees(Event::Cast);
        reels(true, [128; 2]);
        call(FISH_STRENGTH, &[7, 9, float(0.5)]);
        call(LINE_TARGET, &[7, 9, 0x51, 0x52, float(0.0), float(0.0)]);
        call(LINE_TENSION, &[7, 9, float(0.99)]);
        let fish = super::line().fish.0;
        assert_eq!((crate::haptics::fishing::waiting(), fish, reels(true, [128; 2])[1]), (vec![Event::Hooked], [0x51, 0x52], 0.99));
        call(LINE_TENSION, &[7, 9, float(0.0)]);
        call(FISH_CAUGHT, &[7, 9, 1, float(3.0)]);
        assert!(matches!(crate::haptics::fishing::waiting()[..], [Event::Breaks, Event::Landed(_)]));
        // Too few cells, no pointer, not a number.
        call(LINE_TENSION, &[7, 9]);
        call(REEL_INPUT, &[7, 9, 0]);
        call(FISH_STRENGTH, &[7, 9, float(f32::NAN)]);
        assert!(crate::haptics::fishing::waiting().is_empty());
        *super::line() = Line::NEW;
        REEL_AT.store(0, Relaxed);
    }

    /// The script's frame with a title that answers: the lure flies, and the fish is on the right.
    #[test]
    fn lure_and_fish_are_followed_in_the_script() {
        let _one = crate::haptics::fishing::alone();
        *super::line() = Line::NEW;
        crate::haptics::fishing::waiting();
        static AT: Mutex<Place> = Mutex::new([0.0; 3]);
        let vector = |[x, y, z]: Place| [u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32, z.to_bits().into()];
        let api = crate::vh::fake::game(Box::new(move |id, cells| match (id, cells) {
            (LURE, [7, 9]) => Some([0x31, 0x32]),
            (COORDS, [0x31, 0x32, 1]) => Some(vector(*AT.lock().unwrap())),
            (COORDS, [7, 9, 1]) => Some(vector([1.0, 1.0, 1.0])),
            (COORDS, [0x51, 0x52, 1]) => Some(vector([1.0, 9.0, 0.0])),
            (crate::camera::TURNED, [2]) => Some(crate::camera::tests::says([0.0, 90.0])),
            _ => None,
        }));
        sees(Event::Cast);
        for x in [1.0, 1.1, 2.1, 3.1] {
            *AT.lock().unwrap() = [x, 1.0, 1.0];
            poll(&api, [7, 9], false);
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert_eq!(crate::haptics::fishing::waiting(), [Event::Cast]);
        // The camera points west, the fish is to the north.
        sees(Event::Hooked);
        super::line().fish = ([0x51, 0x52], 0.0);
        poll(&api, [7, 9], false);
        assert!((super::line().fight.side - 1.0).abs() < 0.01, "{}", super::line().fight.side);
        poll(&api, [7, 9], true);
        poll(&api, [7, 9], true);
        assert_eq!(crate::haptics::fishing::waiting(), [Event::Hooked, Event::Landed(MEDIUM)]);
        *super::line() = Line::NEW;
    }
}
