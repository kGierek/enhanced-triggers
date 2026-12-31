//! The engine's values as held by the title's components: revolutions, redline and gear. The chain of pointers is that
//! of Kerosene (MIT; see THIRD-PARTY.txt) for build 1.0.2.1, as ported to this mod by YFTX04 in the YF04 fork
//! (GPL-3.0): its component lookups, whose bytes are checked here before anything is called, and its offsets.
//!
//! This module only reads, on the title's thread as part of its vehicle update, and checks each value for plausibility.
//!
//! The revolutions control the beats of the engine at high revs (revs.rs).

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering::Relaxed};

use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// The title's component lookups, both with the same code. They return 0 for anything that is not a vehicle.
const ENGINE: usize = 0x505_72A0;
const GEARBOX: usize = 0x505_6860;
/// The first bytes of each lookup, and where the instructions in them end.
const ACCESSOR: [u8; 16] = [0x89, 0xC8, 0x25, 0, 0, 0x3E, 0, 0x3D, 0, 0, 4, 0, 0x75, 0x3A, 0x81, 0xE1];
const ENDS: [usize; 4] = [2, 7, 12, 14];
/// Conversion from radians per second to revolutions per minute.
const RPM_PER_RAD: f32 = 9.549_296_586;

/// The engine's values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Engine {
    pub rpm: f32,
    pub redline: f32,
    pub idle: f32,
    /// -1: reverse; from 1 on: forward gears; 0: none of them, or not known.
    pub gear: i32,
    /// The highest forward gear; 0: not known.
    pub top: i32,
    /// Whether the engine is on, from the title's own flag. The revolutions do not show it: an electric motor that is
    /// on may stand still.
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
/// The entity whose values were logged last (0: none).
static LAST_ECS: AtomicU32 = AtomicU32::new(0);
/// Number of failed reads in a row. Single ones are not reported.
static FAILS: AtomicU32 = AtomicU32::new(0);
/// Whether the failure has been reported in the log, which is done only once.
static TOLD: AtomicBool = AtomicBool::new(false);
/// How long the resolved pointers of a vehicle are used before they are resolved again (ms).
const CHAIN_MS: u64 = 1_000;

/// The resolved pointers for the current vehicle. The components, the redline and the idle speed rarely change, so they
/// are read again once a second, or immediately if the vehicle changes, instead of in every frame.
struct Chain {
    vehicle: usize,
    /// The component that contains the engine, for [`Engine::on`].
    drive: usize,
    engine: usize,
    redline: f32,
    gearbox: Option<GearBox>,
    at: u64,
}

/// The fields of the gearbox that do not depend on the current gear: its address, the number of gears, the first
/// forward slot and the reverse slot. The current slot at `+0xC4` is read in every frame, for the feedback of gear
/// changes.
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

/// The engine's current values. None: not known.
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

/// Whether one of the title's lookups of this kind is at `at`, hooked by a layer or not.
pub(crate) fn looks_up(at: usize) -> bool {
    crate::loader::starts(at, &ACCESSOR, &ENDS)
}

/// Checks the title's code at both lookups. If it differs, nothing in this module is called.
pub(crate) fn install(base: usize) -> bool {
    let held = [ENGINE, GEARBOX].iter().all(|&rva| looks_up(base + rva));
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

/// Called when the values of a vehicle cannot be read. Reported from the 20th failure in a row on.
fn fail(why: &str) {
    KNOWN.store(false, Relaxed);
    LAST_ECS.store(0, Relaxed);
    if FAILS.fetch_add(1, Relaxed) + 1 >= 20 {
        say(why);
    }
}

/// The engine and the gearbox (0: none) of a vehicle, from the title's own lookups. None: it has no engine, or is not a
/// vehicle.
///
/// The lookup for retractable wheels (0x575280) is not suitable for excluding what is not a vehicle: it finds something
/// in every plane that has them, so those planes would have no engine.
fn parts(look: impl Fn(usize) -> usize) -> Option<(usize, usize)> {
    let drive = look(ENGINE);
    valid(drive).then(|| (drive, look(GEARBOX)))
}

/// Reads the engine of `vehicle`, the address of the title's entity. The pointers are resolved once a second or when
/// the vehicle changes; in every frame only the revolutions, the gear and whether the engine is on are read.
pub(crate) fn poll(vehicle: usize) {
    let base = BASE.load(Relaxed);
    if base == 0 {
        return;
    }
    let now = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    // A vehicle whose values could not be read is tried again after [`CHAIN_MS`], not in every frame.
    static FAILED: Mutex<(usize, u64)> = Mutex::new((0, 0));
    {
        let failed = FAILED.lock().unwrap_or_else(|e| e.into_inner());
        if failed.0 == vehicle && now.saturating_sub(failed.1) < CHAIN_MS {
            // The values of the previous vehicle are no longer valid.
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
        let Some((drive, trans)) = parts(|rva| component(base, rva, ecs)) else {
            drop(slot);
            note("no engine");
            return;
        };
        // The component points to the engine itself at +0xF0, which contains the values.
        let Some(engine) = read::<usize>(drive + 0xF0).filter(|&p| valid(p)) else {
            drop(slot);
            note("no engine in it");
            return;
        };
        // A gearbox with another layout cannot be read. The revolutions are used nevertheless, but the rev limiter has
        // no effect then, as the current gear could be the top gear.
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
    crate::nitrous::frame(read(chain.drive + crate::nitrous::FIELDS));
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

/// The flag that GET_IS_VEHICLE_ENGINE_RUNNING returns (VISE's vehicle-physics-controls-1.0.2.1.md).
fn is_on(drive: usize) -> bool {
    read::<u8>(drive + 0x10).is_some_and(|flags| flags & 4 != 0)
}

/// For the log, once per vehicle: the values that were read if they are not plausible.
fn tell_raw(ecs: u32, engine: usize) {
    static TOLD: Mutex<(u32, u32)> = Mutex::new((0, 0));
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if told.0 == ecs || told.1 >= 20 {
        return;
    }
    *told = (ecs, told.1 + 1);
    let raw = [0x34, 0x70, 0x74].map(|at| read::<f32>(engine + at).unwrap_or(f32::NAN));
    tracing::info!("engine: implausible values are ignored: {raw:?} rad/s (now, redline, idle)");
}

/// Discards all values: the player is not driving.
pub(crate) fn clear() {
    crate::nitrous::clear();
    KNOWN.store(false, Relaxed);
    LAST_ECS.store(0, Relaxed);
    *CHAIN.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Reads revolutions, redline, idle speed (rpm), gear and top gear. The gearbox is optional. None: one of the engine's
/// values is not plausible. `air`: an aircraft, with a wider range of values, as a rotor turns far more slowly than a
/// car's engine and a turbine faster.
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

/// The current gear and the top gear, if the gearbox has the layout of a car's.
fn read_gears(box0: usize) -> Option<(i32, i32)> {
    let gb = GearBox::read(box0)?;
    let gear = gb.current()?;
    Some((gear, gb.top()))
}

pub(crate) fn component(base: usize, rva: usize, ecs: u32) -> usize {
    // SAFETY: the title's own function, whose bytes [`install`] has checked; it returns 0 for a handle of another kind.
    unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(u32) -> usize>(base + rva)(ecs) }
}

pub(crate) fn valid(at: usize) -> bool {
    at >= 0x1_0000 && at < 0x8000_0000_0000 && at & 7 == 0
}

/// Reads the title's memory. None: not readable.
pub(crate) fn read<T: Copy>(at: usize) -> Option<T> {
    if at < 0x1_0000 {
        return None;
    }
    let mut out = std::mem::MaybeUninit::<T>::uninit();
    let mut got = 0;
    // SAFETY: a buffer of the size of T, and this process's own memory.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const c_void, out.as_mut_ptr().cast(), size_of::<T>(), &mut got) };
    (ok != 0 && got == size_of::<T>()).then(|| unsafe { out.assume_init() })
}

/// The engine speed, the throttle and the gear for revs.rs and roar.rs, and whether L2 is the throttle, as it is in
/// reverse. `pulls`: positions of L2 and R2. None: the engine speed is not known, or it is an electric motor, which has no
/// strokes.
pub(crate) fn turns(pulls: [u8; 2], bike: bool) -> (Option<crate::revs::Look>, bool) {
    engine().map_or((None, false), |e| look(&e, pulls, bike, crate::pedals::model(), crate::ride::speed()))
}

/// `model`: number of the vehicle's model; `goes`: its speed (m/s).
fn look(e: &Engine, pulls: [u8; 2], bike: bool, model: u64, goes: Option<f32>) -> (Option<crate::revs::Look>, bool) {
    let back = e.gear == -1;
    let look = (e.redline > 0.0 && !crate::pedals::electric(e)).then(|| crate::revs::Look {
        share: e.rpm / e.redline,
        pull: pulls[usize::from(!back)],
        gear: e.gear,
        gears: e.top,
        only: e.top == 1,
        top: e.top > 1 && e.gear == e.top,
        bike,
        goes: goes.unwrap_or(f32::NAN),
        // A tuned engine or gearbox changes its gears at other speeds.
        vehicle: model.rotate_left(24) ^ u64::from(e.redline.round() as u32) << 8 ^ e.top as u64,
    });
    (look, back)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The function that these bytes belong to masks the type out of the handle (0x3E0000); if it is not that of a
    /// vehicle (0x40000), it jumps to its end, where it returns 0.
    #[test]
    fn the_accessors_bytes_are_the_ones_checked() {
        assert_eq!(ACCESSOR, [0x89, 0xC8, 0x25, 0, 0, 0x3E, 0, 0x3D, 0, 0, 4, 0, 0x75, 0x3A, 0x81, 0xE1]);
    }

    /// The title's lookup for retractable wheels (0x575280) finds something in the Dodo, which must not exclude its
    /// engine.
    #[test]
    fn a_plane_that_folds_its_wheels_has_an_engine() {
        let asked = std::cell::RefCell::new(Vec::new());
        let title = |rva: usize| {
            asked.borrow_mut().push(rva);
            [(ENGINE, 0x1_0000), (GEARBOX, 0x2_0000)].iter().find(|a| a.0 == rva).map_or(0x3_0000, |a| a.1)
        };
        assert_eq!(parts(title), Some((0x1_0000, 0x2_0000)));
        assert_eq!(*asked.borrow(), [ENGINE, GEARBOX], "nothing else is asked");
        // Without a gearbox; and without an engine, or not a vehicle.
        assert_eq!(parts(|rva| if rva == ENGINE { 0x1_0000 } else { 0 }), Some((0x1_0000, 0)));
        assert_eq!(parts(|_| 0), None);
    }

    #[test]
    fn nothing_is_believed_where_it_cannot_be() {
        assert!(!valid(0) && !valid(0xFFFF) && !valid(0x1_0004));
        assert!(valid(0x1_0000) && valid(0x1_0008) && valid(0x7FFF_FFFF_FFF8));
        assert!(read::<u32>(0).is_none() && read::<u32>(usize::MAX - 8).is_none());
    }

    /// The fields are read at Kerosene's offsets: radians per second are converted to rpm; gears are counted from the
    /// first forward one, and reverse is -1.
    #[test]
    fn the_engine_fields_are_read_where_they_lie() {
        let engine = vec![0u64; 32];
        let gears = vec![0u64; 64];
        let e = engine.as_ptr() as *mut u8;
        let b = gears.as_ptr() as *mut u8;
        // SAFETY: writes to the buffers above, at aligned offsets within them.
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
        // The slot of the reverse gear results in -1, whatever its index; here it is slot 0, which above, without a
        // reverse gear, is the first forward one. SAFETY: as above.
        unsafe {
            (b.add(0xE4) as *mut i32).write(0);
            (b.add(0xE8) as *mut i32).write(1);
            (b.add(0xC4) as *mut i32).write(0);
        }
        let (_, _, _, gear, top) = read_engine(engine.as_ptr() as usize, Some(gears.as_ptr() as usize), false).unwrap();
        assert_eq!((gear, top), (-1, 5));
        // If the gearbox has another layout, as that of a motorcycle, or the gear is out of range, the engine's values
        // are still read. SAFETY: as above.
        unsafe { (b.add(0xC4) as *mut i32).write(6) };
        let (rpm, _, _, gear, top) = read_engine(engine.as_ptr() as usize, Some(gears.as_ptr() as usize), false).unwrap();
        assert!((rpm - 5000.0).abs() < 0.1 && (gear, top) == (0, 0));
        let (rpm, _, _, gear, top) = read_engine(engine.as_ptr() as usize, None, false).unwrap();
        assert!((rpm - 5000.0).abs() < 0.1 && (gear, top) == (0, 0));
        // Implausible revolutions: no values. SAFETY: as above.
        unsafe { (e.add(0x34) as *mut f32).write(-1.0) };
        assert!(read_engine(engine.as_ptr() as usize, None, false).is_none());
    }
}
