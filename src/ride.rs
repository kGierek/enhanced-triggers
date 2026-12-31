//! State of the player's vehicle, read through the title's natives: its kind, speed and direction, gear changes,
//! flights and landings, wheelspin, the condition of its engine, and the refuelling scene at a petrol station.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ammo::PLAYER_PED_ID;
use crate::haptics::{fuel, recoil::micros};
use crate::models::{AIRBOATS, BICYCLES, BOATS, DRONES, HEAVY, HELICOPTERS, INFLATABLES, JETSKIS, KAYAKS, MOTORCYCLES, PLANES, SWITCHED, VEHICLES};
use crate::paddle::TRIGGER_MS;
use crate::trigger::Nozzle;
use crate::vh::Api;

pub(crate) const VEHICLE_USING: u64 = 0xE5D1_5782_9F6B_52FE;
const ENTITY_MODEL: u64 = 0x6DEF_2C9A_2589_560C;
/// IS_VEHICLE_SIREN_ON (vehicle) -> bool, identified by name in ViceHook's and VISE's lists.
const SIREN_ON: u64 = 0x2BD8_340A_7E06_12F6;
/// IS_VEHICLE_IN_BURNOUT, IS_VEHICLE_ON_ALL_WHEELS (vehicle) -> bool.
const IN_BURNOUT: u64 = 0x03F9_F3B7_C0AF_D657;
const ON_ALL_WHEELS: u64 = 0xD69A_B11F_F2A2_EE6A;
/// IS_ENTITY_IN_AIR (entity) -> bool, queried for helicopters only.
const IN_AIR: u64 = 0xB68D_FF49_7791_C813;
const MAX_SPEED: u64 = 0x6EAD_60F4_01AD_0CBB;
const ENGINE_HEALTH: u64 = 0xBC4D_DF7E_6F24_0053;
/// (vehicle as 16 bytes: two cells, &capacity, &level): capacity and content of the tank in litres. The layout is from
/// VISE (docs/re-deep/vehicle-physics-controls-1.0.2.1.md).
pub(crate) const PETROL: u64 = 0x9D38_25FF_88C2_ACF0;
/// (entity as two cells) -> whether it still exists.
const EXISTS: u64 = 0xD1F0_E988_2BD4_2914;
/// How long the car is tracked after the player has got out (ms), as refuelling takes place on foot.
const CAR_KEPT_MS: u64 = 60_000;
/// () -> the player's last vehicle (entity as two cells).
pub(crate) const LAST_VEHICLE: u64 = 0xF4F4_E615_D069_188D;
const ON_BIKE: u64 = 0x94C7_4948_338D_2A83;
const SPEED: u64 = 0x5ACC_207E_0494_5AEF;
pub(crate) const SPEED_VECTOR: u64 = 0x95BE_623A_0D24_F67E;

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

impl Kind {
    /// Cars, trucks and motorcycles: vehicles with an engine and wheels, the only ones that change gears.
    pub(crate) fn on_road(self) -> bool {
        matches!(self, Self::Other | Self::Motorcycle)
    }
}

/// 0: not known, otherwise the [`Kind`] plus 1.
static KIND: AtomicU8 = AtomicU8::new(0);
static ROLLS: AtomicU8 = AtomicU8::new(0);

/// Kind of the player's vehicle. None: not known.
pub(crate) fn kind() -> Option<Kind> {
    const KINDS: [Option<Kind>; 8] = [
        None, Some(Kind::Other), Some(Kind::Motorcycle), Some(Kind::Bicycle), Some(Kind::Boat), Some(Kind::Plane), Some(Kind::Helicopter), None,
    ];
    KINDS[usize::from(KIND.load(Relaxed)).min(7)]
}

/// Speeds (m/s; 7, 14 and 22 km/h) from which on the resistance of a bicycle's pedals is lower by one step each. It
/// increases again 0.7 m/s below them.
const LIGHTER: [f32; 3] = [2.0, 4.0, 6.0];

/// Number of these steps at `speed`; `was`: the previous number.
fn steps(was: u8, speed: f32) -> u8 {
    (0..3u8).filter(|&i| speed >= LIGHTER[usize::from(i)] - if was > i { 0.7 } else { 0.0 }).count() as u8
}

/// Progress of a bicycle, from 0 (stationary or starting) to 3 (rolling).
pub(crate) fn rolling() -> u8 {
    static STEP: AtomicU8 = AtomicU8::new(0);
    let step = steps(STEP.load(Relaxed), f32::from_bits(SPEED_NOW.load(Relaxed)));
    STEP.store(step, Relaxed);
    step
}

/// Direction in which the vehicle moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Rolls {
    #[default]
    Unknown,
    Forward,
    /// Backward, or stationary.
    Back,
}

pub(crate) fn rolls() -> Rolls {
    [Rolls::Unknown, Rolls::Forward, Rolls::Back][usize::from(ROLLS.load(Relaxed)).min(2)]
}

/// Speed of the vehicle (m/s, `f32` bits; NaN: not known).
static SPEED_NOW: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());

/// Detects a start at full gas.
struct Launch {
    hard: bool,
    fast: bool,
}

impl Launch {
    /// Full gas begins at 80% of the travel. The vehicle counts as slow up to 36 km/h, a plane up to 108 km/h, at which
    /// it can take off. Both have a hysteresis: 70% of the travel, and 14 km/h (a plane 54 km/h). Returns whether the
    /// vehicle is slow, and whether it is at full gas as well.
    fn step(&mut self, pull: u8, speed: f32, plane: bool) -> (bool, bool) {
        self.hard = pull >= if self.hard { 180 } else { 205 };
        let (again, until) = if plane { (15.0, 30.0) } else { (4.0, 10.0) };
        self.fast = speed > if self.fast { again } else { until };
        let slow = !self.fast && speed.is_finite();
        (slow, slow && self.hard)
    }
}

/// The same in reverse, with L2.
pub(crate) fn launch_back(pull: u8) -> (bool, bool) {
    static NOW: Mutex<Launch> = Mutex::new(Launch { hard: false, fast: false });
    NOW.lock().unwrap_or_else(|e| e.into_inner()).step(pull, f32::from_bits(SPEED_NOW.load(Relaxed)), false)
}

/// Whether the vehicle is slow, and whether it starts at full gas, with R2 pulled to `pull`.
pub(crate) fn launch(pull: u8) -> (bool, bool) {
    static NOW: Mutex<Launch> = Mutex::new(Launch { hard: false, fast: false });
    NOW.lock().unwrap_or_else(|e| e.into_inner()).step(pull, f32::from_bits(SPEED_NOW.load(Relaxed)), kind() == Some(Kind::Plane))
}

/// Engine start of a plane or a helicopter that the player has just entered: the first pull of R2 starts it. Unlike in
/// a car, the title does not report this.
struct AirStart {
    waits: bool,
    /// Since when R2 has been pulled to its end (ms).
    pulled: Option<u64>,
}

impl AirStart {
    /// Whether the start is still pending, with R2 pulled to `pull`. A lever has to be pulled to its end, and a switch
    /// only past its click. With a switch the start is over earlier, as the vibration of the rotor follows soon after.
    fn step(&mut self, at: u64, pull: u8, speed: f32, switch: bool) -> bool {
        let (end, held) = if switch { (160, 300) } else { (230, 1500) };
        if self.waits && pull >= end {
            self.pulled.get_or_insert(at);
        }
        // The start is over when R2 is released or has been held long enough; or if the vehicle moves, as its engine is
        // running then.
        let over = self.pulled.is_some_and(|from| pull < 40 || at.wrapping_sub(from) >= held);
        self.waits &= !over && !(speed > 3.0);
        self.waits
    }
}

/// Whether the engine is started with a switch instead of a lever.
static SWITCH: AtomicBool = AtomicBool::new(false);
/// Whether the vehicle is heavy (a truck, a bus), by its model.
static HEAVY_NOW: AtomicBool = AtomicBool::new(false);
/// Whether the wheels spin while the vehicle is stationary (IS_VEHICLE_IN_BURNOUT).
static BURNOUT: AtomicBool = AtomicBool::new(false);

pub(crate) fn burnout() -> bool {
    BURNOUT.load(Relaxed)
}

/// When the siren of the vehicle driven by the player was last detected as on (ms; 0: it is off).
static SIREN: AtomicU64 = AtomicU64::new(0);

/// When the siren was switched on (ms).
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
        tracing::info!("light bar: the player's siren is {}", if on { "on" } else { "off" });
    }
}

/// Duration of the jolt on landing by severity 0 to 2 (ms); the last one leaves time for a second pulse, the rebound.
/// And the minimum duration of a flight for a landing to count (ms).
const LANDING_MS: [u64; 3] = [160, 160, 220];
const FLIGHT_MS: u64 = 500;
/// Gravity: decrease of the upward speed in free fall (m/s²).
const G: f32 = 9.8;
/// Fall speeds from which a landing has severity 1 and 2 (m/s): drops of 0.8 m and 3.3 m. A drop of 0.5 m stays at
/// severity 0.
const HARDER: [f32; 2] = [4.0, 8.0];

/// State of a helicopter: 0 not known, or no helicopter; 1 on the ground; 2 in the air.
static HELI: AtomicU8 = AtomicU8::new(0);

/// Detects the take-off of a helicopter: from the moment R2 is pulled on the ground until shortly after lift-off.
struct Lift {
    left_at: Option<u64>,
    /// Since when it has been in the air (ms). This is a flight only after [`FLOWN`].
    up_at: Option<u64>,
    pulls: bool,
    /// The helicopter has flown. Setting down or touching a roof with R2 pulled is not a take-off; R2 has to be
    /// released on the ground first.
    flew: bool,
}

/// Time after lift-off that still belongs to the take-off (ms): only until the helicopter is just off the ground.
const LIFTS: u64 = 200;
/// Time in the air after which it is a flight (ms).
const FLOWN: u64 = 2500;

impl Lift {
    /// Whether the helicopter is taking off. `heli`: as [`HELI`]. R2 counts as pulled from a quarter of its travel on,
    /// with a hysteresis.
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

/// Whether a helicopter is on the ground, as reported by the title (`in_air`; None: not known), except for impossible
/// states. If it is reported in the air, but motionless and on all of its wheels or skids, it is on the ground. At 8
/// m/s or more it is not, as a native that fails returns false for everything.
fn stands(in_air: Option<bool>, wheels: Option<bool>, speed: f32) -> bool {
    match in_air {
        Some(false) => speed.is_nan() || speed < 8.0,
        _ => wheels == Some(true) && speed < 1.0,
    }
}

/// [`stands`] for the helicopter the player is in. The title reports a newly spawned one as in the air until it has
/// flown, even if it is motionless and its rotor still slow. Until then it counts as on the ground while it is
/// motionless; otherwise its first take-off would have no vibration.
struct Ground {
    /// The helicopter to which this applies. If the player returns to it, the state is still valid.
    which: [u64; 2],
    /// The title's report is reliable: it has been "on the ground" once, or the helicopter has flown.
    told: bool,
}

impl Ground {
    /// `flies`: the helicopter may already be in flight, as the mod has just been reloaded.
    fn step(&mut self, which: [u64; 2], flies: bool, in_air: Option<bool>, wheels: Option<bool>, speed: f32) -> bool {
        if which != self.which {
            *self = Ground { which, told: flies };
        }
        self.told |= in_air == Some(false) || speed >= 4.0;
        stands(in_air, wheels, speed) || !self.told && speed < 1.0
    }
}

/// Whether the helicopter is taking off now, with R2 pulled to `pull`.
pub(crate) fn lifts(pull: u8) -> bool {
    static NOW: Mutex<Lift> = Mutex::new(Lift { left_at: None, up_at: None, pulls: false, flew: false });
    // SAFETY: only reads the clock.
    NOW.lock().unwrap_or_else(|e| e.into_inner()).step(unsafe { GetTickCount64() }, HELI.load(Relaxed), pull)
}

/// Detects flights and landings of the vehicle. IS_VEHICLE_ON_ALL_WHEELS is already false with a single wheel off the
/// ground (rocks, a kerb, driving on two wheels), so the vehicle must also be falling.
#[derive(Default)]
pub(crate) struct Air {
    /// Since when not all wheels are on the ground, and since when the vehicle is in the air (ms).
    since: Option<u64>,
    from: Option<u64>,
    /// Upward speed at the checks of the last 0.6 s: time (ms) and speed (m/s).
    rose: Vec<(u64, f32)>,
    /// Time (ms) and severity (0 to 2) of the last landing.
    landed: Option<(u64, u8)>,
}

impl Air {
    const NEW: Self = Self { since: None, from: None, rose: Vec::new(), landed: None };

    /// Whether the vehicle is falling: over the last half second its upward speed has decreased by at least half of
    /// what free fall would cause. If the speed is not known (`rises` is NaN), the wheels alone decide.
    fn falls(&self, ms: u64, rises: f32) -> bool {
        let old = self.rose.iter().rev().find(|(at, _)| ms.saturating_sub(*at) >= FLIGHT_MS - 100);
        rises.is_nan() || old.is_some_and(|(at, was)| was - rises >= 0.5 * G * ms.saturating_sub(*at) as f32 / 1000.0)
    }

    /// State at the time `ms`. `ground`: whether all wheels are on the ground, None: not in a vehicle; `rises`: upward
    /// speed (m/s). Returns whether the vehicle is in the air, and the severity of a landing that has just occurred.
    pub(crate) fn step(&mut self, ground: Option<bool>, rises: f32, ms: u64) -> (bool, Option<u8>) {
        let was = self.rose.last().map(|r| r.1);
        match ground {
            None => *self = Air::NEW,
            Some(false) => {
                let since = *self.since.get_or_insert(ms);
                // An abrupt increase of the upward speed: the fall has ended without all wheels on the ground, on one
                // wheel, on the side or on the roof.
                if self.from.is_some() && was.is_some_and(|was| rises - was > 2.5) {
                    self.lands(was, ms);
                    (self.since, self.rose) = (Some(ms), Vec::new());
                // A wheel that is briefly off the ground (a kerb, a bump) is not a flight.
                } else if self.from.is_none() && ms.saturating_sub(since) >= FLIGHT_MS && self.falls(ms, rises) {
                    self.from = Some(since);
                }
                self.rose.retain(|(at, _)| ms.saturating_sub(*at) <= FLIGHT_MS + 100);
                if rises.is_finite() && self.rose.last().is_none_or(|(at, _)| ms.saturating_sub(*at) >= 10) {
                    self.rose.push((ms, rises));
                }
            }
            Some(true) => {
                if self.from.is_some() {
                    self.lands(was, ms);
                }
                (self.since, self.rose) = (None, Vec::new());
            }
        }
        (self.from.is_some(), self.landed.filter(|(at, hard)| ms.saturating_sub(*at) < LANDING_MS[usize::from(*hard)]).map(|l| l.1))
    }

    /// Ends the flight. `rose`: upward speed at the last check in the air (m/s). If it is not known, the fall speed is
    /// derived from the duration of the flight, half of it upwards and half downwards.
    fn lands(&mut self, rose: Option<f32>, ms: u64) {
        let Some(from) = self.from.take() else { return };
        let long = ms.saturating_sub(from) as f32 / 1000.0;
        let fell = rose.map_or(0.5 * G * long, |rose| -rose);
        self.landed = Some((ms, HARDER.iter().filter(|&&v| fell >= v).count() as u8));
        static LINES: AtomicU32 = AtomicU32::new(0);
        if LINES.fetch_add(1, Relaxed) < 60 {
            tracing::info!("vehicle: down again after {long:.1} s, at {fell:.1} m/s");
        }
    }
}

static AIR: Mutex<Air> = Mutex::new(Air::NEW);
/// Upward speed of the vehicle (m/s, `f32` bits; NaN: not known), queried while not all wheels are on the ground.
static RISES: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());

/// Wheelspin under power while driving: maximum duration of the effect, and duration of the knock when the wheels
/// regain grip (ms).
const SPINS_MS: u64 = 1500;
const CAUGHT_MS: u64 = 110;

/// Wheelspin: the tread of a driven wheel moves faster than the vehicle. In a stationary vehicle it is a burnout, which
/// the title reports.
#[derive(Default)]
struct Spin {
    /// The wheels have rolled at the speed of the vehicle at least once. Before that, the value read may not be that of
    /// a wheel.
    rolled: bool,
    since: Option<u64>,
    caught: Option<u64>,
}

impl Spin {
    const NEW: Self = Self { rolled: false, since: None, caught: None };

    /// `along`: speed of the vehicle, forward or backward; `wheel`: tread speed of its fastest wheel (m/s). Returns
    /// whether R2 vibrates because of wheelspin, and whether the wheels have just regained grip.
    fn step(&mut self, ms: u64, gas: u8, along: f32, wheel: Option<f32>) -> (bool, bool) {
        let along = along.abs();
        let over = wheel.map_or(f32::NAN, |w| w - along);
        // The two values may be up to one game frame apart; the tolerance for this increases with the speed.
        let holds = over < 1.2 + 0.03 * along;
        self.rolled |= holds && along > 3.0;
        let begins = self.rolled && gas >= 64 && along > 2.0 && over > 3.0 + 0.06 * along;
        match self.since {
            None if begins => self.since = Some(ms),
            Some(since) if holds || !over.is_finite() || gas < 40 => {
                self.since = None;
                self.caught = (holds && gas >= 40 && ms.saturating_sub(since) >= 200).then_some(ms);
            }
            _ => {}
        }
        (self.since.is_some_and(|s| ms.saturating_sub(s) < SPINS_MS), self.caught.is_some_and(|c| ms.saturating_sub(c) < CAUGHT_MS))
    }
}

static SPIN: Mutex<Spin> = Mutex::new(Spin::NEW);
/// Result of the last check: its time (ms), shifted left by two bits, and the two return values of [`Spin::step`] in
/// the lowest bits.
static SPINS: AtomicU64 = AtomicU64::new(0);

/// Whether the wheel speeds have to be read for the wheelspin effect.
pub(crate) fn spin_asked() -> bool {
    let o = crate::settings::options();
    o.burnout > 0 && matches!(kind(), None | Some(Kind::Other | Kind::Motorcycle)) && !jetski()
}

/// (The wheels spin while driving, the wheels have just regained grip). A result older than 250 ms is ignored.
pub(crate) fn spins() -> (bool, bool) {
    let told = SPINS.load(Relaxed);
    // SAFETY: only reads the clock.
    let fresh = unsafe { GetTickCount64() }.saturating_sub(told >> 2) < 250;
    (fresh && told & 1 != 0, fresh && told & 2 != 0)
}

/// When the handbrake was last applied while driving (ms; 0: never), and the duration of the ratchet clicks of its
/// lever (ms).
static HAND_AT: AtomicU64 = AtomicU64::new(0);
const CLICKS_MS: u64 = 120;

pub(crate) fn hand_clicks() -> bool {
    let at = HAND_AT.load(Relaxed);
    // SAFETY: only reads the clock.
    at != 0 && unsafe { GetTickCount64() }.saturating_sub(at) < CLICKS_MS
}

/// Top speed of the vehicle as given by the title (m/s), and health of its engine (0 to 1), as `f32` bits.
static TOP: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());
static HEALTH: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());

/// Misfires of a damaged engine: short dropouts while the gas is applied. They begin below half of the engine's health
/// and become more frequent as it decreases. A collision with a bus leaves a health of 0.25 (measured).
#[derive(Default)]
pub(crate) struct Cough {
    next: Option<u64>,
    /// The pulse on R2 (ms).
    from: u64,
    until: u64,
}

const COUGH_MS: u64 = 150;

impl Cough {
    /// Whether R2 has the pulse of a misfire at the time `ms`. `rate`: 0 off, 1 rarely, 2 normally, 3 often. `begins` is called
    /// at each misfire with the damage (0 to 1), and returns after how much time (ms) the pulse has to follow.
    pub(crate) fn step(&mut self, health: f32, gas: u8, ms: u64, rate: u8, begins: impl FnOnce(f32) -> u64) -> bool {
        if rate == 0 || !(health < 0.5) || gas < 40 {
            self.next = None;
            return (self.from..self.until).contains(&ms);
        }
        // Interval of 7 s at half of the health, down to 1.2 s near zero, varied by up to 30%.
        let h = health.clamp(0.05, 0.5);
        let base = 1200.0 + (h - 0.05) / 0.45 * 5800.0;
        let base = base * [1.0, 1.6, 1.0, 0.6][usize::from(rate.min(3))];
        let uneven = 700 + (ms.wrapping_mul(2_654_435_761) >> 7) % 600;
        let next = *self.next.get_or_insert(ms + (base as u64) * uneven / 1000);
        if ms >= next {
            self.from = ms + begins(1.0 - 2.0 * h);
            self.until = self.from + COUGH_MS;
            self.next = None;
        }
        (self.from..self.until).contains(&ms)
    }
}

/// Test override for the speed of the vehicle (m/s).
#[cfg(test)]
pub(crate) fn as_if_at(speed: f32) {
    SPEED_NOW.store(speed.to_bits(), Relaxed);
}

/// Test override for the vehicle kind.
#[cfg(test)]
pub(crate) fn as_if_in(kind: Option<Kind>) {
    KIND.store(kind.map_or(0, |k| k as u8 + 1), Relaxed);
}

/// Speed of the player's vehicle (m/s); None: unknown.
pub(crate) fn speed() -> Option<f32> {
    Some(f32::from_bits(SPEED_NOW.load(Relaxed)).abs()).filter(|s| s.is_finite())
}

/// Speed as a share of the top speed (0 to 1), both as given by the title.
pub(crate) fn speed_share() -> Option<f32> {
    let [speed, top] = [SPEED_NOW.load(Relaxed), TOP.load(Relaxed)].map(f32::from_bits);
    (speed.is_finite() && top.is_finite() && top > 1.0).then(|| (speed / top).clamp(0.0, 1.0))
}

/// Detects an engine at its limit: full gas, with the speed no longer increasing, near the top speed given by the
/// title. On level ground a car reaches 91 to 93% of that speed (measured).
#[derive(Default)]
pub(crate) struct Limit {
    /// Speed at intervals of half a second over the last two seconds: time (ms) and speed (m/s).
    seen: [(u64, f32); 5],
    fired: Option<u64>,
}

const LIMIT_PULSE_MS: u64 = 1500;

impl Limit {
    /// `mode`: 0 off, 1 one short pulse each time, 2 for as long as it lasts.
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

/// Current gear (-1: not known).
static GEAR: AtomicI32 = AtomicI32::new(-1);
/// State of the engine (0: not known). It is only reset at present, and not read.
static ENGINE_ON: AtomicU8 = AtomicU8::new(0);

/// Called by the hook in the title with the current gear (-1: not known). A change starts the effects of a gear change.
pub(crate) fn note_gear(gear: i32) {
    let was = GEAR.swap(gear, Relaxed);
    if was >= 0 && gear >= 0 && was != gear {
        let ms = unsafe { GetTickCount64() };
        SHIFT.lock().unwrap_or_else(|e| e.into_inner()).start(ms, gear > was);
    }
}

static SHIFT: Mutex<Shift> = Mutex::new(Shift { at: None, up: true });

/// A gear change on the trigger: it is released, snaps back and vibrates, like the gate of a shift lever. The durations
/// of 70, 45 and 65 ms are from mitschud.
#[derive(Default)]
pub(crate) struct Shift {
    at: Option<u64>,
    up: bool,
}

const SHIFT_RELEASE_MS: u64 = 70;
const SHIFT_SNAP_MS: u64 = 45;
const SHIFT_BUZZ_MS: u64 = 65;

/// Phase of a gear change: the trigger is released, snaps back, or vibrates.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Phase {
    Release,
    Snap,
    Buzz,
}

impl Shift {
    /// The title reports a new gear at the time `ms`, which starts the change. `up`: a higher gear.
    pub(crate) fn start(&mut self, ms: u64, up: bool) {
        (self.at, self.up) = (Some(ms), up);
    }

    /// The phase at the time `ms`, and whether the change is to a higher gear.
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

/// The gear change in progress, if there is one.
pub(crate) fn shift() -> Option<(Phase, bool)> {
    SHIFT.lock().unwrap_or_else(|e| e.into_inner()).phase(unsafe { GetTickCount64() })
}

static COUGH: Mutex<Cough> = Mutex::new(Cough { next: None, from: 0, until: 0 });
static LIMIT: Mutex<Limit> = Mutex::new(Limit { seen: [(0, 0.0); 5], fired: None });

/// Whether the vehicle is fast, by the top speed given by the title: a sports motorcycle, a sports car. For comparison,
/// the value of a sedan is 55.2 m/s.
pub(crate) fn fast(kind: Kind) -> bool {
    let top = f32::from_bits(TOP.load(Relaxed));
    top >= match kind {
        Kind::Motorcycle => 50.0,
        _ => 60.0,
    }
}

/// (The engine misfires, the engine is at its limit), now. `gas`: position of the pedal; `rate` and `mode`: options of
/// the two effects.
pub(crate) fn engine(gas: u8, rate: u8, mode: u8) -> (bool, bool) {
    let ms = unsafe { GetTickCount64() };
    let (health, top, speed) = [HEALTH.load(Relaxed), TOP.load(Relaxed), SPEED_NOW.load(Relaxed)].map(f32::from_bits).into();
    let cough = COUGH.lock().unwrap_or_else(|e| e.into_inner()).step(health, gas, ms, rate, crate::haptics::cough::begins);
    let limit = LIMIT.lock().unwrap_or_else(|e| e.into_inner()).step(speed, top, gas, ms, mode);
    (cough, limit)
}
static GROUND: AtomicU8 = AtomicU8::new(0);

/// (In the air, severity of a landing that has just occurred), now.
pub(crate) fn air() -> (bool, Option<u8>) {
    let ground = match GROUND.load(Relaxed) { 1 => Some(true), 2 => Some(false), _ => None };
    let rises = f32::from_bits(RISES.load(Relaxed));
    let mut air = AIR.lock().unwrap_or_else(|e| e.into_inner());
    // The time is taken while the lock is held: several threads call this function, and the times must not decrease.
    air.step(ground, rises, unsafe { GetTickCount64() })
}

/// Whether the vehicle is a jet ski: handled as a motorcycle, but started with a button.
static JETSKI_NOW: AtomicBool = AtomicBool::new(false);

pub(crate) fn jetski() -> bool {
    JETSKI_NOW.load(Relaxed)
}

/// Type of boat: 1 kayak, 2 airboat, 3 inflatable, 0 any other.
static HULL: AtomicU8 = AtomicU8::new(0);

/// Whether the boat is (a kayak, an airboat, an inflatable).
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

/// Kind of a vehicle by the id of its model. None: the id is not in the lists, which does not say anything about its
/// kind.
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

/// The same for any vehicle, such as one in which the player is a passenger (used for precipitation).
pub(crate) fn kind_of(api: &Api, [a, b]: [u64; 2]) -> Option<Kind> {
    if api.has(ENTITY_MODEL) { of_model(api.ask(ENTITY_MODEL, &[a, b])[0]) } else { None }
}

/// Plausibility check for the value that is read as the speed along the vehicle.
#[derive(Clone, Copy)]
struct Along {
    /// The vehicle has moved forward at least once; and an impossible value has occurred.
    works: bool,
    wrong: bool,
    /// The value has been correct for a vehicle moving forward before, and is trusted from then on. A spinning car
    /// moves backwards fast (for example -4.8 m/s at 8.9 m/s), which would otherwise count as impossible.
    proven: bool,
}

impl Along {
    /// State for another vehicle, whose direction has to be determined anew.
    fn another(self) -> Along {
        Along { works: false, wrong: false, proven: self.proven }
    }

    /// `speed`: speed of the vehicle; `y`: its speed forward (m/s).
    fn step(&mut self, speed: f32, y: f32) -> Rolls {
        if !self.wrong && !self.proven && speed > 8.0 && y.is_finite() && y < -0.5 * speed {
            // No vehicle moves backwards like this: the value is not the speed along the vehicle.
            self.wrong = true;
            tracing::info!("vehicle: its direction cannot be read here");
        }
        self.works |= y > 2.0 && y > 0.7 * speed;
        // Almost the entire speed is forward, which rules out a coincidence.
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
    /// When the player got out (ms; 0: still in the car, or not detected).
    out_at: u64,
    read_at: u64,
    /// The car has an electric motor: it takes no fuel.
    electric: bool,
}

static TANK: Mutex<Tank> = Mutex::new(Tank { car: [0; 2], left_at: None, out_at: 0, read_at: 0, electric: false });

/// Maximum time from the exit out of the car to the start of the refuelling scene (ms). The scene itself takes the
/// player out of the car, so it always begins with the exit. The machines in the gym run the same tasks (163, 164) at
/// their weight prompt; without this limit, the vibration on R2 would begin there.
const SCENE_STARTS_MS: u64 = 2000;

/// Whether a refuelling scene can start now: the player has just exited the car.
fn just_out(out_at: u64, ms: u64) -> bool {
    out_at != 0 && ms.wrapping_sub(out_at) <= SCENE_STARTS_MS
}

/// Whether both triggers are to be free because a menu has taken over the pedals: that of a petrol station, in the car
/// or while the player sits in its scene.
pub(crate) fn held_up() -> bool {
    let at = HELD_UP_AT.load(Relaxed);
    at != 0 && unsafe { GetTickCount64() }.wrapping_sub(at) < 300
}

static HELD_UP_AT: AtomicU64 = AtomicU64::new(0);

/// GET_CONTROL_NORMAL (pad 0, control) -> float; IS_CONTROL_PRESSED (pad 0, control) -> bool. Identified by ViceHook's
/// table.
const NORMAL: u64 = 0xACD8_4A9C_13C3_6472;
pub(crate) const PRESSED: u64 = 0x6A8D_A5B5_0C5D_E432;
/// Ids of controls: the joaat hash of the INPUT_* name in lower case (for example INPUT_JUMP: 0xD9D0E1C0). These are
/// INPUT_VEH_ACCELERATE and INPUT_VEH_CAR_ACCELERATE, and INPUT_VEH_BRAKE.
const GAS: [u32; 2] = [0x5B9F_D4E2, 0xB9F5_44B0];
const BRAKE: u32 = 0x6E1F_639B;

/// Detects whether a menu has taken over the pedals of a stationary vehicle; checked ten times per second. The menu of
/// a petrol station (repair or refuel) opens in the car after cross is held at its prompt. While it is open, the title
/// disables the controls of the pedals and ignores R2: the flags of their frame change from 0x0a to 0x08, that is, the
/// enabled bit 0x02 is cleared, as by DISABLE_CONTROL_ACTION, and their mappings are inactive. This happens nowhere
/// else. Both triggers are therefore released while the gas is disabled (two checks), and restored as soon as it is
/// enabled again, without requiring a pull.
///
/// If the controls cannot be read (builds other than 1.0.2.1), a pedal that the game ignores is the indicator instead,
/// until the game responds to a pedal again.
///
/// Not suitable: releasing the triggers while cross is held; and the natives for controls, which never report a
/// disabled one.
struct Standing {
    read_at: u64,
    /// Consecutive checks with the gas disabled; and with a pedal pulled but ignored.
    disabled: u8,
    ignored: u8,
    menu: bool,
    lines: u32,
}

static STANDING: Mutex<Standing> = Mutex::new(Standing { read_at: 0, disabled: 0, ignored: 0, menu: false, lines: 0 });

/// Flag of a control in the title's frame: enabled.
const ENABLED: u8 = 0x02;

/// Whether a menu has taken over the pedals. If the title's controls are known (`gas_disabled`: number of checks), they
/// decide: the gas is disabled for two checks while the vehicle is stationary. Otherwise the pedals decide, based on
/// the previous state (`had`): the menu opens when the game ignores a pedal, and closes when the game responds to a
/// pedal again or the vehicle moves.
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
    // Whether the title has disabled the gas (all of its known controls).
    let disabled = crate::title::controls(&GAS).and_then(|gas| {
        let known: Vec<u8> = gas.into_iter().flatten().map(|c| c.flags).collect();
        (!known.is_empty()).then(|| known.iter().all(|f| f & ENABLED == 0))
    });
    st.disabled = if disabled == Some(true) && stands { st.disabled.saturating_add(1) } else { 0 };
    // If this is not known, the pedals are checked: pulled, but without effect in the game.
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

/// The nozzle in the player's hand, for R2: on foot next to the car just exited, in the title's refuelling scene. The fuel
/// level itself only rises once the scene is over, back in the car. None: no nozzle, or its valve has closed.
pub(crate) fn nozzle() -> Option<Nozzle> {
    let (at, shut) = (PUMP_AT.load(Relaxed), SHUT_AT.load(Relaxed));
    if shut != 0
        && let Some(since) = micros().checked_sub(shut)
    {
        return closed(since / 1000);
    }
    (at != 0 && unsafe { GetTickCount64() }.wrapping_sub(at) < PUMP_MS).then_some(Nozzle::Lever)
}

/// When the player was last detected at the pump (ms).
static PUMP_AT: AtomicU64 = AtomicU64::new(0);
/// When the lever gives way because the tank is full (µs, see [`micros`]). 0: the valve has not closed.
static SHUT_AT: AtomicU64 = AtomicU64::new(0);
/// How long a detection remains valid (ms). The scene is checked ten times per second; a short delay of the script must
/// not end the effect.
const PUMP_MS: u64 = 500;
/// Time from the moment at which the lever gives way to its knock, and the duration of the knock (ms).
const GIVES_MS: u64 = 25;
const KNOCKS_MS: u64 = 60;

/// The nozzle `since` ms after its lever gave way.
fn closed(since: u64) -> Option<Nozzle> {
    match since {
        0..GIVES_MS => Some(Nozzle::GivesWay),
        _ if since < GIVES_MS + KNOCKS_MS => Some(Nozzle::Knocks),
        _ => None,
    }
}

/// Time from the title's signal until the lever gives way, and until the knock in the grips is output (ms), so that this
/// one and that of the lever are felt at the same moment. `output`: latency of the grips (ms); None: they have no knock.
fn together(output: Option<f32>) -> [u64; 2] {
    let Some(output) = output else { return [0; 2] };
    let knocks = (output - TRIGGER_MS).max(GIVES_MS as f32);
    [knocks as u64 - GIVES_MS, (knocks + TRIGGER_MS - output) as u64]
}

/// The tank is full: the valve closes.
fn shuts() {
    let felt = fuel::wanted();
    let [lever, grips] = together(felt.then(crate::haptics::latency::output_ms));
    SHUT_AT.store(micros() + 1000 * lever, Relaxed);
    if felt {
        fuel::shuts(grips);
    }
}

/// Name hashes of the sounds that the scene's script plays: the first one from the moment at which the fuel begins to flow
/// with R2 pulled, usually until the end of the scene; the second one when the pump stops. Build 1.0.2.1.
const POURS: u32 = 0x0739_3E3B;
const STOPS: u32 = 0xC367_4A27;
/// R2 position (0 to 255) from which on the fuel can flow, at the end of the lever's free travel; and the one below which
/// the lever counts as released.
const OPENS: u8 = 51;
pub(crate) const LETS_GO: u8 = 40;
/// Minimum R2 position for the valve to close by itself. If the pump stops at a lower one, the player may have released the
/// lever.
const HELD: u8 = 128;
/// If the title's sounds have not been found yet, the fuel flows after R2 has been held for this long (ms).
const UNKNOWN_MS: u64 = 500;

/// The flow of the fuel during the refuelling scene.
#[derive(Clone, Copy)]
struct Flow {
    /// Since when R2 has been held (ms).
    held: Option<u64>,
    /// The title's sounds have been found at least once.
    known: bool,
    /// Whether the second sound was playing in the last frame, and whether the pump has stopped since R2 was pulled.
    stops: bool,
    stopped: bool,
    /// The tank is full, by the second sound.
    full: bool,
}

impl Flow {
    const NEW: Self = Self { held: None, known: false, stops: false, stopped: false, full: false };

    /// The state before the lever is pulled.
    fn again(self) -> Self {
        Self { known: self.known, ..Self::NEW }
    }

    /// Evaluates one frame with the nozzle in the player's hand. `pours` and `stops`: the title's sounds are playing.
    /// Returns whether the fuel flows, and whether the tank has just been filled.
    fn step(&mut self, ms: u64, pull: u8, pours: bool, stops: bool) -> (bool, bool) {
        self.known |= pours;
        let held = pull > if self.held.is_some() { LETS_GO } else { OPENS };
        let pulled = held && self.held.is_none();
        self.held = held.then(|| self.held.unwrap_or(ms));
        let ends = !std::mem::replace(&mut self.stops, stops) && stops;
        // After a stop with the lever released, the fuel flows again when it is pulled.
        self.stopped = ends || self.stopped && !pulled && pull < HELD;
        let fills = ends && pull >= HELD && !self.full;
        self.full |= fills;
        let flows = !self.full && !self.stopped && self.held.is_some_and(|since| pours || !self.known && ms.saturating_sub(since) >= UNKNOWN_MS);
        (flows, fills)
    }
}

/// Follows the flow in every frame of the script while the nozzle is in the player's hand.
fn pours(ms: u64) {
    let mut scene = SCENE.lock().unwrap_or_else(|e| e.into_inner());
    if scene.hand.is_none() {
        return;
    }
    let (base, pull) = (crate::title::base(), crate::pad::for_triggers().1[1]);
    let [pours, stops] = [POURS, STOPS].map(|sound| base != 0 && crate::phone::playing(base, sound).next().is_some());
    let (flows, fills) = scene.flow.step(ms, pull, pours, stops);
    fuel::flows(flows);
    crate::gauge::pumps(scene.litres, flows, scene.flow.full);
    if fills {
        shuts();
    }
    let told = [flows, pours, stops, scene.flow.held.is_some()];
    let was = std::mem::replace(&mut scene.told, told);
    if (flows != was[0] || crate::haptics::measure::ON && told != was) && scene.lines < 100 {
        scene.lines += 1;
        tracing::info!(
            "refuel: {}, R2 {pull}; the title's sounds: pours {pours}, stops {stops}",
            if fills { "the tank is full" } else if flows { "the fuel flows" } else { "no fuel flows" }
        );
    }
}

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
    /// When the scene was last detected (ms).
    seen: u64,
    /// The player sits in the car during the scene: the menu of the station is open.
    seated: bool,
    flow: Flow,
    /// Capacity and content of the tank as last read (litres).
    litres: Option<[f32; 2]>,
    /// Whether the fuel flowed in the last frame, whether the title's two sounds were playing, and whether R2 was held (for
    /// the log).
    told: [bool; 4],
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
    flow: Flow::NEW,
    litres: None,
    told: [false; 4],
});

/// Determines ten times per second whether the player is in the title's refuelling scene, and at which stage, while "on
/// foot" next to the car: the title's own vehicle code is inactive during the entire scene, so the player counts as on
/// foot from its start. Tasks 163 and 164 run during the entire scene, but not when the player gets out of a car
/// elsewhere; 163 with 141 is an exercise in the gym.
///
/// Sequence: cross is held at the station's prompt in the car. The station's menu (repair or refuel) opens while the
/// player still sits in the car, and refuelling is selected with cross. The player gets out, and holds R2 at the pump
/// while the petrol flows. The scene's camera then returns the player to the car.
///
/// Seated in the car during the scene: the triggers are released ([`held_up`]). Standing with the normal camera: the
/// nozzle is in the player's hand, unless the car is `electric`.
fn at_the_pump(api: &Api, [capacity, litres]: [f32; 2], electric: bool, fresh: bool, ms: u64) {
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
            tracing::info!("refuel: the scene's tasks, but not on leaving the vehicle: not refuelling (a gym machine's prompt runs them too)");
        }
    }
    let seated = in_scene && api.has(SITTING) && api.ask(SITTING, &[a, b])[0] & 0xFF != 0;
    let cam = api.has(GAME_CAM) && api.ask(GAME_CAM, &[])[0] & 0xFF != 0;
    let in_hand = in_scene && !seated && cam && !electric;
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
        (scene.since, scene.chosen, scene.flow) = (Some(ms), false, scene.flow.again());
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
    // Once the tank is full, the nozzle is put back.
    if in_hand && !scene.flow.full {
        if scene.hand.is_none() {
            (scene.hand, scene.held, scene.at) = (Some(ms), 0, ms);
            scene.flow = scene.flow.again();
            SHUT_AT.store(0, Relaxed);
            if scene.lines < 100 {
                scene.lines += 1;
                tracing::info!("refuel: at the pump");
            }
        }
        // The lever is there as soon as the player stands at the pump. Waiting for the menu selection would delay it; the
        // menu appears in the car and is handled above.
        PUMP_AT.store(ms, Relaxed);
        if r2 {
            scene.held += ms.wrapping_sub(scene.at).min(500);
        }
        scene.at = ms;
    } else if scene.misses >= 2 {
        hand_empty(&mut scene, ms);
    }
}

/// The nozzle is put back, if it was in the player's hand: the scene's camera is back when the tank is full. If R2 is still
/// pulled then and the title's sounds have not shown it, the valve closes now.
fn hand_empty(scene: &mut Scene, ms: u64) {
    let Some(since) = scene.hand.take() else { return };
    PUMP_AT.store(0, Relaxed);
    fuel::flows(false);
    let squeezed = std::mem::take(&mut scene.squeezed) || crate::pad::for_triggers().1[1] > 40;
    if scene.held >= 300 && squeezed && !scene.flow.full {
        shuts();
    }
    if scene.lines < 100 && ms.wrapping_sub(since) > 300 {
        scene.lines += 1;
        let (lasted, held) = (ms.wrapping_sub(since) as f32 / 1000.0, scene.held as f32 / 1000.0);
        tracing::info!("refuel: away from the pump after {lasted:.1} s, R2 held {held:.1} s");
    }
}

/// Ends the scene, if there was one.
fn scene_over(scene: &mut Scene, ms: u64) {
    hand_empty(scene, ms);
    if let Some(since) = scene.since.take()
        && scene.lines < 100
    {
        scene.lines += 1;
        tracing::info!("refuel: the scene is over after {:.1} s", ms.wrapping_sub(since) as f32 / 1000.0);
    }
}

/// The car the player is in or has just exited. While the player is on foot next to it, checks ten times per second
/// whether it is being refuelled (a car that has a tank and still exists).
fn by_the_car(api: &Api, vehicle: [u64; 2]) {
    let ms = unsafe { GetTickCount64() };
    let mut tank = TANK.lock().unwrap_or_else(|e| e.into_inner());
    // If the mod is loaded while the player is on foot (a reload at the pump), the exit from the car has not been
    // detected: the title's last vehicle is used instead, once. This is skipped if the player has been detected in a
    // vehicle.
    static LOOKED_BACK: AtomicBool = AtomicBool::new(false);
    if vehicle != [0; 2] {
        LOOKED_BACK.store(true, Relaxed);
        tank.electric = crate::telemetry::engine().map_or(tank.electric && tank.car == vehicle, |e| crate::pedals::electric(&e));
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
        (tank.car, tank.left_at, tank.out_at, tank.electric) = (car, Some(ms), ms, false);
        tracing::info!("refuel: loaded on foot: the last vehicle is watched for a minute");
    }
    if tank.out_at == 0 {
        tank.out_at = ms;
    }
    pours(ms);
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
    // The player left the car long ago, or it no longer exists: towed, destroyed or removed by the game.
    let left = ms.wrapping_sub(*tank.left_at.get_or_insert(ms)) > CAR_KEPT_MS;
    if left || !api.has(PETROL) || !(api.has(EXISTS) && api.ask(EXISTS, &[car[0], car[1]])[0] & 0xFF != 0) {
        tank.car = [0; 2];
        scene_over(&mut SCENE.lock().unwrap_or_else(|e| e.into_inner()), ms);
        return;
    }
    let litres = crate::gauge::tank(api, car).unwrap_or_default();
    SCENE.lock().unwrap_or_else(|e| e.into_inner()).litres = Some(litres);
    let fresh = just_out(tank.out_at, ms);
    at_the_pump(api, litres, tank.electric, fresh, ms);
}

/// Whether the first check of the mod was made within the last second. The player may be anywhere at that time, as the
/// mod can be reloaded while the vehicle is moving. Called each frame, from the first one on.
fn came_in() -> bool {
    static FIRST: AtomicU64 = AtomicU64::new(0);
    // SAFETY: only reads the clock.
    let ms = unsafe { GetTickCount64() };
    let first = FIRST.compare_exchange(0, ms, Relaxed, Relaxed).map_or_else(|first| first, |_| ms);
    ms.saturating_sub(first) < 1000
}

/// Called by the script each frame.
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
    crate::doors::poll(api, vehicle);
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
        SPINS.store(0, Relaxed);
        HEALTH.store(f32::NAN.to_bits(), Relaxed);
        TOP.store(f32::NAN.to_bits(), Relaxed);
        SPEED_NOW.store(f32::NAN.to_bits(), Relaxed);
        ENGINE_ON.store(0, Relaxed);
        crate::behind::poll(api, vehicle, 0.0);
        crate::craft::leaves();
        crate::cycle::leaves();
        crate::paddle::leaves();
        crate::float::leaves();
        crate::wheels::on_foot(api);
        crate::heat::on_foot();
        crate::sinks::leaves();
        return;
    }
    let [a, b] = vehicle;
    let fresh = vehicle != last.vehicle;
    if fresh {
        last.vehicle = vehicle;
        // The direction is determined anew for each vehicle: an implausible value for one does not affect the next.
        last.along = last.along.another();
        let model = api.ask(ENTITY_MODEL, &[a, b])[0];
        let [p, q] = api.ask(PLAYER_PED_ID, &[]);
        let on_bike = api.ask(ON_BIKE, &[p, q])[0] & 0xFF != 0;
        // The groups of the model list are not limited to one kind each; the title's class identifies the aircraft.
        let kind = match (of_model(model), crate::title::class()) {
            (None | Some(Kind::Other), 1) => Some(Kind::Plane),
            (None | Some(Kind::Other), 5) => Some(Kind::Helicopter),
            (kind, _) => kind,
        };
        // The native may return true for bicycles as well, so it is only used if the model is not known.
        let kind = kind.or(on_bike.then_some(Kind::Motorcycle));
        KIND.store(kind.map_or(0, |k| k as u8 + 1), Relaxed);
        SWITCH.store(kind == Some(Kind::Helicopter) || SWITCHED.contains(&model), Relaxed);
        JETSKI_NOW.store(JETSKIS.binary_search(&model).is_ok(), Relaxed);
        HULL.store(if KAYAKS.contains(&model) { 1 } else if AIRBOATS.contains(&model) { 2 } else if INFLATABLES.contains(&model) { 3 } else { 0 }, Relaxed);
        let heavy = HEAVY.binary_search(&model).is_ok();
        HEAVY_NOW.store(heavy, Relaxed);
        // The speed of the previous vehicle is discarded.
        SPEED_NOW.store(f32::NAN.to_bits(), Relaxed);
        *AIR_START.lock().unwrap_or_else(|e| e.into_inner()) =
            AirStart { waits: has_start(kind, model), pulled: None };
        *SPIN.lock().unwrap_or_else(|e| e.into_inner()) = Spin::NEW;
        let top = if api.has(MAX_SPEED) { f32::from_bits(api.ask(MAX_SPEED, &[a, b])[0] as u32) } else { f32::NAN };
        TOP.store(top.to_bits(), Relaxed);
        crate::pedals::gets_in(model, top);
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
    crate::behind::poll(api, vehicle, speed);
    let natives = crate::cost::Timed::start(crate::cost::Site::Natives);
    // x and y share the first cell.
    let y = f32::from_bits((api.ask(SPEED_VECTOR, &[a, b, 1])[0] >> 32) as u32);
    drop(natives);
    crate::wheels::poll(api, vehicle, fresh);
    crate::pedals::poll(api, vehicle);
    crate::cycle::poll(api, vehicle);
    let rolls = last.along.step(speed, y);
    if crate::abs::asked() {
        crate::abs::step(api, vehicle, if last.along.wrong { speed } else { y }, fresh);
    }
    crate::heat::poll(vehicle, speed, rolls != Rolls::Back);
    crate::paddle::poll(api, vehicle, if last.along.wrong { speed } else { y });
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
    let o = crate::settings::options();
    // Velocity along the axes of the world: east and north in the first cell, up in the second.
    let [flat, up] = if wheels == Some(false) || o.jolt > 0 { api.ask(SPEED_VECTOR, &[a, b, 0]) } else { [u64::MAX; 2] };
    // Stored before `GROUND`, as `air` evaluates both: a vehicle off its wheels must already have its upward speed.
    let rises = if wheels == Some(false) { f32::from_bits(up as u32) } else { f32::NAN };
    RISES.store(if rises.abs() < 300.0 { rises } else { f32::NAN }.to_bits(), Relaxed);
    GROUND.store(if wheels != Some(false) { 1 } else { 2 }, Relaxed);
    let ms = unsafe { GetTickCount64() };
    crate::jolts::drives(ms, [flat as u32, (flat >> 32) as u32].map(f32::from_bits), fresh);
    if spin_asked() {
        let [l2, r2] = crate::pad::for_triggers().1;
        // In reverse, the gas pedal is L2.
        let gas = if rolls == Rolls::Back { l2 } else { r2 };
        let (spins, caught) = SPIN.lock().unwrap_or_else(|e| e.into_inner()).step(ms, gas, y, crate::abs::fastest());
        SPINS.store(ms << 2 | u64::from(spins) | u64::from(caught) << 1, Relaxed);
    }
    crate::gauge::drives(api, vehicle, fresh, crate::telemetry::engine().is_some_and(|e| crate::pedals::electric(&e)));
    crate::sinks::poll(api, vehicle, ms);
    // The clicks on L2, the effect in the grips, and the light bar.
    let light = matches!(kind(), None | Some(Kind::Other)) && crate::settings::handbrake_light();
    let (clicks, lever) = (o.handbrake > 0 && kind() == Some(Kind::Other), matches!(kind(), None | Some(Kind::Other)) && crate::handbrake::wanted());
    if clicks || lever || light {
        static WAS: AtomicBool = AtomicBool::new(true);
        let on = says(crate::abs::HANDBRAKE) == Some(true);
        let was = WAS.swap(on, Relaxed);
        // Only while driving: a stationary car may have its handbrake on without the player applying it.
        if clicks && on && !was && speed > 1.5 {
            HAND_AT.store(ms, Relaxed);
        }
        if lever {
            crate::handbrake::poll(api, on, speed, ms, fresh);
        }
        if light {
            crate::handbrake::lights(on, speed, ms, fresh);
        }
    }
    HEALTH.store(ask(ENGINE_HEALTH).map_or(f32::NAN, |v| f32::from_bits(v as u32)).to_bits(), Relaxed);
    let world = || { let [flat, up] = api.ask(SPEED_VECTOR, &[a, b, 0]); [flat as u32, (flat >> 32) as u32, up as u32].map(f32::from_bits) };
    if kind() != Some(Kind::Helicopter) {
        HELI.store(0, Relaxed);
        crate::craft::poll(api, vehicle, fresh, None, world);
        if hull().2 { crate::float::poll(api, vehicle, fresh, world) } else { crate::float::leaves() }
        return;
    }
    static ON_GROUND: Mutex<Ground> = Mutex::new(Ground { which: [0; 2], told: false });
    let in_air = says(IN_AIR);
    let stands = ON_GROUND.lock().unwrap_or_else(|e| e.into_inner()).step(vehicle, came_in, in_air, wheels, speed);
    crate::craft::poll(api, vehicle, fresh, Some((stands, in_air == Some(false))), world);
    // With the option off, the state is tracked nevertheless, as the option can be switched on while the player is in
    // the helicopter.
    if crate::settings::options().plane_engine == 0 {
        HELI.store(0, Relaxed);
        return;
    }
    let heli = if stands { 1 } else { 2 };
    if heli != HELI.swap(heli, Relaxed) {
        // At most one entry per second, as the state may change rapidly.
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

    /// Take-off of a helicopter: R2 on the ground, just after lift-off, higher up, and after a landing.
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

    /// A newly spawned helicopter, which the title reports as in the air.
    #[test]
    fn a_helicopter_not_flown_yet_stands_while_it_is_still() {
        let mut g = Ground { which: [0; 2], told: false };
        let (air, down) = (Some(true), Some(false));
        let mut run = |which: u64, steps: &[(Option<bool>, f32)]| steps.iter().map(|&(in_air, speed)| g.step([which, 1], false, in_air, Some(false), speed)).collect::<Vec<_>>();
        assert_eq!(run(1, &[(air, 0.9), (air, 0.2), (air, 0.9), (air, 1.4), (air, 3.5)]), [true, true, true, false, false], "its first take-off");
        assert_eq!(run(1, &[(air, 0.3), (air, 5.0), (air, 0.3)]), [true, false, false], "flown: a hover is one");
        assert_eq!(run(1, &[(down, 2.7), (down, 0.0), (air, 0.3)]), [true, true, false], "landed, and off again: as the title reports");
        assert_eq!(run(2, &[(down, 0.0), (air, 0.3)]), [true, false], "one that is told at once");
        assert_eq!(run(3, &[(air, 2.1), (air, 6.0), (air, 0.5)]), [false; 3], "got into in the air");
        assert_eq!(run(4, &[(None, 0.0), (None, 9.0), (None, 0.0)]), [true, false, false], "the native is not there");
        assert_eq!(run(5, &[(air, f32::NAN)]), [false]);
        // The mod is reloaded during a flight: hovering is not a take-off.
        assert!(!g.step([6, 1], true, air, Some(false), 0.3) && !g.step([6, 1], false, air, Some(false), 0.3));
        assert!(g.step([7, 1], false, air, Some(false), 0.3), "the next one");
    }

    /// A bicycle that accelerates to 30 km/h, becomes slower uphill, and stops.
    #[test]
    fn the_pedals_go_lighter_as_it_rolls() {
        let mut was = 0;
        let mut run = |speeds: &[f32]| speeds.iter().map(|&v| { was = steps(was, v); was }).collect::<Vec<_>>();
        assert_eq!(run(&[0.0, 1.9, 2.0, 1.5, 3.9, 4.1, 5.9, 6.0, 8.5]), [0, 0, 1, 1, 1, 2, 2, 3, 3]);
        assert_eq!(run(&[5.4, 5.2, 3.4, 3.2, 1.4, 1.2, 0.0]), [3, 2, 2, 1, 1, 0, 0]);
        assert_eq!(run(&[9.0, f32::NAN]), [3, 0], "not known: as it sets off");
    }

    #[test]
    fn a_refuel_scene_starts_only_on_leaving_the_vehicle() {
        assert!(just_out(1000, 1000) && just_out(1000, 3000), "at once, and up to two seconds after");
        assert!(!just_out(1000, 3001), "later: the gym's machines");
        assert!(!just_out(0, 500), "in the car, or never seen getting out");
    }

    /// The fuel flows from the moment at which the title's sound begins until R2 is released or the pump stops, and the valve
    /// closes once, as the pump stops with R2 held.
    #[test]
    fn the_fuel_flows_while_r2_is_held_until_the_tank_is_full() {
        const FRAME: u64 = 16;
        /// Runs `ms` milliseconds and returns whether the fuel flowed at the end, and how often the tank was filled.
        fn run(flow: &mut Flow, at: &mut u64, ms: u64, pull: u8, [pours, stops]: [bool; 2]) -> (bool, u32) {
            let (mut last, mut fills) = (false, 0);
            for _ in 0..ms / FRAME {
                *at += FRAME;
                let (flows, full) = flow.step(*at, pull, pours, stops);
                (last, fills) = (flows, fills + u32::from(full));
                assert!(!(flows && full));
            }
            (last, fills)
        }
        let [none, pours, both] = [[false; 2], [true, false], [true; 2]];
        let (mut flow, mut at) = (Flow::NEW, 1000);
        // R2 is free, then in the free travel of the lever, then pulled: the title's sound begins a moment later.
        assert_eq!(run(&mut flow, &mut at, 700, 0, none), (false, 0));
        assert_eq!(run(&mut flow, &mut at, 700, OPENS, none), (false, 0));
        assert_eq!(run(&mut flow, &mut at, 100, 255, none), (false, 0));
        assert_eq!(flow.step(at + FRAME, 255, true, false), (true, false), "in the same frame");
        assert_eq!(run(&mut flow, &mut at, 2000, 255, pours), (true, 0));
        // Released and pulled again; the sound may still be playing.
        assert_eq!(flow.step(at + FRAME, LETS_GO, true, false), (false, false));
        assert_eq!(run(&mut flow, &mut at, 500, 0, pours), (false, 0));
        assert_eq!(run(&mut flow, &mut at, 32, 60, pours), (true, 0));
        // The tank is full: once, and nothing flows any more in this scene.
        assert_eq!(flow.step(at + FRAME, 200, true, true), (false, true));
        assert_eq!(run(&mut flow, &mut at, 500, 200, both), (false, 0));
        assert_eq!(run(&mut flow, &mut at, 500, 0, pours), (false, 0));
        assert_eq!(run(&mut flow, &mut at, 500, 255, pours), (false, 0));
        assert!(flow.full);
        // The next scene. From now on the title's sounds are known, so that nothing flows without them.
        let mut flow = flow.again();
        assert_eq!(run(&mut flow, &mut at, 2000, 255, none), (false, 0));
        // The pump stops as the lever is released: the tank is not full, and the fuel flows again with the next pull.
        for pull in [0, 100] {
            assert_eq!(run(&mut flow, &mut at, 500, 255, pours), (true, 0));
            assert_eq!(run(&mut flow, &mut at, 300, pull, both), (false, 0));
            assert_eq!(run(&mut flow, &mut at, 300, pull, none), (false, 0));
        }
        assert_eq!(run(&mut flow, &mut at, 100, 255, pours), (true, 0));
        // Measured times (ms) of a tank that is filled: R2 is at its end 66 ms after the beginning of the pull, the first sound
        // begins 100 ms after it and lasts for 6900 ms, the second one begins 5000 ms after the first and lasts for 600 ms, and
        // R2 is released 590 ms after that.
        let mut flow = flow.again();
        let (mut flows, mut fills) = (vec![], vec![]);
        for ms in (0..8000).step_by(28) {
            let pull = if ms > 5690 { 0 } else { (255 * ms / 66).min(255) as u8 };
            let (is, full) = flow.step(at + ms, pull, (100..7000).contains(&ms), (5100..5700).contains(&ms));
            flows.extend(is.then_some(ms));
            fills.extend(full.then_some(ms));
        }
        assert_eq!((flows[0], flows[flows.len() - 1], &fills[..]), (112, 5096, &[5124][..]));
        assert_eq!(flows.len(), (5124 - 112) / 28);
        // The title's sounds cannot be read: R2 alone, after a delay.
        let mut flow = Flow::NEW;
        assert_eq!(run(&mut flow, &mut at, UNKNOWN_MS - FRAME, 255, none), (false, 0));
        assert_eq!(run(&mut flow, &mut at, 3 * FRAME, 255, none), (true, 0));
        assert_eq!(run(&mut flow, &mut at, FRAME, 0, none), (false, 0));
    }

    /// The lever gives way and then knocks once, at the same moment as the grips, whatever their latency.
    #[test]
    fn the_lever_and_the_grips_knock_together() {
        let is: Vec<_> = (0..200).map(closed).collect();
        let count = |of: Option<Nozzle>| is.iter().filter(|x| **x == of).count() as u64;
        assert_eq!((is[0], count(Some(Nozzle::GivesWay)), count(Some(Nozzle::Knocks)), is[199]), (Some(Nozzle::GivesWay), GIVES_MS, KNOCKS_MS, None));
        assert!(is.iter().rposition(|x| *x == Some(Nozzle::GivesWay)) < is.iter().position(|x| *x == Some(Nozzle::Knocks)));
        for output in [20.5f32, 34.0, 35.0, 52.0, 72.1] {
            let [lever, grips] = together(Some(output)).map(|ms| ms as f32);
            let apart = (lever + GIVES_MS as f32 + TRIGGER_MS) - (grips + output);
            assert!(apart.abs() < 1.0 && lever.min(grips) < 1.0, "{output}: {lever} {grips}");
        }
        assert_eq!(together(None), [0; 2]);
    }

    #[test]
    fn the_stations_menu_has_the_pedals_until_the_game_takes_them_again() {
        // The title's controls are known and decide. Arguments: `had`, `stands`, `gas_disabled`, `ignored`, `answers`.
        assert!(!menu_now(false, true, Some(1), false, false), "one look: not yet");
        assert!(menu_now(false, true, Some(2), false, false), "two looks disabled: the menu, no pull needed");
        assert!(!menu_now(true, true, Some(0), true, false), "enabled again: the menu is over, regardless of the pedals");
        assert!(!menu_now(true, false, Some(5), false, false), "moving");
        // The controls are not known (builds other than 1.0.2.1): the pedals decide.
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
                let now = c.step(health, 200, ms, rate, |_| 0);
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
        // No misfires without gas; and each of them is short.
        let mut c = Cough::default();
        assert!((1000..61_000).step_by(20).all(|ms| !c.step(0.1, 10, ms, 3, |_| 0)));
        let mut c = Cough::default();
        let on: Vec<u64> = (1000..61_000).step_by(10).filter(|&ms| c.step(0.1, 200, ms, 2, |_| 0)).collect();
        assert!(on.windows(2).filter(|w| w[1] - w[0] > 10).count() > 10 && on.len() < 61 * 100 / 3);
        // The pulse waits for the grips, which are later, and has the same length.
        let (mut c, mut told) = (Cough::default(), vec![]);
        let on: Vec<u64> = (1000..9000).step_by(10).filter(|&ms| c.step(0.05, 200, ms, 3, |worse| { told.push((ms, worse)); 60 })).collect();
        assert!(told.len() > 3 && told.iter().all(|(ms, worse)| !on.contains(&(ms + 50)) && on.contains(&(ms + 60)) && on.contains(&(ms + 200)) && !on.contains(&(ms + 210)) && *worse > 0.85), "{told:?}");
    }

    #[test]
    fn the_limit_buzzes_once_where_the_speed_levels_off() {
        let top = 55.2;
        // At full gas: no effect while the speed increases, one pulse when it levels off at 92%, and none after that.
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
        // Another pulse after the gas has been released and applied again; in the constant mode, the effect continues.
        assert!((20_000..21_000).step_by(50).all(|ms| !l.step(50.8, top, 100, ms, 1)), "off the gas");
        assert!((21_000..22_000).step_by(50).any(|ms| l.step(50.8, top, 255, ms, 1)), "back on: again");
        let constant: Vec<bool> = (22_000..30_000).step_by(50).map(|ms| l.step(50.8, top, 255, ms, 2)).collect();
        assert!(constant[100..].iter().all(|&b| b), "constant: all along");
        assert!(!l.step(50.8, top, 255, 30_000, 0));
        // No effect far below the top speed.
        let mut l = Limit::default();
        assert!((1000..20_000).step_by(50).all(|ms| !l.step(30.0, top, 255, ms, 2)));
    }

    #[test]
    fn a_flight_ends_in_one_landing() {
        // Upward speed not known: the wheels alone decide.
        let no = f32::NAN;
        let mut a = Air::NEW;
        assert_eq!(a.step(Some(true), no, 0), (false, None));
        assert_eq!(a.step(Some(false), no, 100), (false, None), "a moment off: not yet flying");
        assert_eq!(a.step(Some(false), no, 650), (true, None));
        assert_eq!(a.step(Some(true), no, 2100), (false, Some(2)), "down after 2 s: a landing, and a hard one");
        assert_eq!(a.step(Some(true), no, 2300), (false, Some(2)));
        assert_eq!(a.step(Some(true), no, 2330), (false, None), "only a moment");
        // A bump: off the ground for 100 ms, no landing.
        assert_eq!(a.step(Some(false), no, 3000), (false, None));
        assert_eq!(a.step(Some(true), no, 3100), (false, None));
        // The player leaves the vehicle in the air: the state is reset.
        a.step(Some(false), no, 4000);
        assert_eq!(a.step(None, no, 5000), (false, None));
        assert_eq!(a.step(Some(true), no, 5100), (false, None));
    }

    /// The vehicle is in the air only while it falls. A single wheel off the ground (over rocks, on a kerb, or
    /// permanently) is no flight, regardless of the duration. Hitting the ground with something other than all wheels
    /// is a landing as well.
    #[test]
    fn it_flies_only_where_it_falls() {
        // `rises`: upward speed by the time since the first wheel left the ground (s); from `down` on, all wheels are
        // on the ground again. Returns when the vehicle was first and last in the air (ms), and the landings (time and
        // severity).
        let run = |fps: u64, down: f32, rises: &dyn Fn(f32) -> f32| {
            let (mut air, mut flew, mut landed) = (Air::NEW, Vec::new(), Vec::new());
            for ms in (1000..9000).step_by(1000 / fps as usize) {
                let t = (ms as f32 - 2000.0) / 1000.0;
                let ground = t < 0.0 || t >= down;
                let (flies, down) = air.step(Some(ground), if ground { f32::NAN } else { rises(t) }, ms);
                if flies {
                    flew.push(ms - 2000);
                }
                if let Some(hard) = down && landed.last().is_none_or(|l: &(u64, u8)| ms - 2000 - l.0 > 400) {
                    landed.push((ms - 2000, hard));
                }
            }
            (flew.first().copied(), flew.last().copied(), landed)
        };
        for fps in [25, 45, 60, 200] {
            // Over a ramp: upwards at `v`, downwards at the same speed. The first wheels leave the ground slightly
            // before the last ones.
            for (v, hard) in [(3.0, 0), (4.6, 1), (12.0, 2)] {
                let lasts = 2.0 * v / G + 0.1;
                let (first, last, landed) = run(fps, lasts, &|t| v - G * (t - 0.1).max(0.0));
                let what = format!("{fps} fps, {v} m/s: {first:?} {last:?} {landed:?}");
                assert!(first.is_some_and(|f| (500..=560).contains(&f)) && last.is_some_and(|l| l as f32 >= 1000.0 * lasts - 60.0), "{what}");
                assert!(landed.len() == 1 && landed[0].1 == hard && (landed[0].0 as f32 / 1000.0 - lasts).abs() < 0.05, "{what}");
            }
            // Rocks for 6 s, with one wheel or another in the air: the car moves up and down with the ground.
            assert_eq!(run(fps, 6.0, &|t| 1.1 * (t * 3.0).sin() + 0.4 * (t * 17.0).sin()), (None, None, vec![]), "{fps}");
            // Down a slope on three wheels; and stationary with one wheel on a kerb.
            assert_eq!(run(fps, 6.0, &|_| -4.0), (None, None, vec![]));
            assert_eq!(run(fps, 6.0, &|_| 0.0), (None, None, vec![]));
            // A wheel is lost, so not all wheels are ever on the ground again. A jump is still detected, and ends when
            // the car hits the ground.
            let (first, last, landed) = run(fps, 99.0, &|t| if (3.0..4.5).contains(&t) { 7.0 - G * (t - 3.0) } else { 0.0 });
            assert!(first.is_some_and(|f| (3400..3700).contains(&f)) && last.is_some_and(|l| l <= 4500), "{fps}: {first:?} {last:?} {landed:?}");
            assert!(landed.len() == 1 && landed[0].1 == 1 && (4450..4560).contains(&landed[0].0), "{fps}: {landed:?}");
            // On the roof: one landing, after which the car is no longer in the air and the pedals behave as usual.
            let (_, last, landed) = run(fps, 99.0, &|t| if t < 1.2 { 2.0 - G * t } else { 0.0 });
            assert!(last.is_some_and(|l| l <= 1200) && landed.len() == 1 && landed[0].1 == 2, "{fps}: {last:?} {landed:?}");
        }
    }

    /// Wheelspin while driving: a wheel is faster than the car for a time, followed by the knock when it regains grip.
    #[test]
    fn wheels_spin_on_the_way() {
        // `car`: gas, vehicle speed and speed of the fastest wheel by time (s), in frames of 40 ms. Returns the times
        // of the frames with wheelspin and of those with the knock.
        let run = |car: &dyn Fn(f32) -> (u8, f32, Option<f32>)| {
            let mut spin = Spin::NEW;
            let all: Vec<(f32, (bool, bool))> = (0..200).map(|i| i as f32 * 0.04).map(|t| { let (gas, v, wheel) = car(t); (t, spin.step(1000 + (t * 1000.0) as u64, gas, v, wheel)) }).collect();
            let of = |which: &dyn Fn(&(bool, bool)) -> bool| all.iter().filter(|a| which(&a.1)).map(|a| a.0).collect::<Vec<_>>();
            (of(&|s| s.0), of(&|s| s.1))
        };
        let rolls = |v: f32| Some(v * 1.02);
        // On gravel at 10 m/s: wheelspin for 0.6 s, then grip.
        let (spins, caught) = run(&|t| (255, 10.0, if (2.0..2.6).contains(&t) { Some(16.0) } else { rolls(10.0) }));
        assert!((spins[0] - 2.0).abs() < 0.05 && spins.len() == 15 && caught.len() == 3 && caught[0] >= 2.59, "{spins:?} {caught:?}");
        // Prolonged wheelspin: the effect lasts 1.5 s and does not return until the wheels have regained grip.
        let (spins, caught) = run(&|t| (255, 12.0, if (2.0..6.0).contains(&t) { Some(20.0) } else { rolls(12.0) }));
        assert!(spins.last().is_some_and(|&s| s < 3.51) && caught.len() == 3, "{spins:?} {caught:?}");
        // The gas is released: no knock.
        let (spins, caught) = run(&|t| (if t < 2.4 { 255 } else { 0 }, 10.0, if t >= 2.0 { Some(17.0) } else { rolls(10.0) }));
        assert!(!spins.is_empty() && caught.is_empty());
        // No effect: strong acceleration at high speed, with the two values one frame apart; in the air, without wheel
        // speeds; a value that never matched the speed of the vehicle.
        assert_eq!(run(&|t| (255, 10.0 + 6.0 * t, Some(10.0 + 6.0 * (t + 0.04)))), (vec![], vec![]));
        assert_eq!(run(&|_| (255, 20.0, None)), (vec![], vec![]));
        assert_eq!(run(&|_| (255, 20.0, Some(90.0))), (vec![], vec![]));
        // No effect either while braking or rolling without gas.
        assert_eq!(run(&|t| (0, 10.0, if t > 2.0 { Some(18.0) } else { rolls(10.0) })), (vec![], vec![]));
    }

    #[test]
    fn heavy_ones_are_known_and_sorted() {
        assert!(HEAVY.is_sorted());
        // The hauler (group Trucks) and the coach (group Bus) are heavy, an ambulance is not.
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
        // A BMX, an ambulance, and an id without a vehicle.
        assert_eq!([0x70D5_4E4D_4361_6BCB, 0x3B06_70BE_A710_2573, 1].map(of_model), [Some(Kind::Bicycle), Some(Kind::Other), None]);
        assert_eq!(of_model(MOTORCYCLES[0]), Some(Kind::Motorcycle));
        assert_eq!(of_model(BOATS[0]), Some(Kind::Boat));
        assert!(KAYAKS.iter().chain(&AIRBOATS).chain(&INFLATABLES).all(|id| BOATS.contains(id)));
        assert!(JETSKIS.is_sorted() && JETSKIS.iter().all(|&id| BOATS.contains(&id) && of_model(id) == Some(Kind::Motorcycle)), "jet skis ride as motorcycles");
        // The Dodo and a Maverick.
        assert_eq!([0xAFBE_2516_20DA_F34D, 0x7261_F9EA_A39B_720E].map(of_model), [Some(Kind::Plane), Some(Kind::Helicopter)]);
        // The Lazer and the Cargobob are listed in the group Military of the model list.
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
        // A switch: the start is over soon after R2 has passed its click, regardless of the position of R2.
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
        // After the value has been correct for a vehicle moving forward, a spin is accepted, also in the next car.
        assert_eq!([spun.step(15.0, 14.9), spun.step(9.3, 0.1), spun.step(8.9, -4.8), spun.step(3.0, 2.9)], [Rolls::Forward, Rolls::Back, Rolls::Back, Rolls::Forward]);
        let mut next = spun.another();
        assert_eq!([next.step(9.0, -8.9), next.step(9.0, 8.9), next.step(9.0, -8.9)], [Rolls::Unknown, Rolls::Forward, Rolls::Back]);
    }
}
