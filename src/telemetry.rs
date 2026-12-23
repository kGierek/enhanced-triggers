//! The engine's own numbers, as the title's components hold them: the
//! revolutions, the redline and the gear. The chain is Kerosene's (MIT; see
//! THIRD-PARTY.txt) for build 1.0.2.1, as YFTX04's YF04 fork (GPL-3.0) put it
//! in this mod: its component lookups, their bytes checked here before anything
//! is called, and their offsets.
//!
//! Only reads, from the title's vehicle part on its thread, and every number is
//! checked before it is believed.
//!
//! The revolutions make the rev limiter's buzz ([`at_limiter`]).

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering::Relaxed};

use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// The title's component lookups, and the entity's own: the same accessor.
pub(crate) const CHECK: usize = 0x0575_280;
const ENGINE: usize = 0x505_72A0;
const GEARBOX: usize = 0x505_6860;
/// What each of them starts with.
pub(crate) const ACCESSOR: [u8; 16] = [0x89, 0xC8, 0x25, 0, 0, 0x3E, 0, 0x3D, 0, 0, 4, 0, 0x75, 0x3A, 0x81, 0xE1];
/// Radians a second to revolutions a minute.
const RPM_PER_RAD: f32 = 9.549_296_586;

/// The engine, where its numbers are read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Engine {
    pub rpm: f32,
    pub redline: f32,
    pub idle: f32,
    /// -1 reversing, 1 and up forwards.
    pub gear: i32,
    /// The last one forwards.
    pub top: i32,
    /// It is on, by the title's own flag: an electric one stands still, too.
    pub on: bool,
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static KNOWN: AtomicBool = AtomicBool::new(false);
static RPM: AtomicU32 = AtomicU32::new(0);
static REDLINE: AtomicU32 = AtomicU32::new(0);
static IDLE: AtomicU32 = AtomicU32::new(0);
static GEAR: AtomicI32 = AtomicI32::new(0);
static TOP: AtomicI32 = AtomicI32::new(0);
static ON: AtomicBool = AtomicBool::new(false);
/// The entity whose numbers were last logged (0: none).
static LAST_ECS: AtomicU32 = AtomicU32::new(0);
/// Reads that failed in a row: a moment's miss is no news.
static FAILS: AtomicU32 = AtomicU32::new(0);
/// Said once, for the log.
static TOLD: AtomicBool = AtomicBool::new(false);
/// How long a resolved vehicle chain is reused before it is checked again.
const CHAIN_MS: u64 = 1_000;

/// The resolved pointers for the vehicle in use: the component lookups and
/// the engine's redline/idle change rarely, so they are re-resolved once a
/// second (or at once when the vehicle changes) instead of every frame.
struct Chain {
    vehicle: usize,
    /// The engine's component, for [`Engine::on`].
    drive: usize,
    engine: usize,
    redline: f32,
    gearbox: Option<GearBox>,
    at: u64,
}

/// The gearbox fields that do not change with each gear: its block, the
/// number of gears, the first forward slot and the reverse slot. The current
/// slot at `+0xC4` is read every frame for the gear-change feedback.
#[derive(Clone, Copy)]
struct GearBox {
    box0: usize,
    count: i32,
    first: i32,
    reverse: i32,
}

impl GearBox {
    fn read(box0: usize) -> Option<Self> {
        let count = read::<i32>(box0 + 0xD4)?;
        let first = read::<i32>(box0 + 0xE8)?;
        let reverse = read::<i32>(box0 + 0xE4)?;
        if !(1..=16).contains(&count) || first < 0 || first >= count || reverse < -1 || reverse >= first {
            return None;
        }
        Some(Self { box0, count, first, reverse })
    }

    fn current(&self) -> Option<i32> {
        let now = read::<i32>(self.box0 + 0xC4)?;
        (0..self.count).contains(&now).then(|| if now == self.reverse { -1 } else { now - self.first + 1 })
    }

    fn top(&self) -> i32 {
        self.count - self.first
    }
}

static CHAIN: Mutex<Option<Chain>> = Mutex::new(None);

/// The engine's numbers now, where they are read.
pub(crate) fn engine() -> Option<Engine> {
    KNOWN.load(Relaxed).then(|| Engine {
        rpm: f32::from_bits(RPM.load(Relaxed)),
        redline: f32::from_bits(REDLINE.load(Relaxed)),
        idle: f32::from_bits(IDLE.load(Relaxed)),
        gear: GEAR.load(Relaxed),
        top: TOP.load(Relaxed),
        on: ON.load(Relaxed),
    })
}

/// Checks the title's own bytes, once: without them nothing here is called.
/// The vehicle check is shorter than the two lookups: that is how far
/// Kerosene compares it.
pub(crate) fn install(base: usize) -> bool {
    let held = read::<[u8; 13]>(base + CHECK).is_some_and(|b| b.as_slice() == &ACCESSOR[..13])
        && [ENGINE, GEARBOX].iter().all(|&rva| read::<[u8; 16]>(base + rva) == Some(ACCESSOR));
    if held {
        BASE.store(base, Relaxed);
    }
    held
}

fn say(why: &str) {
    if !TOLD.swap(true, Relaxed) {
        tracing::info!("engine: {why}; the triggers go by its speed");
    }
}

/// A vehicle that cannot be read: tried again next frame, said once it stays so.
fn fail(why: &str) {
    KNOWN.store(false, Relaxed);
    LAST_ECS.store(0, Relaxed);
    if FAILS.fetch_add(1, Relaxed) + 1 >= 20 {
        say(why);
    }
}

/// A vehicle's engine, from its own entity: `vehicle` is the title's pointer.
/// The component chain is re-resolved once a second or when the vehicle
/// changes; every frame only the engine's revolutions are read.
pub(crate) fn poll(vehicle: usize) {
    let base = BASE.load(Relaxed);
    if base == 0 {
        return;
    }
    let now = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    // A vehicle that could not be read is tried again once a second, not every frame.
    static FAILED: Mutex<(usize, u64)> = Mutex::new((0, 0));
    {
        let failed = FAILED.lock().unwrap_or_else(|e| e.into_inner());
        if failed.0 == vehicle && now.saturating_sub(failed.1) < CHAIN_MS {
            // Not another vehicle's numbers meanwhile.
            KNOWN.store(false, Relaxed);
            return;
        }
    }
    let note = |why: &str| {
        *FAILED.lock().unwrap_or_else(|e| e.into_inner()) = (vehicle, now);
        fail(why);
    };
    let mut slot = CHAIN.lock().unwrap_or_else(|e| e.into_inner());
    let stale = slot
        .as_ref()
        .is_none_or(|c| c.vehicle != vehicle || now.wrapping_sub(c.at) >= CHAIN_MS);
    if stale {
        let Some(ecs) = read::<u32>(vehicle + 0x9C).filter(|&e| e != 0) else {
            drop(slot);
            note("no entity");
            return;
        };
        // The title's own check: a handle of another kind is no vehicle.
        if component(base, CHECK, ecs) != 0 {
            drop(slot);
            note("no vehicle in it");
            return;
        }
        let (drive, trans) = (component(base, ENGINE, ecs), component(base, GEARBOX, ecs));
        if !valid(drive) {
            drop(slot);
            note("no engine");
            return;
        }
        // The engine's component holds the engine itself at +0xF0; its numbers are there.
        let Some(engine) = read::<usize>(drive + 0xF0).filter(|&p| valid(p)) else {
            drop(slot);
            note("no engine in it");
            return;
        };
        // The gearbox may not be read (a layout of its own): the revolutions still are,
        // but the rev limiter then stays quiet, as the gear might be the top one.
        let gears = valid(trans).then_some(trans + 0x10);
        let air = matches!(crate::ride::kind(), Some(crate::ride::Kind::Plane | crate::ride::Kind::Helicopter));
        let Some((rpm, redline, idle, gear, top)) = read_engine(engine, gears, air) else {
            drop(slot);
            tell_raw(ecs, engine);
            note("its numbers are not read here");
            return;
        };
        RPM.store(rpm.to_bits(), Relaxed);
        REDLINE.store(redline.to_bits(), Relaxed);
        IDLE.store(idle.to_bits(), Relaxed);
        (GEAR.store(gear, Relaxed), TOP.store(top, Relaxed));
        let gearbox = gears.and_then(GearBox::read);
        *slot = Some(Chain { vehicle, drive, engine, redline, gearbox, at: now });
        if LAST_ECS.swap(ecs, Relaxed) != ecs {
            let on = if is_on(drive) { "on" } else { "off" };
            if top > 0 {
                tracing::info!("engine: {rpm:.0} rpm of {redline:.0}, idle {idle:.0}, gear {gear} of {top}, {on}");
            } else {
                tracing::info!("engine: {rpm:.0} rpm of {redline:.0}, idle {idle:.0}, {on}");
            }
        }
    }
    let Some(chain) = slot.as_ref() else {
        drop(slot);
        note("no engine");
        return;
    };
    let engine = chain.engine;
    ON.store(is_on(chain.drive), Relaxed);
    let redline = chain.redline;
    let gearbox = chain.gearbox;
    let rpm = read::<f32>(engine + 0x34)
        .map(|v| v * RPM_PER_RAD)
        .filter(|r| (0.0..=redline.max(20_000.0) * 2.0).contains(r));
    match rpm {
        Some(rpm) => {
            RPM.store(rpm.to_bits(), Relaxed);
            REDLINE.store(redline.to_bits(), Relaxed);
            if let Some(gb) = gearbox
                && let Some(gear) = gb.current()
            {
                GEAR.store(gear, Relaxed);
            }
            KNOWN.store(true, Relaxed);
            FAILS.store(0, Relaxed);
        }
        None => {
            drop(slot);
            note("its numbers are not read here");
        }
    }
}

/// What GET_IS_VEHICLE_ENGINE_RUNNING answers by (VISE's vehicle-physics-controls-1.0.2.1.md).
fn is_on(drive: usize) -> bool {
    read::<u8>(drive + 0x10).is_some_and(|flags| flags & 4 != 0)
}

/// What stands where the engine's numbers should: once a vehicle, for the log.
fn tell_raw(ecs: u32, engine: usize) {
    static TOLD: Mutex<(u32, u32)> = Mutex::new((0, 0));
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if told.0 == ecs || told.1 >= 20 {
        return;
    }
    *told = (ecs, told.1 + 1);
    let raw = [0x34, 0x70, 0x74].map(|at| read::<f32>(engine + at).unwrap_or(f32::NAN));
    tracing::info!("engine: not believed: {raw:?} radians a second (now, redline, idle)");
}

/// Out of a vehicle: nothing of it carries over.
pub(crate) fn clear() {
    KNOWN.store(false, Relaxed);
    LAST_ECS.store(0, Relaxed);
    *CHAIN.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// (RPM, redline, idle, gear, top gear); the gearbox is optional, the engine
/// numbers are not. Every number that is read has to make sense; `air`: a rotor turns far
/// slower than a car's engine, a turbine faster.
fn read_engine(engine: usize, gears: Option<usize>, air: bool) -> Option<(f32, f32, f32, i32, i32)> {
    let rpm = read::<f32>(engine + 0x34)? * RPM_PER_RAD;
    let redline = read::<f32>(engine + 0x70)? * RPM_PER_RAD;
    let redlines = if air { 100.0..=100_000.0 } else { 1000.0..=25_000.0 };
    if !(0.0..=redlines.end() * 1.6).contains(&rpm) || !redlines.contains(&redline) {
        return None;
    }
    let idle = read::<f32>(engine + 0x74).map_or(f32::NAN, |v| v * RPM_PER_RAD);
    let idle = if (300.0..redline * 0.6).contains(&idle) { idle } else { 850.0f32.min(redline * 0.4) };
    let (gear, top) = gears.and_then(read_gears).unwrap_or((0, 0));
    Some((rpm, redline, idle, gear, top))
}

/// The current gear and the top one, where the gearbox has the car's layout.
fn read_gears(box0: usize) -> Option<(i32, i32)> {
    let gb = GearBox::read(box0)?;
    let gear = gb.current()?;
    Some((gear, gb.top()))
}

pub(crate) fn component(base: usize, rva: usize, ecs: u32) -> usize {
    // SAFETY: the title's own accessor, whose bytes install checked; a handle
    // of another kind is answered with 0 by it.
    unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(u32) -> usize>(base + rva)(ecs) }
}

pub(crate) fn valid(at: usize) -> bool {
    at >= 0x1_0000 && at < 0x8000_0000_0000 && at & 7 == 0
}

/// The title's own memory, read without a fault if it is not there.
pub(crate) fn read<T: Copy>(at: usize) -> Option<T> {
    if at < 0x1_0000 {
        return None;
    }
    let mut out = std::mem::MaybeUninit::<T>::uninit();
    let mut got = 0;
    // SAFETY: a buffer of T's own size, this process's memory.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const c_void, out.as_mut_ptr().cast(), size_of::<T>(), &mut got) };
    (ok != 0 && got == size_of::<T>()).then(|| unsafe { out.assume_init() })
}

/// The rev limiter: the engine held at its redline with the gas pedal pressed. From an in-game
/// log: wheelspin, a hill and top speed hold 97-100% of the redline for seconds, with 1-3% of
/// noise; an automatic gear change only reaches 95-98% momentarily. Therefore the effect starts
/// after 300 ms at 97% and ends below 94% or when the gas pedal is released.
#[derive(Default)]
struct Limiter {
    since: Option<u64>,
    on: bool,
}

impl Limiter {
    fn step(&mut self, ms: u64, share: Option<f32>, gas: bool) -> bool {
        match share {
            Some(share) if gas && share >= 0.94 => {
                if share >= 0.97 {
                    let since = *self.since.get_or_insert(ms);
                    self.on |= ms.saturating_sub(since) >= 300;
                } else if !self.on {
                    self.since = None;
                }
            }
            _ => *self = Limiter::default(),
        }
        self.on
    }
}

static LIMITER: Mutex<Limiter> = Mutex::new(Limiter { since: None, on: false });

/// (The engine is held at its redline, the gas is L2): `pulls` are L2's and R2's.
/// Reversing, L2 is the gas.
pub(crate) fn at_limiter(pulls: [u8; 2]) -> (bool, bool) {
    let engine = engine();
    let back = engine.is_some_and(|e| e.gear == -1);
    // In the top gear this is top speed, held for as long as the player drives: no vibration
    // there, to avoid a prolonged effect. Wheelspin and hills keep it. If the gear is not read
    // (layout of another gearbox), it could be the top gear: no vibration.
    let top = engine.is_some_and(|e| e.gear != -1 && !(e.top > 0 && (1..e.top).contains(&e.gear)));
    let gas = pulls[usize::from(!back)] >= 200 && !top;
    let share = engine.filter(|e| e.redline > 0.0).map(|e| e.rpm / e.redline);
    let mut limiter = LIMITER.lock().unwrap_or_else(|e| e.into_inner());
    // Taken under the lock: several threads ask, and an older time must not come later.
    let ms = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    let was = limiter.on;
    let on = limiter.step(ms, share, gas);
    if on != was {
        static SAID: AtomicU32 = AtomicU32::new(0);
        if SAID.fetch_add(1, Relaxed) < 200 {
            let e = engine.unwrap_or(Engine { rpm: 0.0, redline: 0.0, idle: 0.0, gear: 0, top: 0, on: false });
            tracing::info!("engine: {} the rev limiter, {:.0} rpm of {:.0}, gear {}", if on { "at" } else { "off" }, e.rpm, e.redline, e.gear);
        }
    }
    (on, back)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values from an in-game log: 97% held starts it after 300 ms, the peak of a gear change
    /// does not, noise above 94% keeps it, below 94% or releasing the gas pedal ends it.
    #[test]
    fn the_limiter_is_held_not_touched() {
        let mut l = Limiter::default();
        let run = |l: &mut Limiter, at: u64, share: f32, gas: bool| l.step(at, Some(share), gas);
        // A gear change: 94, 98, 87.
        assert!(!run(&mut l, 0, 0.94, true) && !run(&mut l, 100, 0.98, true) && !run(&mut l, 200, 0.87, true));
        // Spinning wheels: 98-100% held.
        assert!(!run(&mut l, 1000, 0.98, true) && !run(&mut l, 1200, 0.99, true) && run(&mut l, 1300, 1.0, true));
        assert!(run(&mut l, 1400, 0.95, true), "noise keeps it");
        assert!(!run(&mut l, 1500, 0.93, true), "under 94% it ends");
        assert!(!run(&mut l, 1600, 0.98, true) && run(&mut l, 1900, 0.99, true));
        assert!(!run(&mut l, 2000, 0.99, false), "the gas let go");
        assert!(!l.step(2100, None, true), "nothing read");
        // Between 94% and 97% it does not begin.
        let mut m = Limiter::default();
        assert!(!run(&mut m, 0, 0.96, true) && !run(&mut m, 500, 0.96, true));
    }

    #[test]
    fn the_accessors_bytes_are_the_ones_checked() {
        // The vehicle check compares the first 13; the two lookups all 16.
        assert_eq!(ACCESSOR[..13], [0x89, 0xC8, 0x25, 0, 0, 0x3E, 0, 0x3D, 0, 0, 4, 0, 0x75]);
        assert_eq!(ACCESSOR[13..], [0x3A, 0x81, 0xE1]);
    }

    #[test]
    fn nothing_is_believed_where_it_cannot_be() {
        assert!(!valid(0) && !valid(0xFFFF) && !valid(0x1_0004));
        assert!(valid(0x1_0000) && valid(0x1_0008) && valid(0x7FFF_FFFF_FFF8));
        assert!(read::<u32>(0).is_none() && read::<u32>(usize::MAX - 8).is_none());
    }

    /// The fields read where Kerosene finds them: radians a second made rpm,
    /// the gear counted from the first forward one, reverse as -1.
    #[test]
    fn the_engine_fields_are_read_where_they_lie() {
        let engine = vec![0u64; 32];
        let gears = vec![0u64; 64];
        let e = engine.as_ptr() as *mut u8;
        let b = gears.as_ptr() as *mut u8;
        // SAFETY: plain writes into the buffers above, at aligned offsets inside them.
        unsafe {
            (e.add(0x34) as *mut f32).write(5000.0 / RPM_PER_RAD);
            (e.add(0x70) as *mut f32).write(7000.0 / RPM_PER_RAD);
            (e.add(0x74) as *mut f32).write(800.0 / RPM_PER_RAD);
            (b.add(0xD4) as *mut i32).write(6);
            (b.add(0xE8) as *mut i32).write(0);
            (b.add(0xE4) as *mut i32).write(-1);
            (b.add(0xC4) as *mut i32).write(2);
        }
        let (rpm, redline, idle, gear, top) = read_engine(engine.as_ptr() as usize, Some(gears.as_ptr() as usize), false).unwrap();
        assert!((rpm - 5000.0).abs() < 0.1 && (redline - 7000.0).abs() < 0.1 && (idle - 800.0).abs() < 0.1);
        assert_eq!((gear, top), (3, 6));
        // Reverse is the reversing gear, whatever its index; no reverse lets a
        // slot zero be first.
        // SAFETY: as above.
        unsafe {
            (b.add(0xE4) as *mut i32).write(0);
            (b.add(0xE8) as *mut i32).write(1);
            (b.add(0xC4) as *mut i32).write(0);
        }
        let (_, _, _, gear, top) = read_engine(engine.as_ptr() as usize, Some(gears.as_ptr() as usize), false).unwrap();
        assert_eq!((gear, top), (-1, 5));
        // Without the car's gearbox (a motorcycle, or a gear out of the box)
        // the engine's own numbers are still read.
        // SAFETY: as above.
        unsafe { (b.add(0xC4) as *mut i32).write(6) };
        let (rpm, _, _, gear, top) = read_engine(engine.as_ptr() as usize, Some(gears.as_ptr() as usize), false).unwrap();
        assert!((rpm - 5000.0).abs() < 0.1 && (gear, top) == (0, 0));
        let (rpm, _, _, gear, top) = read_engine(engine.as_ptr() as usize, None, false).unwrap();
        assert!((rpm - 5000.0).abs() < 0.1 && (gear, top) == (0, 0));
        // An impossible speed is still no reading.
        // SAFETY: as above.
        unsafe { (e.add(0x34) as *mut f32).write(-1.0) };
        assert!(read_engine(engine.as_ptr() as usize, None, false).is_none());
    }
}
