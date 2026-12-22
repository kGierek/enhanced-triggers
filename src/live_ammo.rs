//! The live magazine of the gun in hand, from the game's own ammo records
//! (build 1.0.2.1; the layout and the weapon pool are Kerosene's, MIT, see
//! THIRD-PARTY.txt and `research/ammo/NOTES.md`).
//!
//! The ammo natives are stale on this build (`GET_PED_AMMO_BY_TYPE`) or fault
//! (`SET_AMMO_IN_CLIP`), so the records are read straight from memory:
//! a pool of weapon objects (stride `0x11D0`, vtable `image+0x65FB960` or
//! `image+0x6650250`); in an object `O`: weapon hash `+0xE90`, ammo record
//! pointer `+0x11A8`, owner `+0x11C8` (owner-0x70 is the ped's entity, compared
//! with the local player at `image+0xAB56E38`). The record holds the magazine
//! size at `-0xC`, the rounds in the magazine at `-4` and the total at `+0`.
//!
//! Reading is read-only and goes through `ReadProcessMemory`, so a wrong or
//! moved address cannot crash the game. The pool has no fixed global, so the
//! first use searches writable memory a few MB each frame (a few seconds), then
//! walks the pool from the object it found.
//!
//! From the magazine falling, [`Tracker`] measures the fire rate of a full-auto
//! weapon (and the player's pace for a semi-auto one); the result drives R2's
//! buzz in `feel.rs` and is logged.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::MaybeUninit;
use std::sync::{LazyLock, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_IMAGE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_GUARD, PAGE_NOACCESS, PAGE_READWRITE, VirtualQuery,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};

use crate::weapon_catalog::{self, FireMode};

const POOL_CLASSES: [usize; 2] = [0x065F_B960, 0x0665_0250];
const PLAYER_RVA: usize = 0x0AB5_6E38;
const IMAGE_SIZE: usize = 0x0B06_D000;
const STRIDE: usize = 0x11D0;
const HASH_OFF: usize = 0xE90;
const REC_PTR_OFF: usize = 0x11A8;
const OWNER_OFF: usize = 0x11C8;
const OWNER_ENTITY_OFF: usize = 0x70;
const REC_FROM_PTR: usize = 0x10;
const MAX_MISSES: usize = 64;
const MAX_SLOTS: usize = 4096;

const SCAN_FROM: usize = 0x1_0000;
const SCAN_TO: usize = 0x100_0000_0000;
/// Bytes one background scan slice may read (the pool was seen near 10 GB).
const SCAN_BUDGET: usize = 8 << 20;
/// Minimum time between live-magazine samples (ms).
const WORK_MS: u64 = 4;
/// How often the cached slot's owner/hash is re-checked (ms).
const VERIFY_MS: u64 = 500;
/// Main read size; a failed 1 MB read falls back to 64 KB pieces, so one
/// unreadable page skips only 64 KB, not a whole region.
const CHUNK: usize = 1 << 20;
const SUB: usize = 0x1_0000;
/// After the pool is lost, how long before searching again (ms).
const RESCAN_MS: u64 = 60_000;
/// A pool that really moved (a load) is searched again after this (ms).
const RELOST_MS: u64 = 2_000;

/// How long one shot's kick lasts on a semi-auto weapon (ms).
const PULSE_MS: u64 = 55;

static BASE: AtomicUsize = AtomicUsize::new(0);
static ANCHOR: AtomicUsize = AtomicUsize::new(0);
static RESET_AT: AtomicU64 = AtomicU64::new(0);
static LAST_WORK: AtomicU64 = AtomicU64::new(0);
static SCAN_REQUEST: AtomicBool = AtomicBool::new(false);
static WAS_ENABLED: AtomicBool = AtomicBool::new(false);
/// Set when the mod leaves a running game (a reload); the search thread ends.
static STOP: AtomicBool = AtomicBool::new(false);
static THREAD: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
static HZ: AtomicU8 = AtomicU8::new(0);
static PULSE_UNTIL: AtomicU64 = AtomicU64::new(0);
/// A full-auto gun fired recently (for a buzz where the title sends none).
static AUTO_FIRE_UNTIL: AtomicU64 = AtomicU64::new(0);
/// `(weapon hash, pool slot, ammo record address, when verified)` of the last hit.
static CACHE: Mutex<Option<(u32, usize, usize, u64)>> = Mutex::new(None);
static TRACKER: LazyLock<Mutex<Tracker>> = LazyLock::new(|| Mutex::new(Tracker::new()));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Mag {
    pub(crate) rec: usize,
    pub(crate) size: u32,
    pub(crate) mag: u32,
    pub(crate) total: u32,
}

fn read<T: Copy>(addr: usize) -> Option<T> {
    if addr < SCAN_FROM {
        return None;
    }
    let mut value = MaybeUninit::<T>::uninit();
    let mut got = 0usize;
    // SAFETY: reading this process's own memory through the API; an unmapped
    // address fails with 0 instead of faulting.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), addr as *const c_void, value.as_mut_ptr() as *mut c_void, size_of::<T>(), &mut got) };
    (ok != 0 && got == size_of::<T>()).then(|| unsafe { value.assume_init() })
}

/// `(size, magazine, total)` from the four dwords at `rec - 0xC`.
fn parse_record(r: [u32; 4]) -> Option<(u32, u32, u32)> {
    let (size, mag, total) = (r[0], r[2], r[3]);
    (size <= 10_000 && mag <= size && total <= 1_000_000 && total >= mag).then_some((size, mag, total))
}

fn player_entity(base: usize) -> Option<usize> {
    read::<usize>(base + PLAYER_RVA).filter(|&p| p != 0)
}

fn is_slot(v: usize, base: usize) -> bool {
    read::<usize>(v).is_some_and(|q| q >= base && q < base + IMAGE_SIZE)
}

fn is_anchor(v: usize, base: usize) -> bool {
    read::<usize>(v).is_some_and(|q| q == base + POOL_CLASSES[0] || q == base + POOL_CLASSES[1])
}

fn walk(anchor: usize, base: usize) -> Vec<usize> {
    let mut out = Vec::new();
    for dir in [-1isize, 1] {
        let mut misses = 0;
        let mut s = if dir < 0 { anchor.wrapping_sub(STRIDE) } else { anchor };
        while misses < MAX_MISSES && s > SCAN_FROM && out.len() < MAX_SLOTS {
            if is_slot(s, base) {
                out.push(s);
                misses = 0;
            } else {
                misses += 1;
            }
            s = s.wrapping_add_signed(dir * STRIDE as isize);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

fn mag_at(rec: usize) -> Option<Mag> {
    let r = read::<[u32; 4]>(rec.checked_sub(0xC)?)?;
    let (size, mag, total) = parse_record(r)?;
    Some(Mag { rec, size, mag, total })
}

fn record_at(slot: usize, rec: usize, hash: u32, player: usize) -> Option<Mag> {
    let owner = read::<usize>(slot + OWNER_OFF)?;
    if owner <= OWNER_ENTITY_OFF || read::<usize>(owner - OWNER_ENTITY_OFF)? != player {
        return None;
    }
    if read::<u32>(slot + HASH_OFF)? != hash {
        return None;
    }
    mag_at(rec)
}

fn weapon_at(slot: usize, hash: u32, player: usize) -> Option<Mag> {
    let rec_ptr = read::<usize>(slot + REC_PTR_OFF)?;
    if rec_ptr == 0 {
        return None;
    }
    record_at(slot, rec_ptr + REC_FROM_PTR, hash, player)
}

fn any_weapon_at(slot: usize, player: usize) -> bool {
    let Some(owner) = read::<usize>(slot + OWNER_OFF) else { return false };
    if owner <= OWNER_ENTITY_OFF || read::<usize>(owner - OWNER_ENTITY_OFF) != Some(player) {
        return false;
    }
    let Some(rec_ptr) = read::<usize>(slot + REC_PTR_OFF) else { return false };
    if rec_ptr == 0 {
        return false;
    }
    read::<[u32; 4]>(rec_ptr + REC_FROM_PTR - 0xC).and_then(parse_record).is_some()
}

struct Search {
    next: usize,
    buf: Vec<u8>,
    done: bool,
    read: u64,
}

impl Search {
    const fn new() -> Self {
        Self { next: 0, buf: Vec::new(), done: false, read: 0 }
    }
}

fn scan_buf(buf: &[u8], at: usize, base: usize, player: usize) -> Option<usize> {
    let n = buf.len() & !15;
    let a = (base + POOL_CLASSES[0]) as u64;
    let b = (base + POOL_CLASSES[1]) as u64;
    let mut i = 0;
    while i + 8 <= n {
        let v = u64::from_le_bytes(buf[i..i + 8].try_into().unwrap());
        if v == a || v == b {
            let hit = at + i;
            if is_anchor(hit, base) {
                let slots = walk(hit, base);
                if slots.iter().any(|&s| any_weapon_at(s, player)) {
                    return Some(hit);
                }
            }
        }
        i += 16;
    }
    None
}

/// Searches `budget` bytes of writable memory for a pool object and checks
/// that the pool holds at least one of the player's weapons.
fn scan_step(search: &mut Search, base: usize, budget: usize, deadline: Instant) -> Option<usize> {
    if search.done {
        return None;
    }
    if search.next == 0 {
        search.next = SCAN_FROM;
    }
    let player = player_entity(base)?;
    let mut scanned = 0usize;
    while scanned < budget && search.next < SCAN_TO && Instant::now() < deadline {
        let at = search.next;
        let mut mbi = MaybeUninit::<MEMORY_BASIC_INFORMATION>::zeroed();
        // SAFETY: asks the system about this process's own address space.
        let q = unsafe { VirtualQuery(at as *const c_void, mbi.as_mut_ptr(), size_of::<MEMORY_BASIC_INFORMATION>()) };
        if q == 0 {
            search.next = at.saturating_add(0x1000);
            continue;
        }
        let mbi = unsafe { mbi.assume_init() };
        let start = mbi.BaseAddress as usize;
        let end = start.saturating_add(mbi.RegionSize);
        if end <= at {
            search.next = at.saturating_add(0x1000);
            continue;
        }
        if at < start {
            search.next = start;
            continue;
        }
        let searchable = mbi.State == MEM_COMMIT
            && mbi.Type != MEM_IMAGE
            && (mbi.Protect & (PAGE_READWRITE | PAGE_EXECUTE_READWRITE)) != 0
            && (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) == 0;
        if !searchable {
            search.next = end;
            continue;
        }
        let chunk = (end - at).min(CHUNK).min(budget - scanned);
        if chunk < 16 {
            search.next = at + chunk;
            continue;
        }
        search.buf.resize(chunk, 0);
        let mut got = 0usize;
        // SAFETY: copies this process's readable memory into `buf`.
        let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const c_void, search.buf.as_mut_ptr() as *mut c_void, chunk, &mut got) };
        if ok != 0 && got >= 16 {
            if let Some(hit) = scan_buf(&search.buf[..got], at, base, player) {
                return Some(hit);
            }
            search.next = (at + got) & !15;
            scanned += got;
            search.read += got as u64;
            continue;
        }
        // The 1 MB read failed (a guard or freed page in the middle): retry
        // that range in 64 KB pieces so only the bad piece is skipped.
        let end_at = at + chunk;
        let mut pos = at;
        while pos < end_at && scanned < budget && Instant::now() < deadline {
            let sub = (end_at - pos).min(SUB);
            search.buf.resize(sub, 0);
            let mut g = 0usize;
            let ok2 = unsafe { ReadProcessMemory(GetCurrentProcess(), pos as *const c_void, search.buf.as_mut_ptr() as *mut c_void, sub, &mut g) };
            if ok2 != 0 && g >= 16 {
                if let Some(hit) = scan_buf(&search.buf[..g], pos, base, player) {
                    return Some(hit);
                }
                pos = (pos + g) & !15;
                scanned += g;
                search.read += g as u64;
            } else {
                pos = (pos + sub) & !15;
                scanned += sub;
                search.read += sub as u64;
            }
        }
        search.next = pos;
    }
    if search.next >= SCAN_TO {
        search.done = true;
        tracing::warn!("ammo: the weapon pool was not found in writable memory");
    }
    None
}

/// Searches for the weapon pool on its own low-priority thread, so the game
/// thread never scans memory. Started once by [`install`].
fn scan_thread() {
    // SAFETY: sets this thread's own priority.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    loop {
        if STOP.load(Relaxed) {
            return;
        }
        if !SCAN_REQUEST.load(Relaxed) || ANCHOR.load(Relaxed) != 0 {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        let base = BASE.load(Relaxed);
        if base == 0 {
            SCAN_REQUEST.store(false, Relaxed);
            continue;
        }
        let mut search = Search::new();
        let mut last_log = Instant::now();
        while SCAN_REQUEST.load(Relaxed) && ANCHOR.load(Relaxed) == 0 && !STOP.load(Relaxed) {
            if player_entity(base).is_none() {
                tracing::warn!("ammo: the local player's entity cannot be read; waiting");
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
            let deadline = Instant::now() + Duration::from_millis(10);
            if let Some(anchor) = scan_step(&mut search, base, SCAN_BUDGET, deadline) {
                ANCHOR.store(anchor, Relaxed);
                RESET_AT.store(0, Relaxed);
                tracing::info!("ammo: weapon pool at {anchor:#x} ({} MB read)", search.read >> 20);
                break;
            }
            if search.done {
                RESET_AT.store(now_ms(), Relaxed);
                break;
            }
            if last_log.elapsed() >= Duration::from_secs(2) {
                tracing::info!("ammo: search at {:#x} ({} MB read)", search.next, search.read >> 20);
                last_log = Instant::now();
            }
            // Give the game thread room between slices.
            std::thread::sleep(Duration::from_millis(1));
        }
        SCAN_REQUEST.store(false, Relaxed);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Tells the search thread to end when the mod leaves a running game.
pub(crate) fn leave() {
    STOP.store(true, Relaxed);
}

/// Waits for the search thread after [`leave`].
pub(crate) fn join() {
    if let Some(thread) = THREAD.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = thread.join();
    }
}

fn find_mag(hash: u32, base: usize, now: u64) -> Option<Mag> {
    let player = player_entity(base)?;
    let cached = *CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((h, slot, rec, verified)) = cached
        && h == hash
        && let Some(m) = mag_at(rec)
    {
        if now.wrapping_sub(verified) < VERIFY_MS {
            return Some(m);
        }
        if let Some(m) = record_at(slot, rec, hash, player) {
            *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((hash, slot, rec, now));
            return Some(m);
        }
    }
    let anchor = ANCHOR.load(Relaxed);
    if anchor == 0 {
        return None;
    }
    let slots = walk(anchor, base);
    for &slot in &slots {
        if let Some(m) = weapon_at(slot, hash, player) {
            *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((hash, slot, m.rec, now));
            return Some(m);
        }
    }
    // Only give the pool up when its anchor itself is gone (a load moves it).
    // A weapon missing for a frame or two (a swap, a reload) must not restart
    // the whole search.
    if !is_anchor(anchor, base) {
        ANCHOR.store(0, Relaxed);
        *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        RESET_AT.store(now_ms().saturating_sub(RESCAN_MS - RELOST_MS), Relaxed);
        tracing::info!("ammo: weapon pool lost at {anchor:#x}; searching again");
    }
    None
}

fn now_ms() -> u64 {
    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }
}

/// Whether the game's build has the layout this module reads. Called once at start.
pub(crate) fn install(base: usize) {
    let class_ok = |rva: usize| read::<usize>(base + rva).is_some_and(|p| p >= base && p < base + IMAGE_SIZE);
    if base == 0 || !class_ok(POOL_CLASSES[0]) || !class_ok(POOL_CLASSES[1]) {
        tracing::warn!("ammo: the live magazine layout is not this build's");
        return;
    }
    BASE.store(base, Relaxed);
    match std::thread::Builder::new().name("enhanced-triggers-ammo".into()).spawn(scan_thread) {
        Ok(thread) => *THREAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(thread),
        Err(e) => tracing::warn!("ammo: could not start the pool search thread: {e}"),
    }
    tracing::info!("ammo: live magazine ready (weapon pool {:#x}, {:#x})", base + POOL_CLASSES[0], base + POOL_CLASSES[1]);
}

/// The full-auto buzz frequency measured for the weapon in hand (5 to 60 Hz;
/// 0: not measured yet, use the weapon group's preset).
pub(crate) fn hz() -> u8 {
    HZ.load(Relaxed)
}

/// Whether a semi-auto shot's single kick is on now.
pub(crate) fn pulsing(now: u64) -> bool {
    let until = PULSE_UNTIL.load(Relaxed);
    until != 0 && now < until
}

/// Whether a full-auto gun fired just now (the title may send no vibration
/// for it; a generic buzz can be put there at the measured rate).
pub(crate) fn auto_firing(now: u64) -> bool {
    let until = AUTO_FIRE_UNTIL.load(Relaxed);
    until != 0 && now < until
}

/// Called every frame with the gun in hand (`hash` 0: none), its group, and
/// whether the option is on.
pub(crate) fn poll(hash: u32, group: u32, gun: bool, enabled: bool, now: u64) {
    let mode = if gun && enabled { weapon_catalog::mode_of(hash, group) } else { None };
    let base = BASE.load(Relaxed);
    if base == 0 || mode.is_none() {
        HZ.store(0, Relaxed);
        PULSE_UNTIL.store(0, Relaxed);
        AUTO_FIRE_UNTIL.store(0, Relaxed);
        if WAS_ENABLED.swap(false, Relaxed) {
            TRACKER.lock().unwrap_or_else(|e| e.into_inner()).reset();
        }
        return;
    }
    WAS_ENABLED.store(true, Relaxed);
    let mode = mode.unwrap();
    // Sample at most every WORK_MS: the script loop can run much faster than
    // the game's frames, and reading memory on every call would starve it.
    let last = LAST_WORK.load(Relaxed);
    if last != 0 && now.wrapping_sub(last) < WORK_MS {
        return;
    }
    LAST_WORK.store(now, Relaxed);
    let reset = RESET_AT.load(Relaxed);
    if ANCHOR.load(Relaxed) == 0 && (reset == 0 || now.wrapping_sub(reset) >= RESCAN_MS) && !SCAN_REQUEST.swap(true, Relaxed) {
        tracing::info!("ammo: looking for the weapon pool (first time, a few seconds)");
    }
    let mag = find_mag(hash, base, now);
    let mut tracker = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(m) = mag {
        let step = tracker.step(now, hash, mode, m.mag);
        HZ.store(step.hz.unwrap_or(0), Relaxed);
        PULSE_UNTIL.store(if step.pulse { step.pulse_until } else { 0 }, Relaxed);
        if step.shot && mode.automatic() {
            AUTO_FIRE_UNTIL.store(now + 250, Relaxed);
        } else if now >= AUTO_FIRE_UNTIL.load(Relaxed) {
            AUTO_FIRE_UNTIL.store(0, Relaxed);
        }
    } else {
        // No record yet: keep the cached rate for this weapon, and let the
        // tracker notice a weapon change.
        tracker.weapon(hash, mode);
        HZ.store(tracker.hz_of(hash, mode).unwrap_or(0), Relaxed);
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Step {
    pub(crate) pulse: bool,
    pub(crate) hz: Option<u8>,
    /// When the current single-shot kick ends (0: none).
    pub(crate) pulse_until: u64,
    /// A round left the magazine this frame.
    pub(crate) shot: bool,
}

#[derive(Clone, Copy, Debug)]
struct Rate {
    mode: FireMode,
    rpm: f32,
    samples: u32,
    shots: u32,
    log_rpm: f32,
    log_shots: u32,
}

impl Rate {
    fn new(mode: FireMode) -> Self {
        Self { mode, rpm: 0.0, samples: 0, shots: 0, log_rpm: 0.0, log_shots: 0 }
    }

    fn add(&mut self, inst: f32, alpha: f32) {
        self.rpm = if self.samples == 0 { inst } else { alpha * inst + (1.0 - alpha) * self.rpm };
        self.samples += 1;
    }

    fn hz(&self) -> u8 {
        (self.rpm / 60.0).round().clamp(5.0, 60.0) as u8
    }

    fn log(&mut self, hash: u32) {
        let name = weapon_catalog::label(hash);
        let mode = self.mode;
        if mode.automatic() {
            tracing::info!(
                "fire rate: {name} ({hash:#010x}) {}: {:.0} rpm = {} Hz, {} shots",
                mode.name(),
                self.rpm,
                self.hz(),
                self.shots
            );
        } else {
            tracing::info!(
                "fire rate: {name} ({hash:#010x}) {}: player {:.0} rpm ({:.0} ms between shots), {} shots",
                mode.name(),
                self.rpm,
                60_000.0 / self.rpm.max(1.0),
                self.shots
            );
        }
        self.log_rpm = self.rpm;
        self.log_shots = self.shots;
    }
}

/// Measures fire rate from the magazine falling, and decides when a semi-auto
/// weapon's single kick is due.
struct Tracker {
    prev: Option<(u32, u32)>, // weapon hash, magazine
    last_shot_at: Option<u64>,
    rates: HashMap<u32, Rate>,
    pulse_until: u64,
}

impl Tracker {
    fn new() -> Self {
        Self { prev: None, last_shot_at: None, rates: HashMap::new(), pulse_until: 0 }
    }

    fn reset(&mut self) {
        *self = Self::new();
    }

    fn weapon(&mut self, hash: u32, mode: FireMode) {
        if self.prev.is_some_and(|(h, _)| h != hash) {
            self.prev = None;
            self.last_shot_at = None;
            self.pulse_until = 0;
        }
        self.rates.entry(hash).or_insert_with(|| Rate::new(mode));
    }

    fn hz_of(&self, hash: u32, mode: FireMode) -> Option<u8> {
        if !mode.automatic() {
            return None;
        }
        self.rates.get(&hash).filter(|r| r.samples >= 2).map(Rate::hz)
    }

    fn step(&mut self, now: u64, hash: u32, mode: FireMode, mag: u32) -> Step {
        let Some((prev_hash, prev_mag)) = self.prev else {
            self.prev = Some((hash, mag));
            self.rates.entry(hash).or_insert_with(|| Rate::new(mode));
            return Step { pulse: now < self.pulse_until, hz: self.hz_of(hash, mode), pulse_until: self.pulse_until, shot: false };
        };
        if prev_hash != hash {
            self.prev = Some((hash, mag));
            self.last_shot_at = None;
            self.pulse_until = 0;
            self.rates.entry(hash).or_insert_with(|| Rate::new(mode));
            return Step { pulse: false, hz: self.hz_of(hash, mode), pulse_until: 0, shot: false };
        }
        let mut shot = false;
        if mag > prev_mag {
            // A reload, refill or swap: no shot was fired.
            self.prev = Some((hash, mag));
            self.last_shot_at = None;
        } else if mag < prev_mag {
            let delta = prev_mag - mag;
            self.prev = Some((hash, mag));
            if delta <= 8 {
                shot = true;
                if mode.automatic() {
                    if let Some(last) = self.last_shot_at {
                        let dt = now.saturating_sub(last);
                        if (15..=1000).contains(&dt) {
                            let inst = delta as f32 * 60_000.0 / dt as f32;
                            if (60.0..=3000.0).contains(&inst) {
                                let r = self.rates.entry(hash).or_insert_with(|| Rate::new(mode));
                                r.mode = mode;
                                r.add(inst, 0.35);
                                r.shots += delta;
                                let log = (r.samples == 2 && r.log_shots == 0)
                                    || (r.samples >= 3 && ((r.rpm - r.log_rpm).abs() / r.log_rpm.max(1.0) > 0.08 || r.shots - r.log_shots >= 20));
                                if log {
                                    r.log(hash);
                                }
                            }
                        }
                    }
                    self.last_shot_at = Some(now);
                } else {
                    self.pulse_until = now + PULSE_MS;
                    if let Some(last) = self.last_shot_at {
                        let dt = now.saturating_sub(last);
                        if (40..=2000).contains(&dt) {
                            let inst = 60_000.0 / dt as f32;
                            let r = self.rates.entry(hash).or_insert_with(|| Rate::new(mode));
                            r.mode = mode;
                            r.add(inst, 0.3);
                            r.shots += 1;
                            let log = (r.samples == 1 && r.log_shots == 0)
                                || (r.samples >= 2 && ((r.rpm - r.log_rpm).abs() / r.log_rpm.max(1.0) > 0.25 || r.shots - r.log_shots >= 10));
                            if log {
                                r.log(hash);
                            }
                        }
                    }
                    self.last_shot_at = Some(now);
                }
            }
        }
        Step { pulse: now < self.pulse_until, hz: self.hz_of(hash, mode), pulse_until: self.pulse_until, shot }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_are_checked() {
        assert_eq!(parse_record([15, 0, 12, 97]), Some((15, 12, 97)));
        assert_eq!(parse_record([15, 0, 16, 97]), None, "magazine over size");
        assert_eq!(parse_record([15, 0, 12, 10]), None, "total under magazine");
        assert_eq!(parse_record([20_000, 0, 1, 1]), None);
    }

    #[test]
    fn full_auto_rate_comes_from_the_magazine() {
        let mut t = Tracker::new();
        let hash = 0x58A6_DAA2;
        let mode = FireMode::FullAuto;
        // 30, 29, ...: one round every 100 ms = 600 rpm = 10 Hz.
        let mut s = t.step(0, hash, mode, 30);
        assert_eq!(s.hz, None, "preset until measured");
        s = t.step(100, hash, mode, 29);
        assert_eq!((s.hz, s.pulse), (None, false), "the first drop starts the clock");
        s = t.step(200, hash, mode, 28);
        assert_eq!((s.hz, s.pulse), (None, false), "one interval is not settled yet");
        s = t.step(300, hash, mode, 27);
        assert_eq!(s.hz, Some(10), "600 rpm");
        assert!(!s.pulse, "full-auto keeps the continuous buzz");
        assert_eq!(t.rates[&hash].samples, 2);
        // Faster: 50 ms per shot = 1200 rpm, smoothed towards 20 Hz.
        let mut t = Tracker::new();
        t.step(0, hash, mode, 30);
        t.step(100, hash, mode, 29);
        t.step(200, hash, mode, 28);
        let mut s = t.step(250, hash, mode, 27);
        for i in 0..12u32 {
            s = t.step(250 + 50 * (i + 1) as u64, hash, mode, 26 - i.min(10));
        }
        let hz = s.hz.unwrap();
        assert!((17..=20).contains(&hz), "should settle near 20 Hz, got {hz}");
    }

    #[test]
    fn reload_is_not_a_shot_and_keeps_the_measured_rate() {
        let mut t = Tracker::new();
        let hash = 0x298D_4E30;
        let mode = FireMode::FullAuto;
        t.step(0, hash, mode, 30);
        t.step(100, hash, mode, 29);
        t.step(200, hash, mode, 28);
        let s = t.step(300, hash, mode, 27);
        assert_eq!(s.hz, Some(10));
        let s = t.step(2100, hash, mode, 30); // reloaded, 1.8 s later
        assert_eq!(s.hz, Some(10), "cached rate still used");
        assert!(!s.pulse);
        let s = t.step(2200, hash, mode, 29);
        assert_eq!(s.hz, Some(10), "a reload is not an interval");
        assert_eq!(t.rates[&hash].samples, 2, "the reload did not add a sample");
    }

    #[test]
    fn semi_auto_kicks_once_per_player_shot() {
        let mut t = Tracker::new();
        let hash = 0x5875_B5DC;
        let mode = FireMode::SemiAuto;
        t.step(0, hash, mode, 12);
        let s = t.step(300, hash, mode, 11);
        assert!(s.pulse, "a shot kicks");
        assert_eq!(s.hz, None, "semi-auto has no measured fire rate");
        assert!(t.step(320, hash, mode, 11).pulse, "the kick lasts a moment");
        assert!(!t.step(400, hash, mode, 11).pulse, "then it ends");
        let s = t.step(600, hash, mode, 10);
        assert!(s.pulse, "the next player shot kicks again");
        assert!(t.rates[&hash].samples >= 1);
        let player_rpm = t.rates[&hash].rpm;
        assert!((180.0..=220.0).contains(&player_rpm), "about 200 rpm by hand, got {player_rpm}");
    }

    #[test]
    fn burst_weapons_kick_but_do_not_measure() {
        let mut t = Tracker::new();
        let hash = 0xB46F_4EFE;
        let mode = FireMode::Burst;
        t.step(0, hash, mode, 15);
        let s = t.step(100, hash, mode, 14);
        assert!(s.pulse);
        assert_eq!(s.hz, None);
        let s = t.step(180, hash, mode, 13);
        assert!(s.pulse);
        assert_eq!(s.hz, None);
    }
}
