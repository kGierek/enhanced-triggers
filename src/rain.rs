//! Intensity of the rain and snow at the player's position, for the haptics (haptics/rain.rs, haptics/snow.rs). The
//! title provides the rain intensity in two ways: as a number requested by a script or by a mod (such as Dynamic
//! Weather & Seasons), or otherwise from the active weathers. The data is only read, in the same way as that mod reads
//! it. All offsets are for build 1.0.2.1.
//!
//! For snow neither of these is sufficient: it also falls in dry weather, and a blizzard has the same number as light
//! snow. Its intensity is derived from the title's own record of the flakes that it generates.
//!
//! With the feel "clear", neither is felt in a fight (fight.rs), and options determine when they are felt on foot: only
//! while standing, also between the steps while walking or jogging, or only while the camera looks up at the sky.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ammo::PLAYER_PED_ID;
use crate::cover::Cover;
use crate::fight::Fight;
use crate::haptics::{How, On};
use crate::loader::peek;
use crate::snow::Lying;
use crate::top::{Seat, Top};
use crate::vh::Api;

/// Three floats: the requested rain intensity (0 to 1; negative: the weather determines it), a value that is not used
/// here, and the share that falls as snow (0 to 1).
const ASKED: usize = 0x9E6_FFD0;
/// Number of weather records, and the pointer to them.
const COUNT: usize = 0xAB4_5E80;
const RECORDS: usize = 0xAB4_5EB8;
/// Indices of the two active weathers in these records, and the progress of the transition from the first to the second
/// (0 to 1).
const SHOWN: usize = 0xAB4_6190;
/// Index of a third weather that is faded in over them (-1: none), the duration of this fade, and its remaining time.
const OVER: usize = 0xAB4_61B0;
/// Size of a weather record, the offset of the pointer to its values, and the offset of the rain intensity in them
/// (bytes).
const RECORD: usize = 0x38;
const NUMBERS: usize = 0x28;
const RAIN: usize = 0x18;

/// Pointer to the title's record of the falling snow (0: none): the number of its precipitation type, and the share of
/// that type's usual number of particles.
const FLAKES: usize = 0x9E6_FE78;
/// The title's precipitation types: their number, the pointer to them, and the size of one (bytes); and which of them
/// is snow, by index and by name hash.
const KINDS: usize = 0x9E6_FC5C;
const KINDS_ARE: usize = 0x9E6_FC60;
const KIND: usize = 0x240;
const ITS_SNOW: (u32, u32) = (4, 0x62F8_544C);
/// Offsets in a precipitation type: the emission rate (a list with a single entry, thousands of particles per second),
/// and the depth of the volume in front of the camera in which the particles appear (m).
const COME: usize = 0x98;
const DEEP: usize = 0x128;
/// The title's own values of both correspond to heavy snow. A weather mod uses less than half of this rate for light
/// snow, and twice the rate for a blizzard.
const HEAVY: (f32, f32) = (1.75, 27.0);
/// Where the weather mod also generates flakes at a greater distance, this first volume has the given depth (m), and
/// its density is higher by the given factor.
const FIRST: (f32, f32) = (30.0, 2.04);

/// Flags of the title, each of which is 1 inside a building. Two set flags are sufficient.
const INSIDE: [usize; 4] = [0x76D_57B2, 0x926_E83C, 0x92D_EF65, 0x99A_AE18];

/// Rain intensity up to which surfaces only become wet and no drops are visible.
const DROPS: f32 = 0.15;
/// Interval between two checks, and the minimum interval between two log lines (ms).
const EVERY: u64 = 100;
const TELLS: u64 = 5000;

/// GET_ENTITY_COORDS (entity, bool) -> vector.
const COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
/// GET_ENTITY_SPEED (entity) -> m/s.
const SPEED: u64 = 0x5ACC_207E_0494_5AEF;
/// Below this share of visible sky, the player counts as being under a roof.
const UNDER: f32 = 0.1;

/// State for the audio thread: the rain intensity in the upper half (`f32` bits), and [`On`] in the lowest byte.
static NOW: AtomicU64 = AtomicU64::new(0);
/// Upper half: snow intensity. Lower half: share of rain and snow that reaches the player past any cover, 0 to 1 (both
/// `f32` bits).
static SNOW: AtomicU64 = AtomicU64::new(0);
/// Horizontal speed of the precipitation relative to the player (m/s, `f32` bits).
static FAST: AtomicU32 = AtomicU32::new(0);
/// Whether precipitation is felt between the player's steps at the present speed.
static BETWEEN: AtomicBool = AtomicBool::new(false);

/// Whether precipitation is felt between two steps (haptics/order.rs), or only while standing. Called on the audio
/// thread.
pub(crate) fn between() -> bool {
    BETWEEN.load(Relaxed)
}

/// Amount of snow on the ground at the player's position, 0 to 1.
pub(crate) use crate::snow::lies;

fn tell([rain, snow]: [f32; 2], on: On, open: f32, fast: f32) {
    NOW.store(u64::from(rain.to_bits()) << 32 | on as u64, Relaxed);
    SNOW.store(u64::from(snow.to_bits()) << 32 | u64::from(open.to_bits()), Relaxed);
    FAST.store(fast.to_bits(), Relaxed);
}

/// Rain or snow of the packed intensity `hard`, as the audio thread is to generate it: none while the script is
/// suspended (pause menu, map, loading), and none if only the other one falls.
fn falls(hard: u64, strength: f32) -> How {
    let hard = f32::from_bits((hard >> 32) as u32);
    let on = [On::Nothing, On::Player, On::Open, On::Roof][(NOW.load(Relaxed) & 3) as usize];
    let open = f32::from_bits(SNOW.load(Relaxed) as u32);
    How { hard, on: if hard > 0.0 && !crate::paused() { on } else { On::Nothing }, strength: open * strength, fast: f32::from_bits(FAST.load(Relaxed)) }
}

pub(crate) fn how() -> How {
    falls(NOW.load(Relaxed), crate::settings::haptics_rain())
}

/// As [`how`], for the snow.
pub(crate) fn snow() -> How {
    falls(SNOW.load(Relaxed), crate::settings::haptics_snow())
}

/// The title's values for rain and snow.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Says {
    /// Intensity of the precipitation; whether it is the requested number or comes from the weather; and the share that
    /// is snow.
    falls: f32,
    asked: bool,
    snow: f32,
    /// Intensity of the falling snow: 0.2 light, 0.5 heavy, 1 blizzard. None: not known, or no snow was requested.
    flakes: Option<f32>,
    /// Sleet: half rain, half snow.
    sleet: bool,
}

impl Says {
    /// Intensity of the rain and of the snow, 0 to 1. Derived from `falls`, both are 0 up to [`DROPS`]; for snow,
    /// `flakes` takes precedence.
    fn each(self) -> [f32; 2] {
        let [rain, snow] = [1.0 - self.snow, self.snow].map(|part| ((self.falls * part - DROPS) / (1.0 - DROPS)).max(0.0));
        let snow = self.flakes.unwrap_or(snow);
        if self.sleet { [rain.max(0.5 * snow), 0.5 * snow] } else { [rain, snow] }
    }
}

/// Rain intensity of the weather with the index `i`.
fn of(records: usize, count: u32, i: i32) -> Option<f32> {
    let i = u32::try_from(i).ok().filter(|&i| i < count)?;
    match peek::<usize>(records + i as usize * RECORD + NUMBERS)? {
        0 => Some(0.0),
        numbers => peek::<f32>(numbers + RAIN).filter(|r| r.is_finite()).map(|r| r.max(0.0)),
    }
}

/// Intensity of the snow that is generated at present, as in [`Says::flakes`]. None: none yet, or the title's data does
/// not have the expected layout.
fn flakes(base: usize) -> Option<f32> {
    let record = peek::<usize>(base + FLAKES)?;
    let kind = peek::<usize>(base + KINDS_ARE)? + ITS_SNOW.0 as usize * KIND;
    let known = peek::<u32>(record)? == ITS_SNOW.0 && peek::<u32>(base + KINDS)? > ITS_SNOW.0 && peek::<u32>(kind)? == ITS_SNOW.1 && peek::<u16>(kind + COME + 8)? == 1;
    if !known {
        return None;
    }
    let (part, come, deep) = (peek::<f32>(record + 4)?, peek::<f32>(peek::<usize>(kind + COME)? + 0x10)?, peek::<f32>(kind + DEEP)?);
    let thick = come / HEAVY.0 / (deep / HEAVY.1).powi(3) / if (deep - FIRST.0).abs() < 0.5 { FIRST.1 } else { 1.0 };
    Some(0.5 * thick * part).filter(|heavy| heavy.is_finite()).map(|heavy| heavy.clamp(0.0, 1.0))
}

/// IS_GAMEPLAY_CAM_RENDERING () -> bool, as in passing.rs.
const GAME_CAM: u64 = 0xB7CB_1BED_799F_158E;
/// Speed up to which precipitation is felt between two steps (m/s), for each choice of the option: only standing, also
/// walking slowly (1.0 to 1.2 m/s; the usual walk is 1.4 to 2.1 m/s), walking, jogging.
const SPEEDS: [f32; 4] = [0.0, 1.2, crate::steps::WALKS, crate::steps::JOGS];
/// Camera pitch from which on the player looks up while walking, if walking counts only then (degrees above the horizon).
/// The usual view is slightly below the horizon.
const RAISED: f32 = 8.0;
/// Time constant with which the player's speed is smoothed (s), as it varies within a stride.
const STRIDE: f32 = 0.3;
/// Hysteresis: looking up ends only this far below the pitch at which it begins (degrees).
const SLACK: f32 = 3.0;
/// Fade-in and fade-out times (s): for starting and ceasing to look up; and for the end and the beginning of a fight.
const LOOKS: [f32; 2] = [0.30, 0.50];
const FIGHTS: [f32; 2] = [1.0, 0.15];
/// Fade-in time after the player has slowed down below the speed up to which precipitation is felt, and fade-out time (s).
const SLOWS: [f32; 2] = [0.45, 0.15];
/// Speed above which the player no longer counts as standing (m/s); and hysteresis: once below a speed limit, the player
/// has to exceed it by this much (m/s).
const STANDS: f32 = 0.5;
const FASTER: f32 = 0.2;

/// Further conditions for precipitation to be felt: the camera pitch, if the option requires it; no fight; and on foot a
/// speed up to the configured one. This does not depend on whether the player's steps are felt. All are faded; their
/// product is a gain from 0 to 1.
struct Lets {
    /// Whether the camera looks up at the sky, or does not have to; its pitch (degrees); whether the player is in a fight;
    /// and whether the player's speed is low enough.
    looks: bool,
    /// The camera looks above the horizon by [`RAISED`]; only determined if the option requires it.
    raised: bool,
    high: f32,
    fights: bool,
    slow: bool,
    /// Fade position of the conditions, 0 to 1. None: the precipitation is just starting, and the state applies without a
    /// fade.
    up: Option<f32>,
    calm: Option<f32>,
    still: Option<f32>,
    /// Smoothed speed of the player (m/s).
    pace: Option<f32>,
    fight: Fight,
}

impl Lets {
    const NEW: Self = Self { looks: false, raised: false, high: 0.0, fights: false, slow: true, up: None, calm: None, still: None, pace: None, fight: Fight::NEW };

    /// One frame of `dt` seconds; returns the gain. `at`: the time (ms), on frames on which the fight is checked again;
    /// `sits`: in a vehicle, where the camera pitch is not considered.
    fn step(&mut self, api: &Api, at: Option<u64>, sits: bool, dt: f32) -> f32 {
        let from = crate::settings::haptics_looks_up().filter(|_| !sits);
        let (gait, only_raised) = crate::settings::haptics_weather_while();
        let only_raised = only_raised && !sits;
        let mut looks_from = |from: f32, already: bool| {
            let shows = !api.has(GAME_CAM) || api.ask(GAME_CAM, &[])[0] & 0xFF != 0;
            self.high = crate::camera::turned(api).map_or(f32::NAN, |[pitch, _]| pitch);
            shows && self.high >= from - if already { SLACK } else { 0.0 }
        };
        self.looks = from.is_none_or(|from| looks_from(from, self.looks));
        self.raised = only_raised && looks_from(RAISED, self.raised);
        if let Some(at) = at {
            self.fights = self.fight.look(api, at, sits);
        }
        let goes = |is: &mut Option<f32>, to: bool, [comes, goes]: [f32; 2]| {
            let is = is.get_or_insert(if to { 1.0 } else { 0.0 });
            *is = if to { (*is + dt / comes).min(1.0) } else { (*is - dt / goes).max(0.0) };
            *is * *is * (3.0 - 2.0 * *is)
        };
        // Without the condition, the camera pitch has no effect.
        if from.is_none() {
            self.up = Some(1.0);
        }
        let most = if only_raised && !self.raised { STANDS } else { SPEEDS[gait.min(SPEEDS.len() - 1)].max(STANDS) };
        let pace = self.pace.get_or_insert(crate::steps::pace());
        *pace += (crate::steps::pace() - *pace) * (dt / STRIDE).min(1.0);
        self.slow = sits || *pace < most + if self.slow { FASTER } else { 0.0 };
        goes(&mut self.up, self.looks, LOOKS) * goes(&mut self.calm, !self.fights, FIGHTS) * goes(&mut self.still, self.slow, SLOWS)
    }

    /// Why nothing is felt, if the gain is 0.
    fn why(&self) -> Option<Is> {
        if self.calm == Some(0.0) { Some(Is::Fights) } else { (self.up == Some(0.0)).then_some(Is::Level) }
    }
}

/// Reads the title's values. None: they are not available or not valid.
fn says(base: usize) -> Option<Says> {
    let part = |x: f32| if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.0 };
    let [asked, _, snow] = peek::<[f32; 3]>(base + ASKED)?;
    let snow = part(snow);
    let (flakes, sleet) = match crate::snow::falls() {
        Some((which @ (2 | 3), heavy)) => (Some(heavy), which == 3),
        Some((4, _)) => (Some(0.0), false),
        // If no snow is requested, the title uses the same type for its hail, which counts as rain.
        _ => (if snow > 0.0 { flakes(base) } else { None }, false),
    };
    if asked.is_finite() && asked >= 0.0 {
        return Some(Says { falls: part(asked), asked: true, snow, flakes, sleet });
    }
    let (count, records) = (peek::<u32>(base + COUNT)?, peek::<usize>(base + RECORDS)?);
    if !(18..=512).contains(&count) {
        return None;
    }
    let [first, next, way] = peek::<[u32; 3]>(base + SHOWN)?;
    let [over, lasts, left] = peek::<[u32; 3]>(base + OVER)?;
    let mut falls = of(records, count, first as i32)?;
    for (i, way) in [(next as i32, f32::from_bits(way)), (over as i32, 1.0 - f32::from_bits(left) / f32::from_bits(lasts))] {
        if i >= 0 {
            falls += (of(records, count, i)? - falls) * part(way);
        }
    }
    Some(Says { falls: part(falls), asked: false, snow, flakes, sleet })
}

/// The resulting state for the player.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Is {
    Unknown,
    Dry,
    /// Surfaces are wet, but no drops are visible yet.
    Wet,
    Falls(On),
    Inside,
    Roof,
    /// Disabled in the options for a car of this kind, or disabled while it is moving.
    Unwanted,
    Drives,
    Under,
    /// The player is in combat; or is not looking up while the option requires it.
    Fights,
    Level,
    /// The game is loading, or is transferring the player to another place.
    Away,
}

impl Is {
    fn name(self) -> &'static str {
        match self {
            Is::Unknown => "not told by the game",
            Is::Dry => "none",
            Is::Wet => "too light to be felt",
            Is::Falls(On::Player) => "on the player",
            Is::Falls(On::Open) => "on the player, in an open vehicle",
            Is::Falls(On::Roof) => "on the roof",
            Is::Falls(On::Nothing) => "nowhere",
            Is::Inside => "none, indoors",
            Is::Roof => "none, under a roof",
            Is::Unwanted => "none, off in this car",
            Is::Drives => "none, driving",
            Is::Under => "none, under water",
            Is::Fights => "none, in a fight",
            Is::Level => "none, not looking up",
            Is::Away => "none, the game loads",
        }
    }
}

/// Returns the title's values, the resulting state, and how many of [`INSIDE`] report the player as indoors. Natives
/// are called only if the state depends on them. `sits`: in a vehicle; the cover above the player is then determined
/// later.
fn look(api: &Api, base: usize, sits: bool) -> (Option<Says>, Is, usize) {
    let says = says(base);
    let is = match says {
        None => Is::Unknown,
        Some(s) if s.each() != [0.0; 2] => Is::Falls(On::Player),
        Some(s) if s.falls < 0.02 => Is::Dry,
        Some(_) => Is::Wet,
    };
    let inside = INSIDE.iter().filter(|&&at| peek::<u8>(base + at) == Some(1)).count();
    if is != Is::Falls(On::Player) {
        return (says, is, inside);
    }
    let is = if crate::watch::taken(api) {
        Is::Away
    } else if inside >= 2 {
        Is::Inside
    } else if sits {
        Is::Falls(On::Roof)
    } else if api.has(PLAYER_PED_ID) && crate::watch::under(api, api.ask(PLAYER_PED_ID, &[])) {
        Is::Under
    } else {
        is
    };
    (says, is, inside)
}

/// State of the log output: time, state and intensity of the last line, and the number of lines.
struct Told {
    last: Option<(u64, Is, f32)>,
    lines: u32,
}

impl Told {
    /// Whether a line is due: the state has changed, or the intensity by at least 0.25, and at least [`TELLS`] ms have
    /// passed since the last line.
    fn step(&mut self, at: u64, is: Is, falls: f32) -> bool {
        let news = self.last.is_none_or(|(then, was, fell)| at.saturating_sub(then) >= TELLS && (is != was || (falls - fell).abs() >= 0.25));
        if !news || self.lines >= 300 {
            return false;
        }
        (self.last, self.lines) = (Some((at, is, falls)), self.lines + 1);
        true
    }

    /// Whether an additional line without such a change is allowed.
    fn more(&mut self) -> bool {
        self.lines += 1;
        self.lines <= 300
    }
}

/// The last observed state, and the cover above the player.
struct Now {
    looked: u64,
    frame: u64,
    says: Option<Says>,
    is: Is,
    inside: usize,
    cover: Cover,
    open: f32,
    /// The player's seat, what the vehicle has above the player, and whether the last ray was cast for that.
    seat: Option<Seat>,
    top: Top,
    turn: bool,
    /// Time at which the cover above the player was last written to the log (ms).
    over: u64,
    /// Whether the player's vehicle is moving, and since when it has been stationary (ms).
    drives: bool,
    stood: u64,
    /// Horizontal speed of the precipitation relative to the player (m/s): from the speed of the vehicle and the wind.
    fast: f32,
    /// Further conditions for rain and snow to be felt.
    lets: Lets,
    /// The snow on the ground.
    lying: Lying,
}

impl Now {
    const NEW: Self =
        Self { looked: 0, frame: 0, says: None, is: Is::Unknown, inside: 0, cover: Cover::NEW, open: 1.0, seat: None, top: Top::NEW, turn: false, over: 0, drives: false, stood: 0, fast: 0.0, lets: Lets::NEW, lying: Lying::NEW };

    /// Processes one frame at the time `at` (ms). Returns a log line if one is due.
    fn step(&mut self, api: &Api, base: usize, at: u64, told: &mut Told) -> Option<String> {
        let looks = at.saturating_sub(self.looked) >= EVERY;
        if looks {
            self.looked = at;
            self.seat = crate::top::seat(api);
            (self.says, self.is, self.inside) = look(api, base, self.seat.is_some());
            match self.seat {
                // Only during precipitation that would be felt.
                Some(seat) if matches!(self.is, Is::Falls(_)) && wanted(self.says) != [false; 2] => self.top.look(api, seat),
                _ => self.top.rest(),
            }
            self.fast = if matches!(self.is, Is::Falls(_)) { self.seat.map_or(0.0, |s| fast(api, s.vehicle)).hypot(crate::snow::wind().unwrap_or(0.0)) } else { 0.0 };
            self.lying.look(api, base, self.seat.map(|s| s.me), self.inside);
        }
        let dt = at.saturating_sub(std::mem::replace(&mut self.frame, at)) as f32 / 1000.0;
        let s = self.says.unwrap_or(Says { falls: 0.0, asked: false, snow: 0.0, flakes: None, sleet: false });
        // Possibly on snow: a room without interior data is recognized by its low ceiling.
        let walks = self.lying.asks() && self.seat.is_none() && treads();
        let [rains, snows] = if matches!(self.is, Is::Falls(_)) { wanted(self.says) } else { [false; 2] };
        // Only if any of it would be felt, and not under a parachute: its canopy would stop the ray.
        let who = if (walks || rains || snows) && !crate::chute::now().0 { who(api, self.seat) } else { None };
        if let Some(seat) = self.seat && matches!(self.is, Is::Falls(_)) {
            // One ray per frame: they alternate, or all check the vehicle's top while the cover above it is not needed.
            let above = rains || snows && self.top.open();
            self.turn = Top::unsure(&seat) && (rains || snows) && !(self.turn && above);
            self.top.step(api, who.filter(|_| self.turn).map(|w| w.0), dt);
            self.is = Is::Falls(if self.top.open() || !Top::unsure(&seat) { On::Open } else { On::Roof });
            if let Some(line) = self.top.news() {
                tracing::info!("haptics: {line}");
            }
        } else {
            self.turn = false;
        }
        let mutes = self.mutes(at);
        let (on, each) = if let (Is::Falls(on), None) = (self.is, mutes) { (on, s.each()) } else { (On::Nothing, [0.0; 2]) };
        // Snow on a roof is not felt.
        let who = who.filter(|_| walks || mutes.is_none() && (rains || snows && on != On::Roof));
        self.open = match who {
            Some((middle, through)) => {
                let round = if self.seat.is_some() { 1.0 } else { 0.5 };
                self.cover.step(api, middle, through, (!self.turn).then_some(round), dt)
            }
            None => {
                self.cover = Cover::NEW;
                1.0
            }
        };
        // Combat, camera pitch and the gaps between steps are considered with the feel "clear" only.
        let new = crate::haptics::is_new();
        let lets = if new && on != On::Nothing {
            self.lets.step(api, looks.then_some(at), self.seat.is_some(), dt)
        } else {
            self.lets = Lets::NEW;
            1.0
        };
        BETWEEN.store(new && crate::settings::haptics_weather_while().0 > 0 && self.seat.is_none() && self.lets.slow, Relaxed);
        tell(each, on, self.open * lets, self.fast);
        self.lying.step(walks && self.cover.low(), walks && self.open < 0.5);
        // Used by the feel "clear" only.
        let falls = walks && crate::haptics::wheels::wanted();
        if looks || !falls {
            crate::snow::stands(api, who.filter(|_| falls));
        }
        let is = if on != On::Nothing && self.open < UNDER { Is::Roof } else { mutes.or(self.lets.why()).unwrap_or(self.is) };
        // A line is also written every 30 s, so that the log output includes the current cover above the player.
        if !told.step(at, is, s.falls.max(s.flakes.unwrap_or(0.0))) && (who.is_none() || on == On::Nothing && !walks || at.saturating_sub(self.over) < 30_000 || !told.more()) {
            return None;
        }
        self.over = at;
        let mut over = who.map_or(String::new(), |(middle, through)| format!("; {}", self.cover.tells(api, middle, through)));
        if on != On::Nothing {
            over += &Some(self.top.tells()).filter(|t| !t.is_empty()).map_or(String::new(), |t| format!("; {t}"));
        }
        Some(self.line(s, is.name(), &over))
    }

    /// Why falling rain or snow is not felt in the player's car, if so: as configured for closed and for open cars.
    /// A boat, a helicopter or a plane counts as closed if it has a cabin, and is handled as on foot without one.
    fn mutes(&mut self, at: u64) -> Option<Is> {
        // The vehicle counts as moving from 1.5 m/s on, and as stationary after one second below 0.7 m/s. This
        // hysteresis avoids repeated changes in slow traffic.
        let speed = crate::ride::speed().unwrap_or(0.0);
        if speed > 0.7 {
            self.stood = at;
        }
        self.drives = speed > 1.5 || self.drives && at.saturating_sub(self.stood) < 1000;
        let (Some(seat), Is::Falls(on)) = (self.seat, self.is) else { return None };
        if on != On::Roof && seat.kind != crate::ride::Kind::Other {
            return None;
        }
        use crate::settings::InACar::*;
        match crate::settings::haptics_in_a_car(on != On::Roof) {
            Off => Some(Is::Unwanted),
            Standing if self.drives => Some(Is::Drives),
            _ => None,
        }
    }

    fn line(&self, s: Says, is: &str, over: &str) -> String {
        let by = if s.asked { "asked for" } else { "by the weather" };
        let heavy = s.flakes.filter(|f| *f > 0.0).map_or(String::new(), |f| format!(", {f:.2} heavy, {:.0} m/s", self.fast));
        let looks = crate::settings::haptics_looks_up().map_or(String::new(), |from| format!("; the camera looks {:+.0} degrees up, {from:.0} wanted", self.lets.high));
        format!("haptics: rain {:.2}, {is} ({by}; snow {:.2}{heavy}; inside {} of 4{over}{looks})", s.falls, s.snow, self.inside)
    }
}

/// Whether steps are enabled, in snow or elsewhere. With the steps in snow off, the lying snow still has to be
/// detected, so that the other steps are omitted there.
fn treads() -> bool {
    crate::settings::haptics_footsteps() > 0.0
}

/// Whether rain and snow would be felt, as they currently fall and with the configured options.
fn wanted(says: Option<Says>) -> [bool; 2] {
    let [rain, snow] = says.map_or([0.0; 2], Says::each);
    [rain > 0.0 && crate::settings::haptics_rain() > 0.0, snow > 0.0 && crate::settings::haptics_snow() > 0.0]
}

/// Speed of the player's vehicle (m/s): from ride.rs while driving, queried from the game for a passenger.
fn fast(api: &Api, vehicle: [u64; 2]) -> f32 {
    let asked = || (vehicle != [0; 2] && api.has(SPEED)).then(|| f32::from_bits(api.ask(SPEED, &vehicle)[0] as u32).abs());
    crate::ride::speed().or_else(asked).filter(|s| s.is_finite()).unwrap_or(0.0)
}

/// The position of the player's centre, and what a ray from there must pass through: the vehicle or the player.
fn who(api: &Api, seat: Option<Seat>) -> Option<([f32; 3], [u64; 2])> {
    if !crate::cover::there(api) || ![PLAYER_PED_ID, COORDS].iter().all(|&id| api.has(id)) {
        return None;
    }
    let me = Some(api.ask(PLAYER_PED_ID, &[])).filter(|me| *me != [0; 2])?;
    // A vector is returned as x and y in the first cell, and z in the second.
    let [xy, z] = api.ask(COORDS, &[me[0], me[1], 1]);
    let through = seat.map(|s| s.vehicle).filter(|v| *v != [0; 2]).unwrap_or(me);
    Some(([xy as u32, (xy >> 32) as u32, z as u32].map(f32::from_bits), through))
}

/// Called by the script every frame.
pub(crate) fn poll(api: &Api) {
    static NOW: Mutex<Now> = Mutex::new(Now::NEW);
    static TOLD: Mutex<Told> = Mutex::new(Told { last: None, lines: 0 });
    if !crate::haptics::plays() || crate::settings::haptics_rain() == 0.0 && crate::settings::haptics_snow() == 0.0 && !treads() {
        crate::snow::rest();
        BETWEEN.store(false, Relaxed);
        return tell([0.0; 2], On::Nothing, 1.0, 0.0);
    }
    let _timed = crate::cost::Timed::start(crate::cost::Site::Rain);
    // SAFETY: only reads the clock.
    let at = unsafe { GetTickCount64() };
    let mut now = NOW.lock().unwrap_or_else(|e| e.into_inner());
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    crate::snow::poll(at);
    if let Some(line) = now.step(api, crate::title::base(), at, &mut told) {
        tracing::info!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

    /// An image of the title that contains only the values read here.
    struct Image {
        base: usize,
        records: Box<[[usize; RECORD / 8]; 20]>,
        _numbers: Vec<Box<[f32; 8]>>,
    }

    impl Image {
        /// `rains`: rain intensity of the weathers 17, 18 and 19. Weather 3 has no values.
        fn new(rains: [f32; 3]) -> Self {
            // SAFETY: allocates new memory.
            let base = unsafe { VirtualAlloc(std::ptr::null(), 0xAB5_0000, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
            assert_ne!(base, 0);
            let numbers: Vec<_> = [0.0].into_iter().chain(rains).map(|r| Box::new(std::array::from_fn(|i| if i * 4 == RAIN { r } else { 9.0 }))).collect();
            let mut records = Box::new([[0; RECORD / 8]; 20]);
            for (i, r) in records.iter_mut().enumerate().filter(|r| r.0 != 3) {
                r[NUMBERS / 8] = numbers[i.saturating_sub(16)].as_ptr() as usize;
            }
            let image = Image { base, records, _numbers: numbers };
            image.put(COUNT, 20u32);
            image.put(RECORDS, image.records.as_ptr() as usize);
            image.put(ASKED, [-1.0f32, 0.0, -1.0]);
            image.weather(0, -1, 0.0, (-1, 0.0, 0.0));
            image
        }

        fn put<T>(&self, at: usize, is: T) {
            // SAFETY: within the memory allocated above; plain values.
            unsafe { ((self.base + at) as *mut T).write_unaligned(is) };
        }

        fn weather(&self, first: i32, next: i32, way: f32, over: (i32, f32, f32)) {
            self.put(SHOWN, [first as u32, next as u32, way.to_bits()]);
            self.put(OVER, [over.0 as u32, over.1.to_bits(), over.2.to_bits()]);
        }

        fn falls(&self) -> Option<f32> {
            says(self.base).map(|s| s.falls)
        }
    }

    impl Drop for Image {
        fn drop(&mut self) {
            // SAFETY: allocated by this object, and no longer in use.
            unsafe { VirtualFree(self.base as *mut _, 0, MEM_RELEASE) };
        }
    }

    const NONE: (i32, f32, f32) = (-1, 0.0, 0.0);

    #[test]
    fn it_rains_as_the_weathers_on_screen_have_it() {
        let image = Image::new([0.8, 0.4, 1.6]);
        let now = |first, next, way, over| {
            image.weather(first, next, way, over);
            image.falls().map(|f| (f * 1000.0).round() / 1000.0)
        };
        assert_eq!(now(0, -1, 0.0, NONE), Some(0.0));
        assert_eq!(now(17, -1, 0.7, NONE), Some(0.8), "no other comes");
        assert_eq!((now(17, 18, 0.25, NONE), now(0, 17, 0.5, NONE), now(17, 0, 1.0, NONE)), (Some(0.7), Some(0.4), Some(0.0)));
        assert_eq!((now(17, 18, f32::NAN, NONE), now(17, 0, 7.0, NONE)), (Some(0.8), Some(0.0)));
        // A third weather over them, after a quarter of its fade, and after all of it.
        assert_eq!((now(0, -1, 0.0, (17, 4000.0, 3000.0)), now(18, 0, 0.5, (17, 4000.0, 0.0))), (Some(0.2), Some(0.8)));
        assert_eq!((now(19, -1, 0.0, NONE), now(3, -1, 0.0, NONE)), (Some(1.0), Some(0.0)), "no more than all, and a weather without numbers");
        // The intensity is unknown for an invalid index and for a table that is not complete yet.
        assert_eq!((now(20, -1, 0.0, NONE), now(-1, -1, 0.0, NONE), now(17, 99, 0.5, NONE)), (None, None, None));
        image.weather(17, -1, 0.0, NONE);
        for count in [0u32, 17, 513] {
            image.put(COUNT, count);
            assert_eq!(image.falls(), None);
        }
        image.put(COUNT, 20u32);
        for wrong in [0usize, 0x10, 0x0008_0000_0000_0000] {
            image.put(RECORDS, wrong);
            assert_eq!(image.falls(), None);
        }
    }

    /// The title's record of the falling snow, and its precipitation types.
    struct Flakes {
        record: Box<[f32; 2]>,
        kinds: Box<[[u32; KIND / 4]; 5]>,
        come: Box<[f32; 8]>,
    }

    impl Flakes {
        fn new(image: &Image) -> Self {
            let mut is = Self { record: Box::new([f32::from_bits(4), 1.0]), kinds: Box::new([[0; KIND / 4]; 5]), come: Box::new([0.0; 8]) };
            is.make(1.75, 27.0);
            let kind = &mut is.kinds[4];
            (kind[0], kind[COME / 4 + 2]) = (ITS_SNOW.1, 1);
            (kind[COME / 4], kind[COME / 4 + 1]) = (is.come.as_ptr() as u32, (is.come.as_ptr() as u64 >> 32) as u32);
            image.put(KINDS, 26u32);
            image.put(KINDS_ARE, is.kinds.as_ptr() as usize);
            is
        }

        /// Sets the emission rate (thousands of particles per second) and the depth of the volume (m).
        fn make(&mut self, come: f32, deep: f32) {
            (self.come[4], self.kinds[4][DEEP / 4]) = (come, deep.to_bits());
        }
    }

    /// Light snow, heavy snow and a blizzard, in dry weather as in rain, generated nearby only or also at a distance.
    #[test]
    fn snow_is_known_by_the_flakes_that_are_made() {
        let _nobody = crate::snow::tests::nobody();
        let image = Image::new([0.8, 0.4, 1.0]);
        let mut flakes = Flakes::new(&image);
        let each = || says(image.base).unwrap().each().map(|x| (x * 100.0).round() / 100.0);
        // Requested in dry weather, but none is generated yet.
        image.put(ASKED, [-1.0f32, 0.0, 1.0]);
        assert_eq!(each(), [0.0, 0.0]);
        let record = flakes.record.as_ptr() as usize;
        image.put(FLAKES, record);
        for (come, deep, is) in [(1.75, 27.0, 0.5), (0.7, 27.0, 0.2), (3.5, 27.0, 1.0), (8.75, 27.0, 1.0), (1.75 * 2.8 * 0.4, 30.0, 0.2), (1.75 * 2.8, 30.0, 0.5), (1.75 * 5.6, 30.0, 1.0), (7.0, 42.86, 0.5)] {
            flakes.make(come, deep);
            assert_eq!(each(), [0.0, is], "{come} in {deep} m");
        }
        // The number for the rain has no influence. The intensity follows the share of the usual number of particles:
        // lower as the snowfall begins, 0 when it has ended.
        flakes.make(1.75, 27.0);
        image.put(ASKED, [0.8f32, 0.0, 1.0]);
        assert_eq!(each(), [0.0, 0.5]);
        image.put(ASKED, [0.8f32, 0.0, 0.5]);
        assert_eq!(each(), [0.29, 0.5], "sleet: some of it rains");
        for (part, is) in [(0.5, 0.25), (0.0, 0.0), (f32::NAN, 0.29)] {
            flakes.record[1] = part;
            assert_eq!(each()[1], is, "{part}");
        }
        flakes.record[1] = 1.0;
        // The title's own hail, without a request for snow, is felt as the rain that accompanies it.
        image.put(ASKED, [0.8f32, 0.0, -1.0]);
        assert_eq!(each(), [0.76, 0.0]);
        // If the data does not have the expected layout, the share of the rain that falls as snow determines the
        // intensity.
        image.put(ASKED, [0.8f32, 0.0, 1.0]);
        let mut wrong = |change: &mut dyn FnMut(&mut Flakes)| {
            let was = (*flakes.record, *flakes.kinds, *flakes.come);
            change(&mut flakes);
            let is = each();
            (*flakes.record, *flakes.kinds, *flakes.come) = was;
            assert_eq!(is, [0.0, 0.76]);
            assert_eq!(each(), [0.0, 0.5]);
        };
        wrong(&mut |f| f.record[0] = f32::from_bits(9));
        wrong(&mut |f| f.kinds[4][0] = 7);
        wrong(&mut |f| f.kinds[4][COME / 4 + 2] = 2);
        // Both halves of the address: with only the lower one it could be mapped by chance.
        wrong(&mut |f| (f.kinds[4][COME / 4], f.kinds[4][COME / 4 + 1]) = (8, 0));
        wrong(&mut |f| f.make(1.75, 0.0));
        // Neither address can be mapped: the first page, and one that is not canonical.
        for wrong in [8usize, 0x0008_0000_0000_0000] {
            image.put(FLAKES, wrong);
            assert_eq!(each(), [0.0, 0.76]);
        }
        image.put(FLAKES, record);
        image.put(KINDS, 0u32);
        assert_eq!(each(), [0.0, 0.76]);
    }

    /// The weather mod reports the intensity of its snow, and whether the precipitation is sleet or hail.
    #[test]
    fn the_report_of_the_weather_mod_takes_precedence() {
        let image = Image::new([0.8, 0.4, 1.0]);
        let mut flakes = Flakes::new(&image);
        flakes.make(3.5, 27.0);
        image.put(FLAKES, flakes.record.as_ptr() as usize);
        image.put(ASKED, [0.32f32, 0.0, 1.0]);
        let each = || says(image.base).unwrap().each().map(|x| (x * 100.0).round() / 100.0);
        let weather = crate::snow::tests::Mod::found();
        assert_eq!(each(), [0.0, 1.0]);
        weather.tells(6, [0.4f32.to_bits(), 0]);
        for (falls, is) in [(2, [0.0, 0.4]), (3, [0.2, 0.2]), (4, [0.0, 0.0]), (1, [0.0, 1.0]), (0, [0.0, 1.0])] {
            weather.tells(5, [falls, 0.4f32.to_bits()]);
            assert_eq!(each(), is, "{falls}");
        }
        // Hail is felt as rain, which it is for the title.
        weather.tells(5, [4, 0.4f32.to_bits()]);
        image.put(ASKED, [-1.0f32, 0.0, -1.0]);
        image.weather(17, -1, 0.0, NONE);
        assert_eq!(each(), [0.76, 0.0]);
        weather.leaves();
    }

    #[test]
    fn what_is_asked_for_counts_before_the_weather() {
        let image = Image::new([0.8, 0.4, 1.0]);
        image.weather(17, -1, 0.0, NONE);
        for (asked, falls) in [(0.3, 0.3), (0.0, 0.0), (1.3, 1.0), (-1.0, 0.8), (f32::NAN, 0.8)] {
            image.put(ASKED, [asked, 5.0, -1.0]);
            assert_eq!((image.falls(), says(image.base).unwrap().snow), (Some(falls), 0.0), "{asked}");
        }
    }

    /// The complete state, with a simulated game.
    #[test]
    fn rain_is_that_of_the_players_place() {
        static UNDER: AtomicU64 = AtomicU64::new(0);
        static LOADS: AtomicU64 = AtomicU64::new(0);
        let api = crate::vh::fake::game(Box::new(|id, _| match id {
            PLAYER_PED_ID => Some([7, 1]),
            0xAC66_D0CB_3FDB_7965 => Some([UNDER.load(Relaxed), 0]),
            0x6F9A_64F3_8E2B_40A7 => Some([LOADS.load(Relaxed), 0]),
            _ => None,
        }));
        let image = Image::new([0.8, 0.1, 1.0]);
        let now = |sits: bool| look(&api, image.base, sits).1;
        assert_eq!(now(false), Is::Dry);
        image.weather(18, -1, 0.0, NONE);
        assert_eq!(now(false), Is::Wet);
        image.weather(17, -1, 0.0, NONE);
        assert_eq!(now(false), Is::Falls(On::Player));
        // One of the four flags is not sufficient.
        image.put(INSIDE[1], 1u8);
        assert_eq!(now(false), Is::Falls(On::Player));
        image.put(INSIDE[3], 1u8);
        assert_eq!(now(false), Is::Inside);
        INSIDE.iter().for_each(|&at| image.put(at, 0u8));
        UNDER.store(1, Relaxed);
        assert_eq!(now(false), Is::Under);
        assert_eq!(now(true), Is::Falls(On::Roof));
        LOADS.store(1, Relaxed);
        assert_eq!(now(false), Is::Away);
        LOADS.store(0, Relaxed);
        // The weather mod requests snow as rain with a snow share of 1.
        image.put(ASKED, [0.7f32, 0.0, 1.0]);
        assert_eq!(now(true), Is::Falls(On::Roof));
        let each = |falls: f32, snow: f32| Says { falls, asked: true, snow, flakes: None, sleet: false }.each().map(|x| (x * 100.0).round());
        assert_eq!([each(0.59, 1.0), each(0.84, 1.0), each(0.59, 0.0), each(0.1, 1.0), each(1.0, 0.5)], [[0.0, 52.0], [0.0, 81.0], [52.0, 0.0], [0.0, 0.0], [41.0, 41.0]]);
        image.put(COUNT, 0u32);
        image.put(ASKED, [-1.0f32, 0.0, -1.0]);
        assert_eq!(now(false), Is::Unknown);
    }

    #[test]
    fn the_sound_thread_gets_what_was_told() {
        let [rain, snows] = [crate::settings::haptics_rain(), crate::settings::haptics_snow()];
        for on in [On::Player, On::Open, On::Roof, On::Nothing] {
            tell([0.625, 0.25], on, 1.0, 12.5);
            assert_eq!([how(), snow()].map(|h| (h.hard, h.on, h.strength, h.fast)), [(0.625, on, rain, 12.5), (0.25, on, snows, 12.5)]);
        }
        // Half of the sky is covered.
        tell([0.625, 0.25], On::Player, 0.5, 0.0);
        assert_eq!([how().strength, snow().strength], [rain / 2.0, snows / 2.0]);
        // Only one of the two: no light snow during rain, and no drizzle during a snowfall.
        tell([0.625, 0.0], On::Player, 1.0, 0.0);
        assert_eq!([how().on, snow().on], [On::Player, On::Nothing]);
        tell([0.0, 0.25], On::Player, 1.0, 0.0);
        assert_eq!([how().on, snow().on], [On::Nothing, On::Player]);
        tell([0.0; 2], On::Nothing, 1.0, 0.0);
    }

    /// From the open to below a canopy, by car below a bridge, then snow: the values for the audio thread, and the log
    /// lines.
    #[test]
    fn it_ends_under_a_roof_and_comes_back_after_it() {
        use crate::cover::tests::{ROOF, title};
        static ROOMS: AtomicU64 = AtomicU64::new(0);
        let api = crate::vh::fake::game(Box::new(|id, cells| match id {
            PLAYER_PED_ID => Some([7, 1]),
            crate::ride::VEHICLE_USING => Some([9, 1]),
            COORDS => Some([u64::from(0f32.to_bits()), u64::from(5f32.to_bits())]),
            // The title's interior that contains the player, and the room in it.
            0xA89B_909E_4BE8_9767 | 0x14AD_5039_F891_B91F => Some([ROOMS.load(Relaxed), 0]),
            _ => crate::top::tests::title(id, cells).or_else(|| title(id, cells)),
        }));
        // The parachute state set by another test can persist for a moment.
        while crate::chute::now().0 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // The cover above the player is determined only while steps are felt.
        crate::settings::step(crate::settings::HAPTICS, 1);
        let image = Image::new([0.8, 0.1, 1.0]);
        image.weather(17, -1, 0.0, NONE);
        let (mut now, mut told, mut at) = (Now::NEW, Told { last: None, lines: 0 }, 100_000u64);
        let mut plays = |roof: f32, drives: bool, seconds: f32| {
            crate::title::as_if(drives, (0, 0), [None; 2]);
            *ROOF.lock().unwrap() = (-9.0, 9.0, 5.0 + 1.1 + roof, if roof > 0.0 { 1 } else { 0 });
            let mut lines = vec![];
            for _ in 0..(seconds * 30.0) as usize {
                at += 33;
                lines.extend(now.step(&api, image.base, at, &mut told));
            }
            let snows = snow().hard > 0.0;
            (how().strength / crate::settings::haptics_rain(), if snows { snow().on } else { how().on }, snows, lines)
        };
        let (strength, on, snows, lines) = plays(0.0, false, 6.0);
        assert_eq!((strength, on, snows, &lines[0][..]), (1.0, On::Player, false, "haptics: rain 0.80, on the player (by the weather; snow 0.00; inside 0 of 4; over the player 0.0 0.0 0.0 0.0 0.0 m, with leaves 0.0)"));
        let (strength, on, _, lines) = plays(3.0, false, 0.6);
        assert_eq!((strength, on, lines.len()), (0.0, On::Player, 1), "{lines:?}");
        assert!(lines[0].contains("none, under a roof") && lines[0].contains("over the player 3.0 3.0 3.0 3.0 3.0 m"), "{lines:?}");
        assert_eq!(plays(0.0, false, 0.6).0, 1.0);
        // By car: rain on its roof, and none below the bridge. The log line is repeated every 30 s.
        assert!(matches!(plays(0.0, true, 1.0), (1.0, On::Roof | On::Open, ..)));
        assert_eq!(plays(6.0, true, 1.0).0, 0.0);
        assert!((3..=5).contains(&plays(6.0, true, 100.0).3.len()));
        // Snow is reported as such, and also ends under a roof.
        image.put(ASKED, [0.84f32, 0.0, 1.0]);
        assert!(matches!(plays(0.0, false, 2.0), (1.0, On::Player, true, _)) && how().hard == 0.0 && snow().strength == crate::settings::haptics_snow());
        plays(3.0, false, 1.0);
        assert_eq!(snow().strength, 0.0);
        // Snowfall has stopped and the snow lies: present in the open, under a canopy, under a bridge and in a car, but
        // not inside a known building.
        assert_eq!(lies(), 0.0);
        let ground = crate::snow::tests::Laid::new(image.base);
        image.put(ASKED, [0.0f32, 0.0, 0.0]);
        ground.put([2, 0, 7]);
        plays(0.0, false, 1.0);
        assert_eq!(lies(), 0.0, "not all of the ground");
        ground.put([2, 1, 7]);
        let is = plays(0.0, false, 1.0);
        assert_eq!((lies(), is.1, how().hard, snow().hard), (1.0, On::Nothing, 0.0, 0.0));
        assert!(is.3.iter().all(|l| l.contains(", none (")), "{:?}", is.3);
        for (roof, drives, is) in [(3.0, false, 1.0), (12.0, false, 1.0), (1.4, false, 0.0), (3.0, false, 1.0), (0.0, true, 1.0), (1.4, true, 1.0), (0.0, false, 1.0)] {
            plays(roof, drives, 1.0);
            assert_eq!(lies(), is, "{roof} m above the player, drives: {drives}");
        }
        ROOMS.store(0x1234, Relaxed);
        for (roof, drives) in [(0.0, false), (3.0, false), (0.0, true)] {
            plays(roof, drives, 0.3);
            assert_eq!(lies(), 0.0, "in one of the title's rooms");
        }
        ROOMS.store(0, Relaxed);
        plays(0.0, false, 0.3);
        assert_eq!(lies(), 1.0);
        // The weather mod reports the amount of snow, that none is drawn under roofs, and that some is drawn in rooms.
        let weather = crate::snow::tests::Mod::found();
        weather.tells(0, [0.4f32.to_bits(), 0]);
        for (roof, sure, is) in [(0.0, 0, 0.4), (3.0, 0, 0.4), (3.0, 2, 0.0), (0.0, 2, 0.4), (1.4, 2, 0.0), (1.4, 4, 0.4)] {
            weather.tells(10, [1 | 4, sure]);
            plays(roof, false, 1.0);
            assert_eq!(lies(), is, "{roof} m above the player, sure of {sure}");
        }
        weather.leaves();
        plays(0.0, false, 1.0);
        assert_eq!(lies(), 1.0);
        // Steps in snow are off by default, walking is enabled: the snow is still detected, as feet.rs would otherwise play
        // these steps as on hard ground instead of omitting them.
        use crate::settings::{HAPTICS, HAPTICS_CRUNCH, HAPTICS_FOOTSTEPS, haptics_crunch, step, to_default};
        step(HAPTICS_FOOTSTEPS, 20);
        assert_eq!(haptics_crunch(), 0.0);
        plays(0.0, false, 1.0);
        assert_eq!(lies(), 1.0);
        (to_default(HAPTICS), to_default(HAPTICS_CRUNCH), to_default(HAPTICS_FOOTSTEPS));
        INSIDE[..2].iter().for_each(|&at| image.put(at, 1u8));
        plays(0.0, false, 0.5);
        assert_eq!(lies(), 0.0);
        INSIDE.iter().for_each(|&at| image.put(at, 0u8));
        ground.put([0, 1, 7]);
        plays(0.0, false, 0.5);
        assert_eq!(lies(), 0.0, "it has melted");
        tell([0.0; 2], On::Nothing, 1.0, 0.0);
        crate::title::as_if(false, (0, 0), [None; 2]);
    }

    /// Rain and snow in every vehicle the player can sit in: the values that the audio thread receives.
    #[test]
    fn rain_reaches_the_player_only_without_cover() {
        use crate::cover::tests::{ROOF, title};
        use crate::top::tests::{OVER, SAYS, Thing};
        static MODEL: AtomicU64 = AtomicU64::new(0);
        static SAT: AtomicU64 = AtomicU64::new(0);
        static RAYS: AtomicU64 = AtomicU64::new(0);
        let api = crate::vh::fake::game(Box::new(|id, cells| match id {
            PLAYER_PED_ID => Some([7, 1]),
            crate::ride::VEHICLE_USING => Some([SAT.load(Relaxed) * 9, SAT.load(Relaxed)]),
            0x6DEF_2C9A_2589_560C => Some([MODEL.load(Relaxed), 0]),
            COORDS => Some([0, u64::from(5f32.to_bits())]),
            SPEED => Some([u64::from(12f32.to_bits()), 0]),
            0x5CE1_AA79_C886_F927 => {
                RAYS.fetch_add(1, Relaxed);
                title(id, cells)
            }
            _ => crate::top::tests::title(id, cells).or_else(|| title(id, cells)),
        }));
        while crate::chute::now().0 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        crate::title::as_if(false, (0, 0), [None; 2]);
        let image = Image::new([0.8, 0.1, 1.0]);
        let (mut now, mut told, mut at) = (Now::NEW, Told { last: None, lines: 0 }, 100_000u64);
        let last = std::cell::RefCell::new(String::new());
        // Runs rain or snow for `seconds`: returns where it falls, and the share that reaches the player.
        let mut falls = |snow: bool, seconds: f32| {
            image.put(ASKED, [0.9f32, 0.0, if snow { 1.0 } else { 0.0 }]);
            let mut most = 0;
            for _ in 0..(seconds * 30.0) as usize {
                at += 33;
                let rays = RAYS.load(Relaxed);
                match now.step(&api, image.base, at, &mut told) {
                    Some(line) => *last.borrow_mut() = line,
                    None => most = most.max(RAYS.load(Relaxed) - rays),
                }
            }
            assert!(most <= 1, "{most} rays in a frame");
            let (is, lies) = (if snow { super::snow() } else { how() }, now.open);
            assert_eq!(is.hard > 0.0, true);
            (is.on, lies)
        };
        // The title's values (has a roof, roof folds, roof state), the parts of the vehicle above the player, and
        // whether a bridge is above it.
        let car = |says: [u32; 3], over: &[Thing], bridge: bool| {
            SAYS[2..].iter().zip(says).for_each(|(to, is)| to.store(is, Relaxed));
            *OVER.lock().unwrap() = over.to_vec();
            *ROOF.lock().unwrap() = (-9.0, 9.0, 12.0, u32::from(bridge));
        };
        let sits = |id: u64, drives: bool| {
            (SAT.store(1, Relaxed), MODEL.store(id, Relaxed), SAYS[0].store(1, Relaxed));
            SAYS[1].store(drives.into(), Relaxed);
        };
        let other = |list: &[u64]| *list.iter().find(|id| !crate::models::JETSKIS.contains(id)).unwrap();
        let top: Thing = ([-0.8, 0.8], [-1.0, 1.0], 6.0);
        // On foot.
        car([0; 3], &[], false);
        assert_eq!((falls(false, 1.0), falls(true, 1.0)), ((On::Player, 1.0), (On::Player, 1.0)));
        // A closed car: rain on its roof, no snow, not even briefly while the player gets in.
        sits(1, true);
        car([1, 1, 0], &[top], false);
        assert_eq!((falls(true, 0.2), falls(true, 3.0), falls(false, 3.0)), ((On::Roof, 1.0), (On::Roof, 1.0), (On::Roof, 1.0)));
        // The roof is opened while driving.
        car([1, 1, 1], &[], false);
        assert_eq!((falls(false, 3.0).0, falls(true, 0.2).0), (On::Roof, On::Roof));
        car([1, 1, 2], &[], false);
        assert_eq!((falls(false, 0.2), falls(true, 3.0)), ((On::Open, 1.0), (On::Open, 1.0)));
        // Below a bridge with the open roof, and out again.
        car([1, 1, 2], &[], true);
        assert_eq!((falls(false, 2.0), falls(true, 1.0)), ((On::Open, 0.0), (On::Open, 0.0)));
        car([1, 1, 2], &[], false);
        assert_eq!(falls(true, 2.0), (On::Open, 1.0));
        // A buggy with roof bars; a motorcycle; helicopters without and with a cabin; the bed of a pickup.
        car([0; 3], &[([-0.8, 0.8], [0.1, 0.18], 6.0)], false);
        assert_eq!((falls(false, 3.0).0, falls(true, 3.0).0), (On::Open, On::Open));
        sits(crate::models::MOTORCYCLES[0], true);
        car([1, 0, 0], &[], false);
        assert_eq!((falls(false, 0.2).0, falls(true, 0.2).0), (On::Open, On::Open));
        // Speed through the precipitation: known from ride.rs while the player drives, otherwise queried from the
        // title.
        assert_eq!([how().fast, super::snow().fast], [12.0; 2]);
        crate::ride::as_if_at(-31.0);
        falls(true, 0.2);
        assert_eq!(super::snow().fast, 31.0);
        crate::ride::as_if_at(f32::NAN);
        sits(other(&crate::models::HELICOPTERS), true);
        assert_eq!((falls(false, 3.0).0, falls(true, 3.0).0), (On::Open, On::Open));
        car([1, 0, 0], &[top], false);
        assert_eq!((falls(false, 3.0).0, falls(true, 3.0).0), (On::Roof, On::Roof));
        sits(1, false);
        car([1, 0, 0], &[], false);
        assert_eq!((falls(false, 0.2).0, falls(true, 3.0).0), (On::Roof, On::Open));
        sits(1, true);
        assert_eq!(falls(true, 3.0).0, On::Roof, "in a vehicle, and the title has a roof there");
        // The log line contains the result of the rays and the title's value.
        falls(false, 40.0);
        let line = last.borrow().clone();
        assert!(["on the roof", "top: rays open (0 of 5 covered", "by the title a roof, they do not agree"].iter().all(|part| line.contains(part)), "{line}");
        // The player has left the vehicle.
        SAT.store(0, Relaxed);
        SAYS.iter().for_each(|s| s.store(0, Relaxed));
        assert_eq!((falls(false, 1.0), how().fast), ((On::Player, 1.0), 0.0));
        car([0; 3], &[], false);
        tell([0.0; 2], On::Nothing, 1.0, 0.0);
    }

    /// The feel "clear": only while the camera looks up, if so configured; never in a fight; and between the steps as
    /// configured.
    #[test]
    fn rain_is_felt_in_the_selected_situations() {
        use crate::cover::tests::title;
        use crate::settings::{HAPTICS_FEEL, HAPTICS_SKY, HAPTICS_WHILE, read_for_tests, to_default};
        static SAT: AtomicU64 = AtomicU64::new(0);
        static PITCH: AtomicU32 = AtomicU32::new(0);
        static STRIKES: AtomicU64 = AtomicU64::new(0);
        let api = crate::vh::fake::game(Box::new(|id, cells| match id {
            PLAYER_PED_ID => Some([7, 1]),
            crate::ride::VEHICLE_USING => Some([SAT.load(Relaxed) * 9, SAT.load(Relaxed)]),
            0x6DEF_2C9A_2589_560C => Some([crate::models::MOTORCYCLES[0], 0]),
            COORDS => Some([0, u64::from(5f32.to_bits())]),
            crate::camera::TURNED => Some(crate::camera::tests::says([f32::from_bits(PITCH.load(Relaxed)), 90.0])),
            GAME_CAM => Some([1, 0]),
            0xE152_AEA6_B1DF_64D3 => Some([STRIKES.load(Relaxed), 0]),
            _ => crate::top::tests::title(id, cells).or_else(|| title(id, cells)),
        }));
        while crate::chute::now().0 || crate::shot::last_round().is_some_and(|(ago, _)| ago.as_secs() < 4) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        crate::title::as_if(false, (0, 0), [None; 2]);
        *crate::cover::tests::ROOF.lock().unwrap() = (-9.0, 9.0, 12.0, 0);
        let image = Image::new([0.8, 0.1, 1.0]);
        image.weather(17, -1, 0.0, NONE);
        let (mut told, mut at) = (Told { last: None, lines: 0 }, 100_000u64);
        // The gain after each frame for this many seconds.
        let mut goes = |now: &mut Now, seconds: f32| -> Vec<f32> {
            (0..(seconds * 100.0) as usize).map(|_| {
                at += 10;
                now.step(&api, image.base, at, &mut told);
                how().strength / crate::settings::haptics_rain()
            }).collect()
        };
        let looks = |degrees: f32| PITCH.store(degrees.to_bits(), Relaxed);
        let sits = |on: u32| {
            SAT.store(on.into(), Relaxed);
            crate::top::tests::SAYS.iter().zip([on, on, 0, 0, 0]).for_each(|(to, is)| to.store(is, Relaxed));
        };
        sits(0);
        let all = |of: &[f32], is: f32| of.iter().all(|x| *x == is);
        let feel = |name: &str| read_for_tests(&format!("haptics_feel = {name}\r\n"));
        // By default, the camera pitch has no effect.
        feel("clear");
        let mut now = Now::NEW;
        for degrees in [-20.0, 0.0, 60.0, f32::NAN] {
            looks(degrees);
            assert!(all(&goes(&mut now, 0.5), 1.0), "{degrees}");
        }
        // With the option: from this pitch on, and until slightly below it, with a fade in both directions.
        for (name, from) in [("a little up", 3.0), ("high up", 15.0)] {
            read_for_tests(&format!("haptics_feel = clear\r\nhaptics_weather_look = {name}\r\n"));
            now = Now::NEW;
            looks(from - 0.5);
            assert!(all(&goes(&mut now, 1.0), 0.0), "{name}: it begins outside of the condition");
            looks(from + 0.1);
            let comes = goes(&mut now, 0.6);
            assert!(comes[2] < 0.05 && comes[20] < 0.9 && all(&comes[31..], 1.0) && comes.windows(2).all(|w| w[1] >= w[0] && w[1] - w[0] < 0.06), "{comes:?}");
            looks(from - 2.5);
            assert!(all(&goes(&mut now, 0.6), 1.0));
            looks(from - 3.5);
            let ends = goes(&mut now, 0.8);
            assert!(ends[20] > 0.5 && all(&ends[51..], 0.0) && ends.windows(2).all(|w| w[1] <= w[0]), "{ends:?}");
            // On a motorcycle the camera pitch is not considered.
            sits(1);
            goes(&mut now, 0.3);
            assert!(all(&goes(&mut now, 0.5), 1.0) && how().on == On::Open);
            sits(0);
            goes(&mut now, 1.0);
        }
        // In a fight nothing is felt, from the beginning; the effect fades in again some seconds after the end. Rain
        // that begins during a fight is not felt either.
        to_default(HAPTICS_SKY);
        now = Now::NEW;
        assert!(all(&goes(&mut now, 0.5), 1.0));
        STRIKES.store(1, Relaxed);
        let ends = goes(&mut now, 1.0);
        assert!(ends[27..].iter().all(|x| *x == 0.0), "{ends:?}");
        now = Now::NEW;
        assert!(all(&goes(&mut now, 0.5), 0.0));
        STRIKES.store(0, Relaxed);
        let back = goes(&mut now, 6.0);
        assert!(all(&back[..380], 0.0) && all(&back[525..], 1.0) && back.windows(2).all(|w| w[1] - w[0] < 0.02), "{back:?}");
        // Between two steps, depending on the speed. The other feels have none of these conditions.
        let choices = [("standing", [false; 5]), ("slowly walking too", [true, true, false, false, false]), ("walking too", [true, true, true, false, false]), ("jogging too", [true, true, true, true, false])];
        for (name, gaits) in choices {
            read_for_tests(&format!("haptics_feel = clear\r\nhaptics_weather_while = {name}\r\n"));
            for (pace, is) in [0.0, 1.1, 1.6, 3.2, 5.5].into_iter().zip(gaits) {
                crate::steps::as_if_at(pace);
                let felt = goes(&mut now, 1.0);
                assert_eq!(between(), is, "{name} at {pace} m/s");
                // At a higher speed nothing is felt, whether the steps are or not.
                assert!(all(&felt[80..], if is || pace == 0.0 { 1.0 } else { 0.0 }), "{name} at {pace} m/s: {felt:?}");
            }
            crate::steps::as_if_at(0.0);
            goes(&mut now, 1.5);
        }
        // The default: always while standing, and while walking only as long as the camera looks up.
        read_for_tests("haptics_feel = clear\r\nhaptics_weather_while = walking if you look up\r\n");
        for (pace, pitch, is) in [(0.0, -4.0, 1.0), (0.0, 20.0, 1.0), (1.6, 4.0, 0.0), (1.6, 12.0, 1.0), (1.6, 6.0, 1.0), (1.6, 3.0, 0.0), (3.2, 30.0, 0.0), (1.1, -4.0, 0.0), (0.0, -4.0, 1.0)] {
            crate::steps::as_if_at(pace);
            looks(pitch);
            let felt = goes(&mut now, 1.2);
            assert!(all(&felt[90..], is), "{pace} m/s, {pitch} degrees: {:?}", &felt[90..]);
            assert_eq!(between(), is > 0.0, "{pace} m/s, {pitch} degrees");
        }
        looks(0.0);
        // The speed varies within a stride: neither a slow nor a usual walk changes the state with each step.
        read_for_tests("haptics_feel = clear\r\nhaptics_weather_while = slowly walking too\r\n");
        for (pace, is) in [(1.1, 1.0), (1.55, 0.0)] {
            let mut felt = Vec::new();
            for half in 0..20 {
                crate::steps::as_if_at(pace + if half % 2 == 0 { 0.2 } else { -0.2 });
                felt.extend(goes(&mut now, 0.27));
            }
            assert!(all(&felt[100..], is), "{pace} m/s: {felt:?}");
        }
        crate::steps::as_if_at(0.0);
        goes(&mut now, 1.5);
        read_for_tests("haptics_feel = clear\r\nhaptics_weather_while = jogging too\r\n");
        // Hysteresis at the speed limit.
        crate::steps::as_if_at(4.3);
        goes(&mut now, 1.0);
        crate::steps::as_if_at(4.5);
        goes(&mut now, 1.0);
        assert!(between());
        STRIKES.store(1, Relaxed);
        feel("raw");
        crate::steps::as_if_at(1.0);
        assert!(all(&goes(&mut now, 1.0), 1.0) && !between());
        STRIKES.store(0, Relaxed);
        crate::steps::as_if_at(0.0);
        [HAPTICS_FEEL, HAPTICS_SKY, HAPTICS_WHILE].into_iter().for_each(|i| { to_default(i); });
        tell([0.0; 2], On::Nothing, 1.0, 0.0);
    }

    /// Options for a closed and for an open car: off, only while stationary, always. Motorcycles and boats are not
    /// affected.
    #[test]
    fn a_car_has_the_configured_rain() {
        use crate::ride::Kind;
        use crate::settings::{self, HAPTICS_CLOSED, HAPTICS_OPEN};
        let mut now = Now::NEW;
        let seat = |kind| Some(crate::top::Seat { me: [7, 1], vehicle: [9, 1], kind, drives: true });
        let mut at = 10_000;
        // State after driving at `speed` for `ms`.
        let mut goes = |now: &mut Now, kind, on, speed: f32, ms: u64| {
            crate::ride::as_if_at(speed);
            (now.seat, now.is) = (seat(kind), Is::Falls(on));
            (0..=ms / 33).map(|_| { at += 33; now.mutes(at) }).last().unwrap()
        };
        settings::to_default(HAPTICS_CLOSED);
        settings::to_default(HAPTICS_OPEN);
        // Defaults: in a closed car only while stationary, without repeated changes in slow traffic; in an open car
        // always.
        assert_eq!(goes(&mut now, Kind::Other, On::Roof, 0.0, 100), None);
        assert_eq!(goes(&mut now, Kind::Other, On::Roof, 1.0, 100), None);
        assert_eq!(goes(&mut now, Kind::Other, On::Roof, 12.0, 100), Some(Is::Drives));
        assert_eq!(goes(&mut now, Kind::Other, On::Roof, 1.0, 5000), Some(Is::Drives));
        assert_eq!(goes(&mut now, Kind::Other, On::Roof, -0.2, 500), Some(Is::Drives));
        assert_eq!(goes(&mut now, Kind::Other, On::Roof, 0.0, 700), None);
        assert_eq!(goes(&mut now, Kind::Other, On::Open, 30.0, 100), None);
        settings::step(HAPTICS_OPEN, -1);
        assert_eq!(goes(&mut now, Kind::Other, On::Open, 30.0, 100), Some(Is::Drives));
        assert_eq!(goes(&mut now, Kind::Other, On::Open, 0.0, 1500), None);
        settings::step(HAPTICS_OPEN, -1);
        assert_eq!(goes(&mut now, Kind::Other, On::Open, 0.0, 1500), Some(Is::Unwanted));
        settings::step(HAPTICS_CLOSED, 1);
        assert_eq!(goes(&mut now, Kind::Other, On::Roof, 30.0, 100), None);
        // Not affected by the options; an unknown speed counts as 0.
        for kind in [Kind::Motorcycle, Kind::Boat, Kind::Helicopter] {
            assert_eq!(goes(&mut now, kind, On::Open, 30.0, 100), None);
        }
        settings::to_default(HAPTICS_CLOSED);
        settings::to_default(HAPTICS_OPEN);
        assert_eq!(goes(&mut now, Kind::Other, On::Roof, f32::NAN, 1500), None);
        // On foot.
        (now.seat, now.is) = (None, Is::Falls(On::Player));
        assert_eq!(now.mutes(at), None);
    }

    #[test]
    fn the_log_hears_of_it_at_times() {
        let mut told = Told { last: None, lines: 0 };
        let player = Is::Falls(On::Player);
        let steps = [(1000, Is::Dry, 0.0), (2000, player, 0.3), (6000, player, 0.3), (12_000, player, 0.5), (13_000, player, 0.6), (14_000, Is::Inside, 0.6), (17_000, player, 0.6), (18_000, Is::Inside, 0.6)];
        assert_eq!(steps.map(|(at, is, falls)| told.step(at, is, falls)), [true, false, true, false, true, false, false, true]);
        assert!((0..1000).filter(|&i| told.step(30_000 + i * 6000, if i % 2 == 0 { player } else { Is::Dry }, 0.6)).count() < 300);
    }
}
