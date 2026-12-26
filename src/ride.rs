//! What the player rides, by the title's natives: a motorcycle, a bicycle or
//! something else, and whether it rolls forward.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ammo::PLAYER_PED_ID;
use crate::models::{AIRBOATS, BICYCLES, BOATS, DRONES, HEAVY, HELICOPTERS, INFLATABLES, JETSKIS, KAYAKS, MOTORCYCLES, PLANES, SWITCHED, VEHICLES};
use crate::vh::Api;

pub(crate) const VEHICLE_USING: u64 = 0xE5D1_5782_9F6B_52FE;
const ENTITY_MODEL: u64 = 0x6DEF_2C9A_2589_560C;
/// IS_VEHICLE_SIREN_ON (vehicle) -> bool, by its name in ViceHook's and VISE's lists.
const SIREN_ON: u64 = 0x2BD8_340A_7E06_12F6;
/// Read only for the log for now: whether they tell what their names say.
const IN_BURNOUT: u64 = 0x03F9_F3B7_C0AF_D657;
const ON_ALL_WHEELS: u64 = 0xD69A_B11F_F2A2_EE6A;
/// IS_ENTITY_IN_AIR (entity) -> bool: asked of a helicopter only.
const IN_AIR: u64 = 0xB68D_FF49_7791_C813;
const MAX_SPEED: u64 = 0x6EAD_60F4_01AD_0CBB;
const ENGINE_HEALTH: u64 = 0xBC4D_DF7E_6F24_0053;
/// (vehicle as 16 bytes: two cells, &capacity, &level): the litres in its tanks.
/// The layout is VISE's (docs/re-deep/vehicle-physics-controls-1.0.2.1.md).
const PETROL: u64 = 0x9D38_25FF_88C2_ACF0;
/// (entity as two cells): whether it is still there.
const EXISTS: u64 = 0xD1F0_E988_2BD4_2914;
/// How long the car is still watched after the player got out (the refill is on foot).
const CAR_KEPT_MS: u64 = 60_000;
/// () -> the player's last vehicle (entity as two cells).
const LAST_VEHICLE: u64 = 0xF4F4_E615_D069_188D;
const ON_BIKE: u64 = 0x94C7_4948_338D_2A83;
const SPEED: u64 = 0x5ACC_207E_0494_5AEF;
const SPEED_VECTOR: u64 = 0x95BE_623A_0D24_F67E;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    #[default]
    Other,
    Motorcycle,
    Bicycle,
    Boat,
    Plane,
    Helicopter,
}

/// 0: not known; else a [`Kind`] and one.
static KIND: AtomicU8 = AtomicU8::new(0);
static ROLLS: AtomicU8 = AtomicU8::new(0);

/// `None` where the natives do not tell.
pub(crate) fn kind() -> Option<Kind> {
    const KINDS: [Option<Kind>; 8] = [
        None, Some(Kind::Other), Some(Kind::Motorcycle), Some(Kind::Bicycle), Some(Kind::Boat), Some(Kind::Plane), Some(Kind::Helicopter), None,
    ];
    KINDS[usize::from(KIND.load(Relaxed)).min(7)]
}

/// From these speeds on (m/s; 7, 14 and 22 km/h) a bicycle's pedals go lighter, a step each;
/// heavier again a little under them.
const LIGHTER: [f32; 3] = [2.0, 4.0, 6.0];

/// How many of those steps a bicycle has done at `speed`, after `was`.
fn steps(was: u8, speed: f32) -> u8 {
    (0..3u8).filter(|&i| speed >= LIGHTER[usize::from(i)] - if was > i { 0.7 } else { 0.0 }).count() as u8
}

/// How far a bicycle is on its way: 0 it stands or sets off, to 3 it rolls.
pub(crate) fn rolling() -> u8 {
    static STEP: AtomicU8 = AtomicU8::new(0);
    let step = steps(STEP.load(Relaxed), f32::from_bits(SPEED_NOW.load(Relaxed)));
    STEP.store(step, Relaxed);
    step
}

/// Which way it rolls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Rolls {
    #[default]
    Unknown,
    Forward,
    /// Or stands.
    Back,
}

pub(crate) fn rolls() -> Rolls {
    [Rolls::Unknown, Rolls::Forward, Rolls::Back][usize::from(ROLLS.load(Relaxed)).min(2)]
}

/// How fast it goes, as bits (m/s; not a number: not known).
static SPEED_NOW: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());

/// A car pulling away at full gas.
struct Launch {
    hard: bool,
    fast: bool,
}

impl Launch {
    /// Each with a gap, so that it does not flicker: the gas from 80% of the
    /// pull, until about 35 km/h; again once it is under 15.
    /// A plane until it can fly, about 110 km/h.
    /// Returns whether it is slow, and whether it is at full gas too.
    fn step(&mut self, pull: u8, speed: f32, plane: bool) -> (bool, bool) {
        self.hard = pull >= if self.hard { 180 } else { 205 };
        let (again, until) = if plane { (15.0, 30.0) } else { (4.0, 10.0) };
        self.fast = speed > if self.fast { again } else { until };
        let slow = !self.fast && speed.is_finite();
        (slow, slow && self.hard)
    }
}

/// The same with L2, backwards.
pub(crate) fn launch_back(pull: u8) -> (bool, bool) {
    static NOW: Mutex<Launch> = Mutex::new(Launch { hard: false, fast: false });
    NOW.lock().unwrap_or_else(|e| e.into_inner()).step(pull, f32::from_bits(SPEED_NOW.load(Relaxed)), false)
}

/// Whether the vehicle is slow, and pulls away hard with R2 pressed this far.
pub(crate) fn launch(pull: u8) -> (bool, bool) {
    static NOW: Mutex<Launch> = Mutex::new(Launch { hard: false, fast: false });
    NOW.lock().unwrap_or_else(|e| e.into_inner()).step(pull, f32::from_bits(SPEED_NOW.load(Relaxed)), kind() == Some(Kind::Plane))
}

/// A plane or a helicopter just got into: the first pull of R2 starts it. The title tells
/// nothing of that, as it does in a car.
struct AirStart {
    waits: bool,
    /// R2 at its end since (ms).
    pulled: Option<u64>,
}

impl AirStart {
    /// Whether it is still to start, with R2 pressed this far. A lever goes to its end; a
    /// switch is thrown past its click, and the rotor's buzz comes soon after it.
    fn step(&mut self, at: u64, pull: u8, speed: f32, switch: bool) -> bool {
        let (end, held) = if switch { (160, 300) } else { (230, 1500) };
        if self.waits && pull >= end {
            self.pulled.get_or_insert(at);
        }
        // Over with the pull, or held for long; or it moves: it runs already.
        let over = self.pulled.is_some_and(|from| pull < 40 || at.wrapping_sub(from) >= held);
        self.waits &= !over && !(speed > 3.0);
        self.waits
    }
}

/// A switch starts it, and not a lever.
static SWITCH: AtomicBool = AtomicBool::new(false);
/// A heavy vehicle (a truck, a bus...), by its model.
static HEAVY_NOW: AtomicBool = AtomicBool::new(false);
/// The wheels spin while the car is stationary (IS_VEHICLE_IN_BURNOUT; confirmed in game).
static BURNOUT: AtomicBool = AtomicBool::new(false);

pub(crate) fn burnout() -> bool {
    BURNOUT.load(Relaxed)
}

/// When the siren of the vehicle driven by the player was last detected as on (ms; 0: it is off).
static SIREN: AtomicU64 = AtomicU64::new(0);

/// Since when.
static SIREN_FROM: AtomicU64 = AtomicU64::new(0);

/// How long (ms) the siren of the player's own vehicle has been on. Outdated checks are ignored: the
/// script does not run in the pause menu.
pub(crate) fn siren() -> Option<u64> {
    let (at, now) = (SIREN.load(Relaxed), unsafe { GetTickCount64() });
    (at != 0 && now.saturating_sub(at) < 1000).then(|| now.saturating_sub(SIREN_FROM.load(Relaxed)))
}

fn hear(on: bool) {
    static SAID: AtomicU8 = AtomicU8::new(0);
    let now = unsafe { GetTickCount64() };
    if on && SIREN.load(Relaxed) == 0 {
        SIREN_FROM.store(now, Relaxed);
    }
    let was = SIREN.swap(if on { now } else { 0 }, Relaxed) != 0;
    if on != was && SAID.load(Relaxed) < 100 {
        SAID.fetch_add(1, Relaxed);
        tracing::info!("light bar: his siren is {}", if on { "on" } else { "off" });
    }
}

/// How long a landing's jolt lasts, and how long a flight must have been for one.
const LANDING_MS: u64 = 160;
const FLIGHT_MS: u64 = 500;

/// A helicopter: 0 not known (or none), 1 on the ground, 2 in the air.
static HELI: AtomicU8 = AtomicU8::new(0);

/// A helicopter's take-off: R2 pulled on the ground, and until a moment after it has left it.
struct Lift {
    left_at: Option<u64>,
    /// In the air since: for a moment only, it is no flight.
    up_at: Option<u64>,
    pulls: bool,
    /// It has flown: who sets down with R2 pulled, or touches a roof, does not take off. Only
    /// with R2 let go on the ground first.
    flew: bool,
}

/// Duration of that moment (ms): only until it is just off the ground.
const LIFTS: u64 = 200;
/// In the air for this long it has flown.
const FLOWN: u64 = 2500;

impl Lift {
    /// `heli`: as [`HELI`]; R2 pulled a quarter of its way counts, with a gap.
    fn step(&mut self, ms: u64, heli: u8, pull: u8) -> bool {
        self.pulls = pull >= if self.pulls { 40 } else { 64 };
        match heli {
            1 => {
                self.flew &= self.pulls;
                (self.left_at, self.up_at) = ((!self.flew).then_some(ms), None);
                self.pulls && !self.flew
            }
            2 => {
                self.flew |= ms.saturating_sub(*self.up_at.get_or_insert(ms)) >= FLOWN;
                self.pulls && self.left_at.is_some_and(|at| ms.saturating_sub(at) < LIFTS)
            }
            _ => {
                (self.left_at, self.up_at, self.flew) = (None, None, false);
                false
            }
        }
    }
}

/// Whether a helicopter stands on the ground: the title's word (nothing: it does not say), but
/// for what cannot be. In the air to the title, yet still (m/s) and on all its wheels, or
/// skids: it stands. And none does at this speed: a native that fails says no to everything.
fn stands(in_air: Option<bool>, wheels: Option<bool>, speed: f32) -> bool {
    match in_air {
        Some(false) => speed.is_nan() || speed < 8.0,
        _ => wheels == Some(true) && speed < 1.0,
    }
}

/// [`stands`] for the helicopter the player is in. The title reports a newly spawned one as in the air
/// until it has flown (from an in-game log: 0.2 m/s with R2 fully pressed and the rotor still slow,
/// reported as "in the air", so its first take-off had no vibration): it counts as standing for as long
/// as it is motionless.
struct Ground {
    /// Which helicopter it is: one the player returns to is already known.
    which: [u64; 2],
    /// The title's word counts: it said "on the ground" once, or the helicopter has flown.
    told: bool,
}

impl Ground {
    /// `flies`: the player may already be flying it (the mod has just been loaded, by a reload en route).
    fn step(&mut self, which: [u64; 2], flies: bool, in_air: Option<bool>, wheels: Option<bool>, speed: f32) -> bool {
        if which != self.which {
            *self = Ground { which, told: flies };
        }
        self.told |= in_air == Some(false) || speed >= 4.0;
        stands(in_air, wheels, speed) || !self.told && speed < 1.0
    }
}

/// Whether the helicopter takes off now, with R2 pressed this far.
pub(crate) fn lifts(pull: u8) -> bool {
    static NOW: Mutex<Lift> = Mutex::new(Lift { left_at: None, up_at: None, pulls: false, flew: false });
    // SAFETY: only reads the clock.
    NOW.lock().unwrap_or_else(|e| e.into_inner()).step(unsafe { GetTickCount64() }, HELI.load(Relaxed), pull)
}

/// The vehicle off the ground (IS_VEHICLE_ON_ALL_WHEELS false; confirmed in game: 2 s
/// over a ramp), and the time of landing after an actual flight.
#[derive(Default)]
pub(crate) struct Air {
    since: Option<u64>,
    landed: Option<u64>,
}

impl Air {
    /// At `ms`, on the ground or not (`None`: not in a vehicle): (in the air, just landed).
    pub(crate) fn step(&mut self, ground: Option<bool>, ms: u64) -> (bool, bool) {
        match ground {
            None => *self = Air::default(),
            Some(false) => {
                self.since.get_or_insert(ms);
            }
            Some(true) => {
                if let Some(since) = self.since.take() && ms.wrapping_sub(since) >= FLIGHT_MS {
                    self.landed = Some(ms);
                }
            }
        }
        // A wheel off for a moment (a kerb, a bump) is no flight.
        let flies = self.since.is_some_and(|s| ms.wrapping_sub(s) >= FLIGHT_MS);
        (flies, self.landed.is_some_and(|l| ms.wrapping_sub(l) < LANDING_MS))
    }
}

static AIR: Mutex<Air> = Mutex::new(Air { since: None, landed: None });

/// The title's top speed for the vehicle, and its engine's health (0 to 1), as bits.
static TOP: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());
static HEALTH: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());

/// A damaged engine misfires: occasional short dropouts while the gas is applied, more
/// frequent at lower health (below half; 0.25 measured in game after a collision with a bus).
#[derive(Default)]
pub(crate) struct Cough {
    next: Option<u64>,
    until: u64,
}

const COUGH_MS: u64 = 150;

impl Cough {
    /// `rate`: 0 off, 1 rarely, 2 normally, 3 often. Whether it coughs at `ms`.
    pub(crate) fn step(&mut self, health: f32, gas: u8, ms: u64, rate: u8) -> bool {
        if rate == 0 || !(health < 0.5) || gas < 40 {
            self.next = None;
            return ms < self.until;
        }
        // 7 s at half, down to 1.2 s near nothing; a little uneven, as an engine is.
        let h = health.clamp(0.05, 0.5);
        let base = 1200.0 + (h - 0.05) / 0.45 * 5800.0;
        let base = base * [1.0, 1.6, 1.0, 0.6][usize::from(rate.min(3))];
        let uneven = 700 + (ms.wrapping_mul(2_654_435_761) >> 7) % 600;
        let next = *self.next.get_or_insert(ms + (base as u64) * uneven / 1000);
        if ms >= next {
            self.until = ms + COUGH_MS;
            self.next = None;
        }
        ms < self.until
    }
}

/// Tests: as if it went so fast.
#[cfg(test)]
pub(crate) fn as_if_at(speed: f32) {
    SPEED_NOW.store(speed.to_bits(), Relaxed);
}

/// Speed of the player's vehicle (m/s); None: unknown.
pub(crate) fn speed() -> Option<f32> {
    Some(f32::from_bits(SPEED_NOW.load(Relaxed)).abs()).filter(|s| s.is_finite())
}

/// How fast it goes against its top speed (0 to 1), as the title has both.
pub(crate) fn speed_share() -> Option<f32> {
    let [speed, top] = [SPEED_NOW.load(Relaxed), TOP.load(Relaxed)].map(f32::from_bits);
    (speed.is_finite() && top.is_finite() && top > 1.0).then(|| (speed / top).clamp(0.0, 1.0))
}

/// Full gas with the speed no longer rising, near the top speed given by the title: the engine is
/// at its limit. Measured in game on level ground: a car levels off at 91-93% of that top speed.
#[derive(Default)]
pub(crate) struct Limit {
    /// The speed every half second, the last two seconds of it.
    seen: [(u64, f32); 5],
    fired: Option<u64>,
}

const LIMIT_PULSE_MS: u64 = 1500;

impl Limit {
    /// `mode`: 0 off, 1 a short pulse each time, 2 as long as it lasts.
    pub(crate) fn step(&mut self, speed: f32, top: f32, gas: u8, ms: u64, mode: u8) -> bool {
        if ms.wrapping_sub(self.seen[4].0) >= 500 {
            self.seen.rotate_left(1);
            self.seen[4] = (ms, speed);
        }
        let old = self.seen[0];
        let known = old.0 != 0 && ms.wrapping_sub(old.0) <= 2600;
        let rising = speed - old.1 > 0.3;
        let flat = mode > 0 && gas >= 242 && top > 0.0 && speed >= 0.88 * top && known && !rising;
        if gas < 204 {
            self.fired = None;
        }
        match mode {
            2 => flat,
            1 => {
                if flat && self.fired.is_none() {
                    self.fired = Some(ms);
                }
                gas >= 242 && self.fired.is_some_and(|f| ms.wrapping_sub(f) < LIMIT_PULSE_MS)
            }
            _ => false,
        }
    }
}

/// The gear now (-1: not known), and when it last changed and to which side.
static GEAR: AtomicI32 = AtomicI32::new(-1);
/// Its engine: 0 not known, 1 off, 2 running.
static ENGINE_ON: AtomicU8 = AtomicU8::new(0);

/// The gear the title's hook read (-1: none); a change starts the shift's feel.
pub(crate) fn note_gear(gear: i32) {
    let was = GEAR.swap(gear, Relaxed);
    if was >= 0 && gear >= 0 && was != gear {
        let ms = unsafe { GetTickCount64() };
        SHIFT.lock().unwrap_or_else(|e| e.into_inner()).start(ms, gear > was);
    }
}


static SHIFT: Mutex<Shift> = Mutex::new(Shift { at: None, up: true });

/// A gear change, as the triggers feel it: the trigger lets go, snaps back and
/// buzzes, as a shift lever's gate does (mitschud's 70/45/65 ms).
#[derive(Default)]
pub(crate) struct Shift {
    at: Option<u64>,
    up: bool,
}

const SHIFT_RELEASE_MS: u64 = 70;
const SHIFT_SNAP_MS: u64 = 45;
const SHIFT_BUZZ_MS: u64 = 65;

/// Where a shift is: let go, snap or buzz.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Phase {
    Release,
    Snap,
    Buzz,
}

impl Shift {
    /// A change seen at `ms`, up or down.
    pub(crate) fn start(&mut self, ms: u64, up: bool) {
        self.at = Some(ms);
        self.up = up;
    }

    /// The phase at `ms`, and whether the shift went up.
    pub(crate) fn phase(&mut self, ms: u64) -> Option<(Phase, bool)> {
        let t = ms.wrapping_sub(self.at?);
        let phase = if t < SHIFT_RELEASE_MS {
            Phase::Release
        } else if t < SHIFT_RELEASE_MS + SHIFT_SNAP_MS {
            Phase::Snap
        } else if t < SHIFT_RELEASE_MS + SHIFT_SNAP_MS + SHIFT_BUZZ_MS {
            Phase::Buzz
        } else {
            self.at = None;
            return None;
        };
        Some((phase, self.up))
    }
}

/// A gear change in progress, now.
pub(crate) fn shift() -> Option<(Phase, bool)> {
    SHIFT.lock().unwrap_or_else(|e| e.into_inner()).phase(unsafe { GetTickCount64() })
}

static COUGH: Mutex<Cough> = Mutex::new(Cough { next: None, until: 0 });
static LIMIT: Mutex<Limit> = Mutex::new(Limit { seen: [(0, 0.0); 5], fired: None });

/// A fast vehicle, by the top speed the title gives for it: a sports motorcycle, a sports car.
/// The value for a sedan in game is 55.2 m/s; fast vehicles are above it.
pub(crate) fn fast(kind: Kind) -> bool {
    let top = f32::from_bits(TOP.load(Relaxed));
    top >= match kind {
        Kind::Motorcycle => 50.0,
        _ => 60.0,
    }
}

/// (Coughs, at the limit), now, for the gas at `gas`.
pub(crate) fn engine(gas: u8, rate: u8, mode: u8) -> (bool, bool) {
    let ms = unsafe { GetTickCount64() };
    let (health, top, speed) = [HEALTH.load(Relaxed), TOP.load(Relaxed), SPEED_NOW.load(Relaxed)].map(f32::from_bits).into();
    let cough = COUGH.lock().unwrap_or_else(|e| e.into_inner()).step(health, gas, ms, rate);
    let limit = LIMIT.lock().unwrap_or_else(|e| e.into_inner()).step(speed, top, gas, ms, mode);
    (cough, limit)
}
static GROUND: AtomicU8 = AtomicU8::new(0);

/// (In the air, just landed), now.
pub(crate) fn air() -> (bool, bool) {
    let ground = match GROUND.load(Relaxed) { 1 => Some(true), 2 => Some(false), _ => None };
    AIR.lock().unwrap_or_else(|e| e.into_inner()).step(ground, unsafe { GetTickCount64() })
}

/// A jet ski: ridden as a motorcycle, but started with a button.
static JETSKI_NOW: AtomicBool = AtomicBool::new(false);

pub(crate) fn jetski() -> bool {
    JETSKI_NOW.load(Relaxed)
}

/// Which boat it is: 1 the kayak, 2 the airboat, 3 an inflatable, 0 any other.
static HULL: AtomicU8 = AtomicU8::new(0);

/// (The kayak, the airboat, an inflatable).
pub(crate) fn hull() -> (bool, bool, bool) {
    let h = HULL.load(Relaxed);
    (h == 1, h == 2, h == 3)
}

pub(crate) fn heavy() -> bool {
    HEAVY_NOW.load(Relaxed)
}

pub(crate) fn switch() -> bool {
    SWITCH.load(Relaxed)
}

static AIR_START: Mutex<AirStart> = Mutex::new(AirStart { waits: false, pulled: None });

pub(crate) fn air_start(pull: u8) -> bool {
    let at = unsafe { GetTickCount64() };
    AIR_START.lock().unwrap_or_else(|e| e.into_inner()).step(at, pull, f32::from_bits(SPEED_NOW.load(Relaxed)), switch())
}

fn has_start(kind: Option<Kind>, model: u64) -> bool {
    matches!(kind, Some(Kind::Plane | Kind::Helicopter)) && !DRONES.contains(&model)
}

/// By the model's id. An id the list does not have proves nothing.
fn of_model(id: u64) -> Option<Kind> {
    let has = |list: &[u64]| list.binary_search(&id).is_ok();
    if has(&MOTORCYCLES) || has(&JETSKIS) {
        Some(Kind::Motorcycle)
    } else if has(&BICYCLES) {
        Some(Kind::Bicycle)
    } else if has(&BOATS) {
        Some(Kind::Boat)
    } else if has(&PLANES) {
        Some(Kind::Plane)
    } else if has(&HELICOPTERS) {
        Some(Kind::Helicopter)
    } else {
        has(&VEHICLES).then_some(Kind::Other)
    }
}

/// The same for any vehicle: used for one the player is a passenger in, for precipitation on the player.
pub(crate) fn kind_of(api: &Api, [a, b]: [u64; 2]) -> Option<Kind> {
    if api.has(ENTITY_MODEL) { of_model(api.ask(ENTITY_MODEL, &[a, b])[0]) } else { None }
}

/// The speed along the vehicle, as long as it makes sense as that.
#[derive(Clone, Copy)]
struct Along {
    /// It went forward once; it said what cannot be.
    works: bool,
    wrong: bool,
    /// The reading has previously shown a vehicle moving forward: it is treated as correct from then on,
    /// regardless of later values. A spinning car moves backwards fast (from an in-game log: -4.8 at
    /// 8.9 m/s, after which its direction was no longer accepted).
    proven: bool,
}

impl Along {
    /// Another vehicle: its direction is learnt again.
    fn another(self) -> Along {
        Along { works: false, wrong: false, proven: self.proven }
    }

    /// `speed` is how fast it goes, `y` how fast forward (m/s).
    fn step(&mut self, speed: f32, y: f32) -> Rolls {
        if !self.wrong && !self.proven && speed > 8.0 && y.is_finite() && y < -0.5 * speed {
            // Nothing is ridden backwards like that: it is not along the vehicle.
            self.wrong = true;
            tracing::info!("vehicle: its direction cannot be read here");
        }
        self.works |= y > 2.0 && y > 0.7 * speed;
        // Not by chance: along a street, not across it.
        self.proven |= !self.wrong && speed > 8.0 && y > 0.95 * speed;
        match self.works && !self.wrong {
            false => Rolls::Unknown,
            true if y < 0.4 => Rolls::Back,
            true => Rolls::Forward,
        }
    }
}

struct Last {
    vehicle: [u64; 2],
    along: Along,
    rolls: Rolls,
    lines: u32,
}

/// The car the player is in or has just exited, the time of the exit and the time of the
/// last check.
struct Tank {
    car: [u64; 2],
    left_at: Option<u64>,
    /// When the player exited it (0: still in it, or exit not observed).
    out_at: u64,
    read_at: u64,
}

static TANK: Mutex<Tank> = Mutex::new(Tank { car: [0; 2], left_at: None, out_at: 0, read_at: 0 });

/// The refuelling scene takes the player out of the car: it starts as the player exits (at the same
/// moment in every log), never later. The gym machines run the same tasks (163, 164) at their weight
/// prompt, a minute after parking, which triggered the R2 vibration there (observed in game).
const SCENE_STARTS_MS: u64 = 2000;

/// Whether a refuelling scene can start now: the player has just exited the car.
fn just_out(out_at: u64, ms: u64) -> bool {
    out_at != 0 && ms.wrapping_sub(out_at) <= SCENE_STARTS_MS
}

/// Both triggers let go: a menu has the pedals (the petrol station's, in the car or
/// sitting in its scene).
pub(crate) fn held_up() -> bool {
    let at = HELD_UP_AT.load(Relaxed);
    at != 0 && unsafe { GetTickCount64() }.wrapping_sub(at) < 300
}

static HELD_UP_AT: AtomicU64 = AtomicU64::new(0);

/// GET_CONTROL_NORMAL (pad 0, control) -> float; IS_CONTROL_PRESSED (pad 0, control) ->
/// bool (verified in ViceHook's table; reported pressed for L2 while stationary, 0.1.112).
const NORMAL: u64 = 0xACD8_4A9C_13C3_6472;
const PRESSED: u64 = 0x6A8D_A5B5_0C5D_E432;
/// Controls: joaat of the lowercased INPUT_* name, as VODKA has them (INPUT_JUMP is
/// 0xD9D0E1C0 there): INPUT_VEH_ACCELERATE and INPUT_VEH_CAR_ACCELERATE, INPUT_VEH_BRAKE.
const GAS: [u32; 2] = [0x5B9F_D4E2, 0xB9F5_44B0];
const BRAKE: u32 = 0x6E1F_639B;

/// Stationary in a vehicle, ten times a second: whether a menu has taken over the pedals. The petrol
/// station menu (repair or refuel) opens in the car after cross is held at its prompt. Observed in
/// game with 0.1.118: while the menu is open, the title disables the pedal controls (the flags of
/// their frame 0x0a -> 0x08, the enabled bit 0x02 cleared, as DISABLE_CONTROL_ACTION does; their
/// mappings inactive too), in three menus out of three, from opening to closing, and nowhere else;
/// the game ignored R2 there each time. Both triggers are therefore released while the gas is disabled
/// (two checks) in a stationary vehicle, and restored as soon as it is enabled again, without requiring
/// a pull. Where the controls cannot be read (builds other than 1.0.2.1), a pedal ignored by the game
/// is the indicator instead (0.1.117), until it responds.
/// (Previous approaches: 0.1.116 released the triggers while cross was held; 0.1.112 queried natives
/// that never report a disabled control.)
struct Standing {
    read_at: u64,
    /// Looks in a row with the gas disabled; with a pedal pulled and ignored.
    disabled: u8,
    ignored: u8,
    menu: bool,
    lines: u32,
}

static STANDING: Mutex<Standing> = Mutex::new(Standing { read_at: 0, disabled: 0, ignored: 0, menu: false, lines: 0 });

/// The frame's flags of a control: enabled.
const ENABLED: u8 = 0x02;

/// Whether a menu has the pedals now. With the title's controls known (`gas_disabled`),
/// they decide: two looks disabled, standing. Without, from whether it had them: taken by
/// a pedal the game ignores, standing; given back once the game takes a pedal again or
/// the vehicle moves.
fn menu_now(had: bool, stands: bool, gas_disabled: Option<u8>, ignored: bool, answers: bool) -> bool {
    match gas_disabled {
        Some(looks) => stands && looks >= 2,
        None if had => stands && !answers,
        None => ignored,
    }
}

fn standing(api: &Api, fresh: bool, speed: f32, ms: u64) {
    let mut st = STANDING.lock().unwrap_or_else(|e| e.into_inner());
    if fresh {
        (st.disabled, st.ignored, st.menu) = (0, 0, false);
    }
    if ms.wrapping_sub(st.read_at) < 100 {
        return;
    }
    st.read_at = ms;
    let stands = speed.abs() < 1.0;
    // The title's own word: is the gas disabled (both of its controls)?
    let disabled = crate::title::controls(&GAS).and_then(|gas| {
        let known: Vec<u8> = gas.into_iter().flatten().map(|c| c.flags).collect();
        (!known.is_empty()).then(|| known.iter().all(|f| f & ENABLED == 0))
    });
    st.disabled = if disabled == Some(true) && stands { st.disabled.saturating_add(1) } else { 0 };
    // Without it, the pedals: pulled, and the game shows nothing of it.
    let (mut ignored, mut answers, mut said) = (false, false, String::new());
    if disabled.is_none() && api.has(NORMAL) && api.has(PRESSED) {
        let normal = |c: u32| f32::from_bits(api.ask(NORMAL, &[0, u64::from(c)])[0] as u32);
        let pressed = |c: u32| api.ask(PRESSED, &[0, u64::from(c)])[0] & 0xFF != 0;
        let (gas, brake) = (normal(GAS[0]).max(normal(GAS[1])), normal(BRAKE));
        let (gas_on, brake_on) = (gas > 0.1 || GAS.iter().any(|&c| pressed(c)), brake > 0.1 || pressed(BRAKE));
        let [l2, r2] = crate::pad::for_triggers().1;
        let ignoring = (r2 > 60 && gas <= 0.05 && !gas_on) || (l2 > 60 && brake <= 0.05 && !brake_on);
        answers = (r2 > 40 && gas_on) || (l2 > 40 && brake_on);
        st.ignored = if stands && ignoring && !answers { st.ignored.saturating_add(1) } else { 0 };
        ignored = st.ignored >= 2;
        said = format!(" (R2 {r2}, its gas {gas:.2}; L2 {l2}, its brake {brake:.2})");
    }
    let was = st.menu;
    st.menu = menu_now(was, stands, disabled.map(|_| st.disabled), ignored, answers);
    if st.menu {
        HELD_UP_AT.store(ms, Relaxed);
    }
    if st.menu != was && st.lines < 100 {
        st.lines += 1;
        if st.menu {
            let why = if disabled.is_some() { "the game disabled the gas" } else { "the game ignores a pedal" };
            tracing::info!("vehicle: standing, {why}{said}: a menu, both triggers let go");
        } else {
            let why = if !stands { "moving" } else if disabled.is_some() { "the gas is enabled again" } else { "the game takes a pedal again" };
            tracing::info!("vehicle: {why}{said}: the triggers are back");
        }
    }
}

/// Whether the player is at the pump: on foot next to the car just exited, in the title's
/// refuelling scene. The fuel level itself only rises once the scene is over, back in the car.
pub(crate) fn refuelling() -> bool {
    let at = PUMP_AT.load(Relaxed);
    at != 0 && unsafe { GetTickCount64() }.wrapping_sub(at) < PUMP_MS
}

/// When the player was last seen in the refuelling scene.
static PUMP_AT: AtomicU64 = AtomicU64::new(0);
/// When the pump left the player's hand with R2 held: the tank is full.
static SHUT_AT: AtomicU64 = AtomicU64::new(0);
/// How long the nozzle's knock lasts.
const SHUT_MS: u64 = 100;

/// The tank has just filled up: the nozzle shuts off.
pub(crate) fn shut_off() -> bool {
    let at = SHUT_AT.load(Relaxed);
    at != 0 && unsafe { GetTickCount64() }.wrapping_sub(at) < SHUT_MS
}
/// How long a sighting counts (the scene is looked for ten times a second; a script that
/// stalls a moment must not drop the pump).
const PUMP_MS: u64 = 500;

/// The refuelling scene: its start, the time since which the player has been at the pump (its menu,
/// then the pump in hand), whether a choice was pressed (for the log), how long R2 was held, and
/// the time of the last check.
struct Scene {
    since: Option<u64>,
    hand: Option<u64>,
    chosen: bool,
    held: u64,
    at: u64,
    lines: u32,
    /// Consecutive checks without the pump in the player's hand, and without the scene: one is a frame
    /// between cameras, two mark the end.
    misses: u8,
    away: u8,
    /// R2 was pressed when the pump left the player's hand (the first check without it).
    squeezed: bool,
    /// When the scene was last seen.
    seen: u64,
    /// Sitting in the car in the scene: the station's menu.
    seated: bool,
}

static SCENE: Mutex<Scene> = Mutex::new(Scene {
    since: None,
    hand: None,
    chosen: false,
    held: 0,
    at: 0,
    lines: 0,
    misses: 0,
    away: 0,
    squeezed: false,
    seen: 0,
    seated: false,
});

/// "On foot" next to the car (the title's own vehicle code is inactive during the entire scene, so the
/// player counts as on foot from its start), ten times a second: whether the player is in the title's
/// refuelling scene, and at which stage. Tasks 163 and 164 run during the entire scene and were not
/// observed when exiting a car elsewhere (163 with 141 is an exercise in the gym). Sequence observed in
/// game (0.1.113): cross is held at the station's prompt in the car; the station's menu (repair or
/// refuel) opens while the player is still seated in it, and refuel is selected with cross; the player
/// gets out and holds R2 at the pump while the petrol flows; the scene's camera then returns the player
/// to the car. Seated in the car during the scene: the triggers are released (`held_up`). Standing with
/// the normal camera: the pump is in the player's hand.
fn at_the_pump(api: &Api, capacity: f32, litres: f32, fresh: bool, ms: u64) {
    const TASK_ACTIVE: u64 = 0x3855_BEAA_4F89_FCCE;
    const GAME_CAM: u64 = 0xB7CB_1BED_799F_158E;
    /// IS_PED_SITTING_IN_ANY_VEHICLE (ped as two cells) -> bool.
    const SITTING: u64 = 0x1246_0107_7D95_5A79;
    const SCENE_TASK: u64 = 163;
    const PUMP_TASK: u64 = 164;
    const GYM_TASK: u64 = 141;
    if capacity <= 0.0 || !api.has(TASK_ACTIVE) || !api.has(PLAYER_PED_ID) {
        return;
    }
    let [a, b] = api.ask(PLAYER_PED_ID, &[]);
    if [a, b] == [0, 0] {
        return;
    }
    let is = |task: u64| api.ask(TASK_ACTIVE, &[a, b, task])[0] & 0xFF != 0;
    let tasks = is(SCENE_TASK) && is(PUMP_TASK) && !is(GYM_TASK);
    // A scene continues once started; a new one starts only as the player exits the car (`just_out`).
    let open = SCENE.lock().unwrap_or_else(|e| e.into_inner()).since.is_some();
    let in_scene = tasks && (open || fresh);
    if tasks && !in_scene {
        static TOLD: AtomicU32 = AtomicU32::new(0);
        if TOLD.fetch_add(1, Relaxed) < 5 {
            tracing::info!("refuel: the scene's tasks, but not as he got out of the car: not refuelling (a gym machine's prompt runs them too)");
        }
    }
    let seated = in_scene && api.has(SITTING) && api.ask(SITTING, &[a, b])[0] & 0xFF != 0;
    let cam = api.has(GAME_CAM) && api.ask(GAME_CAM, &[])[0] & 0xFF != 0;
    let in_hand = in_scene && !seated && cam;
    if seated {
        HELD_UP_AT.store(ms, Relaxed);
    }
    let r2 = crate::pad::for_triggers().1[1] > 40;
    let mut scene = SCENE.lock().unwrap_or_else(|e| e.into_inner());
    if in_scene && seated != scene.seated && scene.lines < 100 {
        scene.lines += 1;
        let using = api.has(VEHICLE_USING) && api.ask(VEHICLE_USING, &[a, b, 0]) != [0; 2];
        let (shop, modal) = crate::title::shop_menu().map_or((9, 9), |(s, m)| (u8::from(s), u8::from(m)));
        tracing::info!(
            "refuel: {} (using a vehicle {using}, game cam {cam}, shop menu {shop}, modal {modal})",
            if seated { "sitting in the car in the scene: both triggers let go" } else { "out of the car in the scene" }
        );
    }
    scene.seated = seated;
    scene.misses = if in_hand { 0 } else { scene.misses.saturating_add(1) };
    scene.away = if in_scene { 0 } else { scene.away.saturating_add(1) };
    if scene.hand.is_some() && scene.misses == 1 {
        scene.squeezed = r2;
    }
    if !in_scene {
        if scene.away >= 2 {
            scene_over(&mut scene, ms);
        } else if scene.misses >= 2 {
            hand_empty(&mut scene, ms);
        }
        return;
    }
    scene.seen = ms;
    if scene.since.is_none() {
        (scene.since, scene.chosen) = (Some(ms), false);
        if scene.lines < 100 {
            scene.lines += 1;
            tracing::info!("refuel: the scene starts, petrol {litres:.2} of {capacity:.1} litres");
        }
    }
    // The menu selection (cross), for the log: pressed after the scene started
    // (cross at the prompt is held before it).
    let (pressed_at, which) = crate::pad::face_pressed();
    if !scene.chosen && pressed_at > scene.since.unwrap_or(ms) {
        scene.chosen = true;
        if scene.lines < 100 {
            scene.lines += 1;
            let name = match which {
                w if w & crate::pad::A != 0 => "cross",
                w if w & crate::pad::X != 0 => "square",
                _ => "triangle",
            };
            tracing::info!("refuel: {name} pressed {}", if seated { "in the car's menu" } else { "out of the car" });
        }
    }
    if in_hand {
        if scene.hand.is_none() {
            (scene.hand, scene.held, scene.at) = (Some(ms), 0, ms);
            if scene.lines < 100 {
                scene.lines += 1;
                tracing::info!("refuel: at the pump");
            }
        }
        // The pump responds to R2 as soon as the player stands at it: waiting for the menu selection delayed
        // the response (observed in 0.1.105-0.1.109). The menu appears in the car and is handled above.
        PUMP_AT.store(ms, Relaxed);
        if r2 {
            scene.held += ms.wrapping_sub(scene.at).min(500);
        }
        scene.at = ms;
    } else if scene.misses >= 2 {
        hand_empty(&mut scene, ms);
    }
}

/// The pump is put back, if it was in the player's hand: the scene's camera is back when the tank is
/// full. If R2 is still pressed after pumping, the nozzle shuts off with a knock.
fn hand_empty(scene: &mut Scene, ms: u64) {
    let Some(since) = scene.hand.take() else { return };
    PUMP_AT.store(0, Relaxed);
    let squeezed = std::mem::take(&mut scene.squeezed) || crate::pad::for_triggers().1[1] > 40;
    if scene.held >= 300 && squeezed {
        SHUT_AT.store(ms, Relaxed);
    }
    if scene.lines < 100 && ms.wrapping_sub(since) > 300 {
        scene.lines += 1;
        let (lasted, held) = (ms.wrapping_sub(since) as f32 / 1000.0, scene.held as f32 / 1000.0);
        tracing::info!("refuel: away from the pump after {lasted:.1} s, R2 held {held:.1} s");
    }
}

/// The scene is over, if there was one.
fn scene_over(scene: &mut Scene, ms: u64) {
    hand_empty(scene, ms);
    if let Some(since) = scene.since.take()
        && scene.lines < 100
    {
        scene.lines += 1;
        tracing::info!("refuel: the scene is over after {:.1} s", ms.wrapping_sub(since) as f32 / 1000.0);
    }
}

/// The car the player is in or has just exited: ten times a second while the player is on foot next to
/// it, checks whether it is being refuelled (a car with a tank, still present).
fn by_the_car(api: &Api, vehicle: [u64; 2]) {
    let ms = unsafe { GetTickCount64() };
    let mut tank = TANK.lock().unwrap_or_else(|e| e.into_inner());
    // A copy loaded while the player is on foot (a hot reload at the pump) has not observed the exit: the
    // title's last vehicle is used instead, once. A copy that observed the player in the car skips this.
    static LOOKED_BACK: AtomicBool = AtomicBool::new(false);
    if vehicle != [0; 2] {
        LOOKED_BACK.store(true, Relaxed);
        (tank.car, tank.left_at, tank.out_at) = (vehicle, None, 0);
        scene_over(&mut SCENE.lock().unwrap_or_else(|e| e.into_inner()), ms);
        return;
    }
    if tank.car == [0; 2] {
        if LOOKED_BACK.swap(true, Relaxed) || !api.has(LAST_VEHICLE) {
            return;
        }
        let car = api.ask(LAST_VEHICLE, &[]);
        if car == [0; 2] {
            return;
        }
        (tank.car, tank.left_at, tank.out_at) = (car, Some(ms), ms);
        tracing::info!("refuel: loaded on foot: the last vehicle is watched for a minute");
    }
    if tank.out_at == 0 {
        tank.out_at = ms;
    }
    if ms.wrapping_sub(tank.read_at) < 100 {
        return;
    }
    tank.read_at = ms;
    let car = tank.car;
    // The scene can take a long time (its menu waits for input): the car is kept while it lasts,
    // as long as it is still detected.
    if let Ok(s) = SCENE.lock()
        && s.since.is_some()
        && ms.wrapping_sub(s.seen) < 1000
    {
        tank.left_at = Some(ms);
    }
    // Long gone, or gone: towed, blown up, cleared away.
    let left = ms.wrapping_sub(*tank.left_at.get_or_insert(ms)) > CAR_KEPT_MS;
    if left || !api.has(PETROL) || !(api.has(EXISTS) && api.ask(EXISTS, &[car[0], car[1]])[0] & 0xFF != 0) {
        tank.car = [0; 2];
        scene_over(&mut SCENE.lock().unwrap_or_else(|e| e.into_inner()), ms);
        return;
    }
    let (mut capacity, mut level) = (0f32, 0f32);
    api.ask(PETROL, &[car[0], car[1], &raw mut capacity as u64, &raw mut level as u64]);
    let fresh = just_out(tank.out_at, ms);
    at_the_pump(api, capacity, level, fresh, ms);
}

/// Whether this copy of the mod performs its first check, or did so within the last second: the player
/// may be anywhere at that point, as the mod was reloaded en route. Called each frame, from the first one on.
fn came_in() -> bool {
    static FIRST: AtomicU64 = AtomicU64::new(0);
    // SAFETY: only reads the clock.
    let ms = unsafe { GetTickCount64() };
    let first = FIRST.compare_exchange(0, ms, Relaxed, Relaxed).map_or_else(|first| first, |_| ms);
    ms.saturating_sub(first) < 1000
}

/// From the script, each frame.
pub(crate) fn poll(api: &Api, driving: bool) {
    let came_in = came_in();
    static LAST: Mutex<Last> =
        Mutex::new(Last { vehicle: [0; 2], along: Along { works: false, wrong: false, proven: false }, rolls: Rolls::Unknown, lines: 0 });
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let there = || [PLAYER_PED_ID, VEHICLE_USING, ENTITY_MODEL, ON_BIKE, SPEED, SPEED_VECTOR].iter().all(|&id| api.has(id));
    let vehicle = if driving && there() {
        match api.ask(PLAYER_PED_ID, &[]) {
            [0, 0] => [0; 2],
            [a, b] => api.ask(VEHICLE_USING, &[a, b, 0]),
        }
    } else {
        [0; 2]
    };
    by_the_car(api, vehicle);
    if vehicle == [0; 2] {
        last.vehicle = vehicle;
        KIND.store(0, Relaxed);
        JETSKI_NOW.store(false, Relaxed);
        HELI.store(0, Relaxed);
        HULL.store(0, Relaxed);
        ROLLS.store(0, Relaxed);
        BURNOUT.store(false, Relaxed);
        hear(false);
        GROUND.store(0, Relaxed);
        HEALTH.store(f32::NAN.to_bits(), Relaxed);
        TOP.store(f32::NAN.to_bits(), Relaxed);
        SPEED_NOW.store(f32::NAN.to_bits(), Relaxed);
        ENGINE_ON.store(0, Relaxed);
        return;
    }
    let [a, b] = vehicle;
    let fresh = vehicle != last.vehicle;
    if fresh {
        last.vehicle = vehicle;
        // Each vehicle's direction is learnt again: one driven backwards fast is no
        // reason to doubt the next.
        last.along = last.along.another();
        let model = api.ask(ENTITY_MODEL, &[a, b])[0];
        let [p, q] = api.ask(PLAYER_PED_ID, &[]);
        let on_bike = api.ask(ON_BIKE, &[p, q])[0] & 0xFF != 0;
        // The list's groups are not all of one kind: the title's class knows what flies.
        let kind = match (of_model(model), crate::title::class()) {
            (None | Some(Kind::Other), 1) => Some(Kind::Plane),
            (None | Some(Kind::Other), 5) => Some(Kind::Helicopter),
            (kind, _) => kind,
        };
        // "On a bike" may take bicycles too: only where the model is not known.
        let kind = kind.or(on_bike.then_some(Kind::Motorcycle));
        KIND.store(kind.map_or(0, |k| k as u8 + 1), Relaxed);
        SWITCH.store(kind == Some(Kind::Helicopter) || SWITCHED.contains(&model), Relaxed);
        JETSKI_NOW.store(JETSKIS.binary_search(&model).is_ok(), Relaxed);
        HULL.store(if KAYAKS.contains(&model) { 1 } else if AIRBOATS.contains(&model) { 2 } else if INFLATABLES.contains(&model) { 3 } else { 0 }, Relaxed);
        let heavy = HEAVY.binary_search(&model).is_ok();
        HEAVY_NOW.store(heavy, Relaxed);
        // Not the last one's speed.
        SPEED_NOW.store(f32::NAN.to_bits(), Relaxed);
        *AIR_START.lock().unwrap_or_else(|e| e.into_inner()) =
            AirStart { waits: has_start(kind, model), pulled: None };
        let top = if api.has(MAX_SPEED) { f32::from_bits(api.ask(MAX_SPEED, &[a, b])[0] as u32) } else { f32::NAN };
        TOP.store(top.to_bits(), Relaxed);
        tracing::info!(
            "vehicle: model {model:#018x} is {kind:?}{}; on a bike by the game: {on_bike}; top speed {top:.1}",
            if heavy { ", heavy" } else { "" }
        );
    }
    let natives = crate::cost::Timed::start(crate::cost::Site::Natives);
    let speed = f32::from_bits(api.ask(SPEED, &[a, b])[0] as u32);
    drop(natives);
    SPEED_NOW.store(speed.to_bits(), Relaxed);
    standing(api, fresh, speed, unsafe { GetTickCount64() });
    let natives = crate::cost::Timed::start(crate::cost::Site::Natives);
    // x and y share the first cell.
    let y = f32::from_bits((api.ask(SPEED_VECTOR, &[a, b, 1])[0] >> 32) as u32);
    drop(natives);
    let rolls = last.along.step(speed, y);
    if crate::abs::asked() {
        crate::abs::step(api, vehicle, if last.along.wrong { speed } else { y }, fresh);
    }
    ROLLS.store(rolls as u8, Relaxed);
    if rolls != last.rolls {
        last.rolls = rolls;
        last.lines += 1;
        if last.lines < 200 {
            tracing::info!("vehicle: {rolls:?} (speed {speed:.1}, forward {y:.1})");
        }
    }
    let _natives = crate::cost::Timed::start(crate::cost::Site::Natives);
    let ask = |id: u64| api.has(id).then(|| api.ask(id, &[a, b])[0]);
    hear(crate::settings::siren_light() != 0 && ask(SIREN_ON).is_some_and(|v| v & 0xFF != 0));
    BURNOUT.store(ask(IN_BURNOUT).is_some_and(|v| v & 0xFF != 0), Relaxed);
    let says = |id: u64| ask(id).map(|v| v & 0xFF != 0);
    let wheels = says(ON_ALL_WHEELS);
    GROUND.store(if wheels != Some(false) { 1 } else { 2 }, Relaxed);
    HEALTH.store(ask(ENGINE_HEALTH).map_or(f32::NAN, |v| f32::from_bits(v as u32)).to_bits(), Relaxed);
    if kind() != Some(Kind::Helicopter) {
        HELI.store(0, Relaxed);
        return;
    }
    static ON_GROUND: Mutex<Ground> = Mutex::new(Ground { which: [0; 2], told: false });
    let in_air = says(IN_AIR);
    let stands = ON_GROUND.lock().unwrap_or_else(|e| e.into_inner()).step(vehicle, came_in, in_air, wheels, speed);
    // Off: followed all the same, for when it is turned on in the seat.
    if crate::settings::options().plane_engine == 0 {
        HELI.store(0, Relaxed);
        return;
    }
    let heli = if stands { 1 } else { 2 };
    if heli != HELI.swap(heli, Relaxed) {
        // One a second at most: what flickers tells nothing new.
        static LINES: Mutex<(u8, u64)> = Mutex::new((0, 0));
        let mut lines = LINES.lock().unwrap_or_else(|e| e.into_inner());
        let ms = unsafe { GetTickCount64() };
        if lines.0 < 60 && ms.saturating_sub(lines.1) >= 1000 {
            *lines = (lines.0 + 1, ms);
            let (at, r2) = (["", "on the ground", "in the air"][heli as usize], crate::pad::for_triggers().1[1]);
            tracing::info!("helicopter: {at} (the game: in the air {in_air:?}, on all wheels {wheels:?}), {speed:.1} m/s, R2 {r2}");
        }
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    /// A helicopter: R2 on the ground, off it, higher, and down again.
    #[test]
    fn a_helicopter_takes_off_from_the_ground_only() {
        let mut lift = Lift { left_at: None, up_at: None, pulls: false, flew: false };
        let mut run = |steps: &[(u64, u8, u8)]| steps.iter().map(|&(ms, heli, pull)| lift.step(ms, heli, pull)).collect::<Vec<_>>();
        assert_eq!(run(&[(0, 1, 0), (100, 1, 50), (200, 1, 70), (300, 1, 45), (400, 1, 30)]), [false, false, true, true, false], "R2 from a quarter on");
        assert_eq!(run(&[(500, 1, 255), (600, 2, 255), (690, 2, 255), (710, 2, 255), (9000, 2, 255)]), [true, true, true, false, false], "over as it is off the ground");
        assert_eq!(run(&[(20_000, 2, 200), (30_000, 1, 0), (31_000, 1, 200)]), [false, false, true], "again after a landing");
        assert_eq!(run(&[(40_000, 0, 255), (41_000, 2, 255)]), [false, false], "got into in the air, or not known");
        assert_eq!(run(&[(44_000, 2, 200), (45_000, 1, 200), (46_000, 1, 100), (47_000, 1, 0), (48_000, 1, 200)]), [false, false, false, false, true], "set down with R2 pulled");
        assert_eq!(run(&[(49_000, 2, 200), (52_000, 2, 200), (53_000, 1, 200), (53_100, 2, 200)]), [false; 4], "a roof touched");
        assert_eq!(run(&[(60_000, 1, 0), (61_000, 1, 200), (61_500, 2, 200), (62_000, 1, 200), (62_500, 2, 200)]), [false, true, false, true, false], "a hop");
        assert_eq!(run(&[(70_000, 0, 200), (71_000, 2, 200), (71_200, 1, 200), (71_300, 2, 200)]), [false, false, true, true], "just got into, R2 held, and it settles");
        assert_eq!(run(&[(80_000, 0, 200), (81_000, 2, 200), (84_000, 2, 200), (85_000, 1, 200)]), [false; 4], "got into in the air, set down with R2 pulled");
    }

    #[test]
    fn a_helicopter_on_the_ground() {
        let yes = Some(true);
        for (in_air, wheels, speed) in [(Some(false), None, 0.0), (Some(false), Some(false), 3.0), (Some(false), yes, f32::NAN), (yes, yes, 0.2), (None, yes, 0.2)] {
            assert!(stands(in_air, wheels, speed), "{in_air:?} {wheels:?} {speed}");
        }
        for (in_air, wheels, speed) in [(yes, Some(false), 0.0), (yes, None, 0.0), (yes, yes, 3.0), (yes, yes, f32::NAN), (None, None, 0.0), (Some(false), yes, 20.0)] {
            assert!(!stands(in_air, wheels, speed), "{in_air:?} {wheels:?} {speed}");
        }
    }

    /// From an in-game log: a newly spawned helicopter, reported as in the air by the title.
    #[test]
    fn a_helicopter_not_flown_yet_stands_while_it_is_still() {
        let mut g = Ground { which: [0; 2], told: false };
        let (air, down) = (Some(true), Some(false));
        let mut run = |which: u64, steps: &[(Option<bool>, f32)]| steps.iter().map(|&(in_air, speed)| g.step([which, 1], false, in_air, Some(false), speed)).collect::<Vec<_>>();
        assert_eq!(run(1, &[(air, 0.9), (air, 0.2), (air, 0.9), (air, 1.4), (air, 3.5)]), [true, true, true, false, false], "its first take-off");
        assert_eq!(run(1, &[(air, 0.3), (air, 5.0), (air, 0.3)]), [true, false, false], "flown: a hover is one");
        assert_eq!(run(1, &[(down, 2.7), (down, 0.0), (air, 0.3)]), [true, true, false], "landed, and off again: the title's word");
        assert_eq!(run(2, &[(down, 0.0), (air, 0.3)]), [true, false], "one that is told at once");
        assert_eq!(run(3, &[(air, 2.1), (air, 6.0), (air, 0.5)]), [false; 3], "got into in the air");
        assert_eq!(run(4, &[(None, 0.0), (None, 9.0), (None, 0.0)]), [true, false, false], "the native is not there");
        assert_eq!(run(5, &[(air, f32::NAN)]), [false]);
        // The mod reloaded on the way: in a hover it is no start.
        assert!(!g.step([6, 1], true, air, Some(false), 0.3) && !g.step([6, 1], false, air, Some(false), 0.3));
        assert!(g.step([7, 1], false, air, Some(false), 0.3), "the next one");
    }

    /// A bicycle: from the first push to 30 km/h, up a hill, and to a stop.
    #[test]
    fn the_pedals_go_lighter_as_it_rolls() {
        let mut was = 0;
        let mut run = |speeds: &[f32]| speeds.iter().map(|&v| { was = steps(was, v); was }).collect::<Vec<_>>();
        assert_eq!(run(&[0.0, 1.9, 2.0, 1.5, 3.9, 4.1, 5.9, 6.0, 8.5]), [0, 0, 1, 1, 1, 2, 2, 3, 3]);
        assert_eq!(run(&[5.4, 5.2, 3.4, 3.2, 1.4, 1.2, 0.0]), [3, 2, 2, 1, 1, 0, 0]);
        assert_eq!(run(&[9.0, f32::NAN]), [3, 0], "not known: as it sets off");
    }

    #[test]
    fn a_refuel_scene_starts_only_as_he_gets_out() {
        assert!(just_out(1000, 1000) && just_out(1000, 3000), "at once, and up to two seconds after");
        assert!(!just_out(1000, 3001), "later: the gym's machines");
        assert!(!just_out(0, 500), "in the car, or never seen getting out");
    }

    #[test]
    fn the_stations_menu_has_the_pedals_until_the_game_takes_them_again() {
        // The title's controls known: they decide. (had, stands, looks disabled, ignored, answers)
        assert!(!menu_now(false, true, Some(1), false, false), "one look: not yet");
        assert!(menu_now(false, true, Some(2), false, false), "two looks disabled: the menu, no pull needed");
        assert!(!menu_now(true, true, Some(0), true, false), "enabled again: back, whatever a pedal says");
        assert!(!menu_now(true, false, Some(5), false, false), "moving");
        // Unknown (not build 1.0.2.1): the pedals tell.
        assert!(menu_now(false, true, None, true, false), "a pedal pulled, the game ignoring it");
        assert!(!menu_now(false, true, None, false, false), "just standing");
        assert!(menu_now(true, true, None, false, false), "nothing pulled: still the menu");
        assert!(!menu_now(true, true, None, false, true), "the game takes a pedal again");
        assert!(!menu_now(true, false, None, false, false), "moving");
    }

    #[test]
    fn a_gear_change_only_between_two_known_gears() {
        note_gear(-1);
        note_gear(2);
        assert_eq!(shift(), None, "the first gear seen");
        note_gear(3);
        assert!(matches!(shift(), Some((Phase::Release, true))));
        note_gear(-1);
        note_gear(1);
        note_gear(-1);
    }

    #[test]
    fn a_shift_lets_go_snaps_and_buzzes_then_ends() {
        let mut s = Shift::default();
        assert_eq!(s.phase(0), None);
        s.start(1000, true);
        assert_eq!(s.phase(1000), Some((Phase::Release, true)));
        assert_eq!(s.phase(1069), Some((Phase::Release, true)));
        assert_eq!(s.phase(1070), Some((Phase::Snap, true)));
        assert_eq!(s.phase(1115), Some((Phase::Buzz, true)));
        assert_eq!(s.phase(1180), None);
        assert_eq!(s.phase(1100), None, "over until the next change");
        s.start(2000, false);
        assert_eq!(s.phase(2050), Some((Phase::Release, false)));
    }

    #[test]
    fn a_damaged_engine_coughs_the_more_often_the_worse_it_is() {
        let count = |health: f32, rate: u8| {
            let mut c = Cough::default();
            let mut n = 0;
            let mut was = false;
            for ms in (1000..61_000).step_by(20) {
                let now = c.step(health, 200, ms, rate);
                n += u32::from(now && !was);
                was = now;
            }
            n
        };
        assert_eq!(count(1.0, 2), 0, "whole");
        assert_eq!(count(0.6, 2), 0, "above half");
        assert_eq!(count(0.25, 0), 0, "off");
        let (half, quarter, tenth) = (count(0.49, 2), count(0.25, 2), count(0.1, 2));
        assert!((6..=13).contains(&half) && half < quarter && quarter < tenth, "{half} {quarter} {tenth}");
        assert!(count(0.25, 1) < quarter && quarter < count(0.25, 3));
        // Not without gas, and each cough is short.
        let mut c = Cough::default();
        assert!((1000..61_000).step_by(20).all(|ms| !c.step(0.1, 10, ms, 3)));
        let mut c = Cough::default();
        let on: Vec<u64> = (1000..61_000).step_by(10).filter(|&ms| c.step(0.1, 200, ms, 2)).collect();
        assert!(on.windows(2).filter(|w| w[1] - w[0] > 10).count() > 10 && on.len() < 61 * 100 / 3);
    }

    #[test]
    fn the_limit_buzzes_once_where_the_speed_levels_off() {
        let top = 55.2;
        // Rising at full gas: nothing, then level at 92%: a pulse, then quiet.
        let mut l = Limit::default();
        let mut speed = 40.0;
        let mut on = vec![];
        for ms in (1000..20_000).step_by(50) {
            speed = (speed + 0.05f32).min(50.8);
            on.push((ms, l.step(speed, top, 255, ms, 1)));
        }
        let first = on.iter().find(|(_, b)| *b).map(|(ms, _)| *ms).unwrap();
        assert!(first > 6000, "not while it still gains: {first}");
        let last = on.iter().rev().find(|(_, b)| *b).map(|(ms, _)| *ms).unwrap();
        assert!(last - first < LIMIT_PULSE_MS, "one pulse");
        // Off the gas and back: another; constant: all along.
        assert!((20_000..21_000).step_by(50).all(|ms| !l.step(50.8, top, 100, ms, 1)), "off the gas");
        assert!((21_000..22_000).step_by(50).any(|ms| l.step(50.8, top, 255, ms, 1)), "back on: again");
        let constant: Vec<bool> = (22_000..30_000).step_by(50).map(|ms| l.step(50.8, top, 255, ms, 2)).collect();
        assert!(constant[100..].iter().all(|&b| b), "constant: all along");
        assert!(!l.step(50.8, top, 255, 30_000, 0));
        // Far from the top: never.
        let mut l = Limit::default();
        assert!((1000..20_000).step_by(50).all(|ms| !l.step(30.0, top, 255, ms, 2)));
    }

    #[test]
    fn a_flight_ends_in_one_landing() {
        let mut a = Air::default();
        assert_eq!(a.step(Some(true), 0), (false, false));
        assert_eq!(a.step(Some(false), 100), (false, false), "a moment off: not yet flying");
        assert_eq!(a.step(Some(false), 650), (true, false));
        assert_eq!(a.step(Some(true), 2100), (false, true), "down after 2 s: a landing");
        assert_eq!(a.step(Some(true), 2200), (false, true));
        assert_eq!(a.step(Some(true), 2300), (false, false), "only a moment");
        // A bump: off for 100 ms, no landing.
        assert_eq!(a.step(Some(false), 3000), (false, false));
        assert_eq!(a.step(Some(true), 3100), (false, false));
        // Out of the vehicle in the air: nothing carries over.
        a.step(Some(false), 4000);
        assert_eq!(a.step(None, 5000), (false, false));
        assert_eq!(a.step(Some(true), 5100), (false, false));
    }

    #[test]
    fn heavy_ones_are_known_and_sorted() {
        assert!(HEAVY.is_sorted());
        // The hauler (Trucks) and the coach (Bus) are; an ordinary car is not.
        assert!(HEAVY.binary_search(&0xA2D9_8D0B_FF75_BABB).is_ok() && HEAVY.binary_search(&0x49BC_B0CD_2D5C_EE43).is_ok());
        assert!(HEAVY.binary_search(&0x3B06_70BE_A710_2573).is_err());
        assert_eq!(HEAVY.len(), 27);
    }

    #[test]
    fn models_are_known_by_their_id() {
        for list in [&MOTORCYCLES[..], &BICYCLES[..], &BOATS[..], &PLANES[..], &HELICOPTERS[..], &VEHICLES[..]] {
            assert!(list.is_sorted());
        }
        assert!(MOTORCYCLES.iter().chain(&BICYCLES).chain(&BOATS).chain(&PLANES).chain(&HELICOPTERS).all(|id| VEHICLES.contains(id)));
        // bmx, ambulance, and no vehicle.
        assert_eq!([0x70D5_4E4D_4361_6BCB, 0x3B06_70BE_A710_2573, 1].map(of_model), [Some(Kind::Bicycle), Some(Kind::Other), None]);
        assert_eq!(of_model(MOTORCYCLES[0]), Some(Kind::Motorcycle));
        assert_eq!(of_model(BOATS[0]), Some(Kind::Boat));
        assert!(KAYAKS.iter().chain(&AIRBOATS).chain(&INFLATABLES).all(|id| BOATS.contains(id)));
        assert!(JETSKIS.is_sorted() && JETSKIS.iter().all(|&id| BOATS.contains(&id) && of_model(id) == Some(Kind::Motorcycle)), "jet skis ride as motorcycles");
        // The Dodo (from an in-game log) and a Maverick.
        assert_eq!([0xAFBE_2516_20DA_F34D, 0x7261_F9EA_A39B_720E].map(of_model), [Some(Kind::Plane), Some(Kind::Helicopter)]);
        // The Lazer and the Cargobob are with the tanks.
        assert_eq!([0x6C00_88BE_0B14_40A1, 0x2716_9B29_EB40_B641].map(of_model), [Some(Kind::Plane), Some(Kind::Helicopter)]);
        assert!(DRONES.iter().all(|id| PLANES.contains(id) && !has_start(of_model(*id), *id)));
        assert!([SWITCHED[0], HELICOPTERS[0], 0xAFBE_2516_20DA_F34D].iter().all(|&id| has_start(of_model(id), id)) && !has_start(of_model(BOATS[0]), BOATS[0]));
        for kind in [Kind::Other, Kind::Boat, Kind::Plane, Kind::Helicopter] {
            KIND.store(kind as u8 + 1, Relaxed);
            assert_eq!(super::kind(), Some(kind));
        }
        KIND.store(0, Relaxed);
        assert_eq!(super::kind(), None);
    }

    #[test]
    fn the_first_pull_starts_a_plane() {
        let of = |switch: bool, steps: &[(u64, u8, f32)]| {
            let mut a = AirStart { waits: true, pulled: None };
            steps.iter().map(|&(at, pull, speed)| a.step(at, pull, speed, switch)).collect::<Vec<_>>()
        };
        let run = |steps: &[_]| of(false, steps);
        assert_eq!(run(&[(0, 0, 0.0), (900, 120, 0.0), (1000, 20, 0.0), (2000, 255, 0.0), (2400, 200, 0.0), (2500, 10, 0.0), (3000, 255, 0.0)]), [true, true, true, true, true, false, false]);
        assert_eq!(run(&[(0, 255, f32::NAN), (1400, 255, 0.5), (1500, 255, 0.5)]), [true, true, false], "held");
        assert_eq!(run(&[(0, 0, 20.0), (10, 0, 0.0)]), [false; 2], "in the air");
        // A switch: past its click, wherever R2 then stays.
        assert_eq!(of(true, &[(0, 0, 0.0), (900, 120, 0.0), (1000, 170, 0.0), (1200, 170, 0.0), (1300, 170, 0.0)]), [true, true, true, true, false]);
        assert_eq!(of(true, &[(0, 200, 0.0), (100, 10, 0.0), (200, 255, 0.0)]), [true, false, false]);
    }

    #[test]
    fn only_a_hard_start_is_a_launch() {
        let mut l = Launch { hard: false, fast: false };
        let steps = [(100, 0.0), (210, 0.0), (190, 5.0), (255, 9.0), (255, 11.0), (255, 6.0), (255, 3.0), (170, 3.0), (255, f32::NAN)];
        assert_eq!(steps.map(|(p, s)| l.step(p, s, false).1), [false, true, true, true, false, false, true, false, false]);
        assert_eq!([(0, 0.0), (0, 20.0), (0, f32::NAN)].map(|(p, s)| l.step(p, s, false).0), [true, false, false]);
        let mut l = Launch { hard: false, fast: false };
        assert_eq!([0.0, 12.0, 29.0, 31.0, 20.0].map(|s| l.step(255, s, true).1), [true, true, true, false, false], "a take-off");
    }

    #[test]
    fn backwards_is_believed_only_after_forwards() {
        let mut a = Along { works: false, wrong: false, proven: false };
        assert_eq!([a.step(0.0, 0.0), a.step(1.0, -1.0)], [Rolls::Unknown; 2], "the native may not answer");
        assert_eq!([a.step(7.0, 6.8), a.step(0.1, 0.1), a.step(1.5, -1.4), a.step(1.0, 0.9)], [Rolls::Forward, Rolls::Back, Rolls::Back, Rolls::Forward]);
        let mut spun = a;
        assert_eq!([a.step(12.0, -11.0), a.step(1.0, -1.0)], [Rolls::Unknown; 2], "not along the vehicle");
        // Once it was driven down a street by it: a spin is a spin, in the next car too.
        assert_eq!([spun.step(15.0, 14.9), spun.step(9.3, 0.1), spun.step(8.9, -4.8), spun.step(3.0, 2.9)], [Rolls::Forward, Rolls::Back, Rolls::Back, Rolls::Forward]);
        let mut next = spun.another();
        assert_eq!([next.step(9.0, -8.9), next.step(9.0, 8.9), next.step(9.0, -8.9)], [Rolls::Unknown, Rolls::Forward, Rolls::Back]);
    }
}
