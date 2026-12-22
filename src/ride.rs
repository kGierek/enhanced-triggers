//! What the player rides, by the title's natives: a motorcycle, a bicycle or
//! something else, and whether it rolls forward.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ammo::PLAYER_PED_ID;
use crate::models::{BICYCLES, BOATS, DRONES, HEAVY, HELICOPTERS, MOTORCYCLES, PLANES, SWITCHED, VEHICLES};
use crate::telemetry;
use crate::vh::Api;

const VEHICLE_USING: u64 = 0xE5D1_5782_9F6B_52FE;
const ENTITY_MODEL: u64 = 0x6DEF_2C9A_2589_560C;
/// Read only for the log for now: whether they tell what their names say.
const IN_BURNOUT: u64 = 0x03F9_F3B7_C0AF_D657;
const ON_ALL_WHEELS: u64 = 0xD69A_B11F_F2A2_EE6A;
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
    /// Whether it is still to start, with R2 pressed this far.
    fn step(&mut self, at: u64, pull: u8, speed: f32) -> bool {
        if self.waits && pull >= 230 {
            self.pulled.get_or_insert(at);
        }
        // Over with the pull, or held for long; or it moves: it runs already.
        let over = self.pulled.is_some_and(|from| pull < 40 || at.wrapping_sub(from) >= 1500);
        self.waits &= !over && !(speed > 3.0);
        self.waits
    }
}

/// A switch starts it, and not a lever.
static SWITCH: AtomicBool = AtomicBool::new(false);
/// A heavy vehicle (a truck, a bus...), by its model.
static HEAVY_NOW: AtomicBool = AtomicBool::new(false);
/// The wheels spin where the car stands (IS_VEHICLE_IN_BURNOUT; seen right in his game).
static BURNOUT: AtomicBool = AtomicBool::new(false);

pub(crate) fn burnout() -> bool {
    BURNOUT.load(Relaxed)
}

/// How long a landing's jolt lasts, and how long a flight must have been for one.
const LANDING_MS: u64 = 160;
const FLIGHT_MS: u64 = 500;

/// The vehicle off the ground (IS_VEHICLE_ON_ALL_WHEELS false; right in his game: 2 s
/// over a ramp), and when it came down from a real flight.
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

/// A damaged engine coughs: a short dropout now and then while the gas is on, the
/// more often the worse it is (below half; his crash into a bus left 0.25).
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

/// Full gas and the speed rising no more, near the title's top speed: the engine at its
/// limit. On the flat his car levelled off at 91-93% of the top the title gives.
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

/// A fast one, by the top speed the title gives it: a sports motorcycle, a sports car.
/// His sedan said 55.2 m/s; these are above what it can do.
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
/// The rev limiter's bounce, for the modified R2 kick: at full gas, once the
/// engine has reached the chosen share of its redline, it watches for the
/// revolutions to drop and rise again (fuel cut, then back), and only then
/// kicks: a buzz whose frequency follows the bounce.
const LIMITER_GAS: u8 = 242;
const LIMITER_GAS_OFF: u8 = 204;
/// Samples at 30 Hz: a faster script loop only repeats the last result.
const LIMITER_SAMPLE_MS: u64 = 33;
/// A fall this far from the peak starts a cut, and a rise this far from the
/// trough completes it (shares of the redline). Low, so that a high gear's
/// small dip at the cut still counts.
const LIMITER_DROP: f32 = 0.006;
const LIMITER_RISE: f32 = 0.003;
/// A fall deeper than this is no limiter bounce: it left the limiter.
const LIMITER_MAX_DROP: f32 = 0.10;
const LIMITER_HZ_MIN: f32 = 5.0;
const LIMITER_HZ_MAX: f32 = 60.0;

#[derive(Default)]
struct RevBounce {
    seen_ms: u64,
    gas: bool,
    pct: f32,
    armed: bool,
    /// Falling from the peak (else climbing to it).
    down: bool,
    peak: f32,
    trough: f32,
    t_peak: u64,
    t_trough: u64,
    last_recover: Option<u64>,
    active: bool,
    hz: f32,
    logged: u32,
}

impl RevBounce {
    fn reset(&mut self) {
        (self.armed, self.down, self.active) = (false, false, false);
        (self.hz, self.peak, self.trough) = (0.0, 0.0, 0.0);
        self.last_recover = None;
    }

    fn output(&self) -> Option<u8> {
        (self.active && self.armed && self.hz > 0.0).then(|| self.hz.round().clamp(LIMITER_HZ_MIN, LIMITER_HZ_MAX) as u8)
    }

    /// At `ms`, the engine's (rpm, redline), R2 pulled this far and the chosen
    /// share of the redline (`pct`, 50 to 100): the kick's frequency, where on.
    fn step(&mut self, ms: u64, engine: Option<(f32, f32)>, pull: u8, pct: f32) -> Option<u8> {
        if self.seen_ms != 0 && ms.wrapping_sub(self.seen_ms) < LIMITER_SAMPLE_MS {
            return self.output();
        }
        self.seen_ms = ms;
        self.gas = pull >= if self.gas { LIMITER_GAS_OFF } else { LIMITER_GAS };
        let Some((rpm, redline)) = engine.filter(|&(r, line)| r.is_finite() && line.is_finite() && line >= 1000.0) else {
            self.reset();
            self.pct = pct;
            return None;
        };
        if !self.gas {
            self.reset();
            self.pct = pct;
            return None;
        }
        if (pct - self.pct).abs() > 0.01 {
            self.pct = pct;
            self.reset();
        }
        let thr = redline * pct / 100.0;
        let (drop, rise, most) = (redline * LIMITER_DROP, redline * LIMITER_RISE, redline * LIMITER_MAX_DROP);
        if !self.armed {
            if rpm >= thr {
                self.armed = true;
                self.down = false;
                self.peak = rpm;
                self.t_peak = ms;
                self.active = false;
                self.hz = 0.0;
                self.last_recover = None;
                if self.logged < 40 {
                    self.logged += 1;
                    tracing::info!("rev: watching from {rpm:.0} rpm (threshold {thr:.0})");
                }
            }
            return self.output();
        }
        if !self.down {
            if rpm > self.peak {
                self.peak = rpm;
                self.t_peak = ms;
            } else if self.peak - rpm >= drop {
                self.down = true;
                self.trough = rpm;
                self.t_trough = ms;
            }
        } else {
            if rpm < self.trough {
                self.trough = rpm;
                self.t_trough = ms;
            }
            if self.peak - self.trough > most {
                if self.logged < 40 {
                    self.logged += 1;
                    tracing::info!("rev: left the limiter (peak {:.0}, trough {:.0})", self.peak, self.trough);
                }
                self.reset();
                return None;
            }
            if rpm >= self.trough + rise {
                let period = match self.last_recover {
                    Some(last) if ms > last => (ms - last) as f32,
                    _ => (2 * self.t_trough.saturating_sub(self.t_peak)).max(1) as f32,
                };
                let f = (1000.0 / period).clamp(LIMITER_HZ_MIN, LIMITER_HZ_MAX);
                self.hz = if self.active && self.hz > 0.0 { self.hz + 0.5 * (f - self.hz) } else { f };
                self.active = true;
                self.last_recover = Some(ms);
                if self.logged < 40 {
                    self.logged += 1;
                    tracing::info!("rev: bounce {f:.1} Hz ({period:.0} ms; peak {:.0}, trough {:.0}; kick {:.1} Hz)", self.peak, self.trough, self.hz);
                }
                self.down = false;
                self.peak = rpm;
                self.t_peak = ms;
            }
        }
        self.output()
    }
}

static REV_BOUNCE: Mutex<RevBounce> = Mutex::new(RevBounce { seen_ms: 0, gas: false, pct: 0.0, armed: false, down: false, peak: 0.0, trough: 0.0, t_peak: 0, t_trough: 0, last_recover: None, active: false, hz: 0.0, logged: 0 });
/// Active in bit 0, its frequency in bits 8..15.
static LIMITER_OUT: AtomicU32 = AtomicU32::new(0);

/// The modified R2 kick's frequency now, where its rev-limiter bounce is on.
pub(crate) fn limiter_kick() -> Option<u8> {
    let v = LIMITER_OUT.load(Relaxed);
    (v & 1 != 0).then_some((v >> 8) as u8)
}

fn limiter_out(out: Option<u8>) {
    LIMITER_OUT.store(out.map_or(0, |hz| u32::from(hz) << 8 | 1), Relaxed);
}

/// How fast the speed drops (m/s², positive), a little smoothed.
static DECEL: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());

/// The speed's own drop, for a stop that is hard.
fn decel(speed: f32) {
    static LAST: Mutex<(u64, f32, f32)> = Mutex::new((0, f32::NAN, f32::NAN));
    let ms = unsafe { GetTickCount64() };
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.1.is_finite() && speed.is_finite() {
        let dt = ms.wrapping_sub(last.0) as f32 / 1000.0;
        if (0.004..=0.25).contains(&dt) {
            let drop = (last.1 - speed) / dt;
            last.2 = if last.2.is_finite() { last.2 + 0.35 * (drop - last.2) } else { drop };
        }
    } else {
        last.2 = f32::NAN;
    }
    *last = (ms, speed, last.2);
    DECEL.store(last.2.to_bits(), Relaxed);
}

/// A hard stop with L2 down: the speed drops far faster than rolling off does.
/// It comes on at 10 m/s² for cars and motorcycles, keeps on until below
/// 5 m/s², and only with L2 at the chosen share of its travel (default 90%,
/// 230 of 255). Easing off lets it go.
const BRAKE_ON: f32 = 10.0;
const BRAKE_OFF: f32 = 5.0;

#[derive(Default)]
pub(crate) struct Brake {
    /// It was hard, so it takes easing off to count again.
    hard: bool,
    peak: f32,
    was_kick: bool,
    logged: u32,
}

impl Brake {
    /// `decel`: how fast it slows (m/s², positive). Whether it buzzes now,
    /// with L2 at `pull`, needing at least `min_pull`, in a car or on `bike`
    /// (the same thresholds for both; `bike` only names it in the log).
    fn step(&mut self, pull: u8, decel: f32, speed: f32, min_pull: u8, bike: bool) -> bool {
        if pull >= min_pull && decel.is_finite() && decel > self.peak {
            self.peak = decel;
        }
        self.hard = decel.is_finite() && decel >= if self.hard { BRAKE_OFF } else { BRAKE_ON };
        let kick = self.hard && pull >= min_pull && speed >= 1.0;
        if kick && !self.was_kick && self.logged < 30 {
            self.logged += 1;
            tracing::info!("brake: kick on at {decel:.1} m/s² (speed {speed:.1}, {})", if bike { "motorcycle" } else { "car" });
        }
        if !self.hard && self.peak > 0.0 {
            if self.logged < 30 {
                self.logged += 1;
                tracing::info!("brake: peak {:.1} m/s² on {} before it eased off", self.peak, if bike { "motorcycle" } else { "car" });
            }
            self.peak = 0.0;
        }
        self.was_kick = kick;
        kick
    }
}

/// Whether the brake buzzes now, with L2 pressed this far.
pub(crate) fn brake(pull: u8, bike: bool) -> bool {
    static NOW: Mutex<Brake> = Mutex::new(Brake { hard: false, peak: 0.0, was_kick: false, logged: 0 });
    let (decel, speed) = [DECEL.load(Relaxed), SPEED_NOW.load(Relaxed)].map(f32::from_bits).into();
    NOW.lock().unwrap_or_else(|e| e.into_inner()).step(pull, decel, speed, crate::settings::brake_kick_pull(), bike)
}
static GROUND: AtomicU8 = AtomicU8::new(0);

/// (In the air, just landed), now.
pub(crate) fn air() -> (bool, bool) {
    let ground = match GROUND.load(Relaxed) { 1 => Some(true), 2 => Some(false), _ => None };
    AIR.lock().unwrap_or_else(|e| e.into_inner()).step(ground, unsafe { GetTickCount64() })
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
    AIR_START.lock().unwrap_or_else(|e| e.into_inner()).step(at, pull, f32::from_bits(SPEED_NOW.load(Relaxed)))
}

fn has_start(kind: Option<Kind>, model: u64) -> bool {
    matches!(kind, Some(Kind::Plane | Kind::Helicopter)) && !DRONES.contains(&model)
}

/// By the model's id. An id the list does not have proves nothing.
fn of_model(id: u64) -> Option<Kind> {
    let has = |list: &[u64]| list.binary_search(&id).is_ok();
    if has(&MOTORCYCLES) {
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

/// The speed along the vehicle, as long as it makes sense as that.
struct Along {
    /// It went forward once; it said what cannot be.
    works: bool,
    wrong: bool,
}

impl Along {
    /// `speed` is how fast it goes, `y` how fast forward (m/s).
    fn step(&mut self, speed: f32, y: f32) -> Rolls {
        if !self.wrong && speed > 8.0 && y.is_finite() && y < -0.5 * speed {
            // Nothing is ridden backwards like that: it is not along the vehicle.
            self.wrong = true;
            tracing::info!("vehicle: its direction cannot be read here");
        }
        self.works |= y > 2.0 && y > 0.7 * speed;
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

/// The car the player is in or just got out of, and when he got out and it was last
/// looked at.
struct Tank {
    car: [u64; 2],
    left_at: Option<u64>,
    /// When he got out of it (0: in it, or not seen).
    out_at: u64,
    read_at: u64,
}

static TANK: Mutex<Tank> = Mutex::new(Tank { car: [0; 2], left_at: None, out_at: 0, read_at: 0 });

/// The refuel scene takes him out of the car: it starts as he gets out (the same moment
/// in every log), never later. The gym's machines run the same tasks (163, 164) at their
/// weight prompt, a minute after parking: R2 buzzed there (his 21 Dec test).
const SCENE_STARTS_MS: u64 = 2000;

/// Whether a refuel scene can start now: he got out of the car just before.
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
/// bool (verified in ViceHook's table; it read pressed for his L2 at a stop, 0.1.112).
const NORMAL: u64 = 0xACD8_4A9C_13C3_6472;
const PRESSED: u64 = 0x6A8D_A5B5_0C5D_E432;
/// Controls: joaat of the lowercased INPUT_* name, as VODKA has them (INPUT_JUMP is
/// 0xD9D0E1C0 there): INPUT_VEH_ACCELERATE and INPUT_VEH_CAR_ACCELERATE, INPUT_VEH_BRAKE.
const GAS: [u32; 2] = [0x5B9F_D4E2, 0xB9F5_44B0];
const BRAKE: u32 = 0x6E1F_639B;

/// Standing in a vehicle, ten times a second: has a menu taken its pedals? The petrol
/// station's (repair or refuel) comes up in the car after cross is held at its prompt.
/// His 0.1.118 test: while it is up, the title disables the pedals' controls (their
/// frame's flags 0x0a -> 0x08, the enabled bit 0x02 gone, as DISABLE_CONTROL_ACTION does;
/// their mappings inactive too), three menus out of three, from the moment it opens to
/// the moment it closes, and nowhere else; the game ignored R2 there each time. So both
/// triggers let go while the gas is disabled (two looks), standing, and are back the
/// moment it is enabled again, without a pull. Where the controls cannot be read (not
/// build 1.0.2.1), a pedal the game ignores tells instead (0.1.117), until it answers.
/// (0.1.116 let go on cross held: not acceptable, his words; 0.1.112 asked natives that
/// never see a disabled control.)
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
        let [l2, r2] = crate::pad::for_triggers().2;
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

/// The player is at the pump: on foot by the car he just got out of, in the title's
/// scene for refuelling. The petrol itself only rises once it is over, back in the car.
pub(crate) fn refuelling() -> bool {
    let at = PUMP_AT.load(Relaxed);
    at != 0 && unsafe { GetTickCount64() }.wrapping_sub(at) < PUMP_MS
}

/// When the player was last seen in the refuelling scene.
static PUMP_AT: AtomicU64 = AtomicU64::new(0);
/// When the pump went out of his hand with R2 held: the tank is full.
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

/// The refuelling scene: since when, since when he stands at the pump (its menu, then
/// the pump in his hand), whether a choice was pressed (for the log), how long R2 was held, and
/// when it was last looked at.
struct Scene {
    since: Option<u64>,
    hand: Option<u64>,
    chosen: bool,
    held: u64,
    at: u64,
    lines: u32,
    /// Looks in a row without the pump in his hand, and without the scene: one is a frame
    /// between cameras, two are the end.
    misses: u8,
    away: u8,
    /// R2 squeezed as the pump left his hand (the first look without it).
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

/// "On foot" by the car (the title's own vehicle part rests through all of the scene, so
/// he counts as on foot from its start), ten times a second: is he in the title's scene
/// for refuelling, and where in it? Tasks 163 and 164 run through all of it, and were not
/// seen on getting out elsewhere (163 with 141 is an exercise in the gym). His words
/// (0.1.113): he holds cross at the station's prompt in the car; the station's menu
/// (repair or refuel) comes up while he still sits in it, refuel chosen with cross; he
/// gets out, and at the pump holds R2 while the petrol flows; the scene's camera takes
/// him back in. Sitting in the car in the scene: the triggers let go (`held_up`). Standing
/// with the usual camera: the pump is in his hand.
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
    // A scene goes on once started; a new one only as he gets out (`just_out`).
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
    let r2 = crate::pad::for_triggers().2[1] > 40;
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
    // The menu's choice (cross, his words), for the log: pressed after the scene began
    // (the prompt's cross is held before it).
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
        // The pump answers R2 as soon as he stands at it: waiting for the choice made it
        // come late (his 0.1.105-0.1.109 tests). The menu is in the car, above.
        PUMP_AT.store(ms, Relaxed);
        if r2 {
            scene.held += ms.wrapping_sub(scene.at).min(500);
        }
        scene.at = ms;
    } else if scene.misses >= 2 {
        hand_empty(&mut scene, ms);
    }
}

/// The pump is put back, if it was in his hand: the scene's camera is back as the tank is
/// full. Still squeezed after pumping, the nozzle shuts off with a knock.
fn hand_empty(scene: &mut Scene, ms: u64) {
    let Some(since) = scene.hand.take() else { return };
    PUMP_AT.store(0, Relaxed);
    let squeezed = std::mem::take(&mut scene.squeezed) || crate::pad::for_triggers().2[1] > 40;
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

/// The car the player is in, or the one he just got out of: ten times a second while he
/// is on foot by it, whether he refuels it (one with a tank, still there).
fn by_the_car(api: &Api, vehicle: [u64; 2]) {
    let ms = unsafe { GetTickCount64() };
    let mut tank = TANK.lock().unwrap_or_else(|e| e.into_inner());
    // A copy loaded while he is on foot (a hot reload at the pump) never saw him get out:
    // once, the title's last vehicle stands in for that. One that saw him in it needs not.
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
    // The scene may take long (its menu waits for him): the car is kept while it lasts,
    // as long as it is still seen.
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

/// From the script, each frame.
pub(crate) fn poll(api: &Api, driving: bool) {
    static LAST: Mutex<Last> =
        Mutex::new(Last { vehicle: [0; 2], along: Along { works: false, wrong: false }, rolls: Rolls::Unknown, lines: 0 });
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
        ROLLS.store(0, Relaxed);
        BURNOUT.store(false, Relaxed);
        GROUND.store(0, Relaxed);
        HEALTH.store(f32::NAN.to_bits(), Relaxed);
        TOP.store(f32::NAN.to_bits(), Relaxed);
        SPEED_NOW.store(f32::NAN.to_bits(), Relaxed);
        decel(f32::NAN);
        telemetry::clear();
        limiter_out(None);
        REV_BOUNCE.lock().unwrap_or_else(|e| e.into_inner()).reset();
        ENGINE_ON.store(0, Relaxed);
        return;
    }
    let [a, b] = vehicle;
    let fresh = vehicle != last.vehicle;
    if fresh {
        last.vehicle = vehicle;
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
    decel(speed);
    // The engine's own numbers, through the title's components.
    match crate::title::vehicle_ptr() {
        Some(vehicle) => telemetry::poll(vehicle),
        None => telemetry::clear(),
    }
    // When chosen, the gear-change feedback uses our telemetry's gear.
    if crate::settings::options().telemetry_gear {
        let gear = telemetry::engine().map_or(-1, |e| e.gear);
        note_gear(gear);
    }
    // The rev limiter's bounce for the modified R2 kick.
    let r2 = crate::pad::for_triggers().2[1];
    let pct = crate::settings::rpm_kick_percent();
    let now_ms = unsafe { GetTickCount64() };
    let engine = telemetry::engine().map(|e| (e.rpm, e.redline));
    let limiter = REV_BOUNCE.lock().unwrap_or_else(|e| e.into_inner()).step(now_ms, engine, r2, pct);
    limiter_out(limiter);
    standing(api, fresh, speed, unsafe { GetTickCount64() });
    let natives = crate::cost::Timed::start(crate::cost::Site::Natives);
    // x and y share the first cell.
    let y = f32::from_bits((api.ask(SPEED_VECTOR, &[a, b, 1])[0] >> 32) as u32);
    drop(natives);
    let rolls = last.along.step(speed, y);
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
    BURNOUT.store(ask(IN_BURNOUT).is_some_and(|v| v & 0xFF != 0), Relaxed);
    GROUND.store(if ask(ON_ALL_WHEELS).is_none_or(|v| v & 0xFF != 0) { 1 } else { 2 }, Relaxed);
    HEALTH.store(ask(ENGINE_HEALTH).map_or(f32::NAN, |v| f32::from_bits(v as u32)).to_bits(), Relaxed);
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn the_rev_limiter_kick_needs_a_drop_and_a_rise() {
        let redline = 7000.0;
        // 30 Hz samples: 33 ms apart.
        let mut b = RevBounce::default();
        // Below the threshold, or climbing to it: nothing yet.
        assert_eq!(b.step(100, Some((6400.0, redline)), 255, 95.0), None);
        assert_eq!(b.step(133, Some((6700.0, redline)), 255, 95.0), None);
        assert_eq!(b.step(166, Some((6900.0, redline)), 255, 95.0), None);
        // A dip under the 0.6% (42 rpm) drop: nothing.
        assert_eq!(b.step(199, Some((6870.0, redline)), 255, 95.0), None);
        // A real fall (6900 to 6700: 200 rpm), then a rise under 0.3% (21 rpm), then enough (50).
        assert_eq!(b.step(232, Some((6700.0, redline)), 255, 95.0), None);
        assert_eq!(b.step(265, Some((6710.0, redline)), 255, 95.0), None);
        assert_eq!(b.step(298, Some((6750.0, redline)), 255, 95.0), Some(8), "first bounce: half a cycle (132 ms)");
        // Another bounce, 99 ms a cycle: the kick follows it (9 Hz).
        assert_eq!(b.step(331, Some((6950.0, redline)), 255, 95.0), Some(8));
        assert_eq!(b.step(364, Some((6750.0, redline)), 255, 95.0), Some(8));
        assert_eq!(b.step(397, Some((6800.0, redline)), 255, 95.0), Some(9));
        // Off the gas: off.
        assert_eq!(b.step(430, Some((6800.0, redline)), 100, 95.0), None);
        // A high gear's small dip still counts: 50 rpm down (over 42), 30 rpm up (over 21).
        let mut b = RevBounce::default();
        assert_eq!(b.step(100, Some((6800.0, redline)), 255, 95.0), None);
        assert_eq!(b.step(133, Some((6750.0, redline)), 255, 95.0), None);
        assert_eq!(b.step(166, Some((6780.0, redline)), 255, 95.0), Some(15));
        // A fall far deeper than a limiter bounce (over 10%): no kick.
        let mut b = RevBounce::default();
        assert_eq!(b.step(100, Some((6800.0, redline)), 255, 95.0), None);
        assert_eq!(b.step(133, Some((4000.0, redline)), 255, 95.0), None);
        assert_eq!(b.step(166, Some((6800.0, redline)), 255, 95.0), None);
        // Another threshold: 80% of 7000 is 5600; watching starts there.
        let mut b = RevBounce::default();
        assert_eq!(b.step(100, Some((5700.0, redline)), 255, 80.0), None);
        assert_eq!(b.step(133, Some((6000.0, redline)), 255, 80.0), None);
        assert_eq!(b.step(166, Some((5800.0, redline)), 255, 80.0), None);
        assert_eq!(b.step(199, Some((5900.0, redline)), 255, 80.0), Some(15));
        // A pause for letting go of the gas: gas must come back to full.
        let mut b = RevBounce::default();
        assert_eq!(b.step(100, Some((6800.0, redline)), 255, 95.0), None);
        assert_eq!(b.step(133, Some((6600.0, redline)), 255, 95.0), None);
        assert_eq!(b.step(166, Some((6700.0, redline)), 255, 95.0), Some(15));
        assert_eq!(b.step(199, Some((6900.0, redline)), 220, 95.0), Some(15), "still on at 220");
        assert_eq!(b.step(232, Some((6900.0, redline)), 200, 95.0), None, "off below 204");
        // Samples faster than 30 Hz are ignored until 33 ms have passed.
        let mut b = RevBounce::default();
        assert_eq!(b.step(100, Some((6800.0, redline)), 255, 95.0), None);
        assert_eq!(b.step(110, Some((4000.0, redline)), 255, 95.0), None, "ignored");
        assert_eq!(b.step(133, Some((6600.0, redline)), 255, 95.0), None, "the 30 Hz sample sees the fall");
        assert_eq!(b.step(143, Some((6800.0, redline)), 255, 95.0), None, "ignored");
        assert_eq!(b.step(166, Some((6800.0, redline)), 255, 95.0), Some(15), "and the next sees the rise");
    }

    #[test]
    fn a_hard_stop_buzzes_the_brake() {
        let mut b = Brake::default();
        // Rolling off: nothing.
        assert!(!b.step(0, 1.2, 20.0, 230, false));
        // Braking hard, L2 at 90% or more: it buzzes, and stays on while it is hard.
        assert!(b.step(230, 12.0, 20.0, 230, false));
        // Eased to 6 m/s²: still on (the gap), then off below 5.
        assert!(b.step(230, 6.0, 15.0, 230, false));
        assert!(!b.step(230, 4.0, 12.0, 230, false));
        // Back to 6 is still under the 10 it takes to start again.
        assert!(!b.step(230, 6.0, 10.0, 230, false));
        assert!(b.step(230, 11.0, 8.0, 230, false));
        // L2 travel: 90% (230) counts, one step less does not.
        let mut b = Brake::default();
        assert!(!b.step(229, 12.0, 20.0, 230, false));
        let mut b = Brake::default();
        assert!(b.step(230, 12.0, 20.0, 230, false));
        // A lower threshold lets it come on earlier in the travel.
        let mut b = Brake::default();
        assert!(b.step(128, 12.0, 20.0, 128, false), "50% of the travel");
        let mut b = Brake::default();
        assert!(!b.step(127, 12.0, 20.0, 128, false));
        // Without L2, or slow already: nothing.
        let mut b = Brake::default();
        assert!(!b.step(0, 12.0, 20.0, 230, false));
        let mut b = Brake::default();
        assert!(!b.step(255, 12.0, 0.5, 230, false));
        // Standing still at L2's end (no slowing): nothing.
        let mut b = Brake::default();
        assert!(!b.step(255, 0.0, 0.0, 230, false) && !b.step(255, 0.0, 0.0, 230, false));
        // A motorcycle uses the same 10 / 5 thresholds as a car.
        let mut b = Brake::default();
        assert!(!b.step(230, 9.5, 20.0, 230, true));
        let mut b = Brake::default();
        assert!(b.step(230, 10.0, 20.0, 230, true));
        assert!(b.step(230, 6.0, 15.0, 230, true));
        assert!(!b.step(230, 4.0, 10.0, 230, true));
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
        // The Dodo in his log, a Maverick.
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
        let run = |steps: &[(u64, u8, f32)]| {
            let mut a = AirStart { waits: true, pulled: None };
            steps.iter().map(|&(at, pull, speed)| a.step(at, pull, speed)).collect::<Vec<_>>()
        };
        assert_eq!(run(&[(0, 0, 0.0), (900, 120, 0.0), (1000, 20, 0.0), (2000, 255, 0.0), (2400, 200, 0.0), (2500, 10, 0.0), (3000, 255, 0.0)]), [true, true, true, true, true, false, false]);
        assert_eq!(run(&[(0, 255, f32::NAN), (1400, 255, 0.5), (1500, 255, 0.5)]), [true, true, false], "held");
        assert_eq!(run(&[(0, 0, 20.0), (10, 0, 0.0)]), [false; 2], "in the air");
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
        let mut a = Along { works: false, wrong: false };
        assert_eq!([a.step(0.0, 0.0), a.step(1.0, -1.0)], [Rolls::Unknown; 2], "the native may not answer");
        assert_eq!([a.step(9.0, 8.8), a.step(0.1, 0.1), a.step(1.5, -1.4), a.step(1.0, 0.9)], [Rolls::Forward, Rolls::Back, Rolls::Back, Rolls::Forward]);
        assert_eq!([a.step(12.0, -11.0), a.step(1.0, -1.0)], [Rolls::Unknown; 2], "not along the vehicle");
    }
}
