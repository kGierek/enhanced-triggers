//! State read from the title: the effects that it requests for the triggers, the weapon in the player's hands, and
//! whether the player is driving. The locations are those of pull request #2443 of one of the layers; anything another
//! layer has installed there is preserved and called.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use std::time::Instant;

use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_READWRITE, VirtualAlloc, VirtualProtect};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::feel::{Now, Start};
use crate::loader::{image_size, patch, readable, redirect};
use crate::ride::Kind;
use crate::trigger::{self, Trigger};

/// The vtable slot of `apply` in the title's `pad` class, and the function that it holds originally.
const APPLY_SLOT: usize = 0x65F_1CF0;
const APPLY: usize = 0xC1_6250;
/// Calls in the title's per-frame trigger code: the vehicle part, and the lookup of the weapon's key.
const VEHICLE_CALL: usize = 0xD1_AB6A;
const WEAPON_CALL: usize = 0xD1_ACE2;
/// The title's function for the effects of a vehicle, to which the first of these calls leads unless a layer has replaced it.
const VEHICLE: usize = 0xD1_B510;
/// Title function: the component that holds a ped's vehicle, by the ped's id.
const PLAYER_VEHICLE: usize = 0x4DD_7540;
/// Title function: the handling component by a vehicle's id; and the offset of the current gear in it.
const COMPONENT_10: usize = 0x505_6860;
const GEAR_AT: usize = 0xd4;

/// Whether the lookup of the gear is found at its address in build 1.0.2.1.
fn gear_lookup() -> bool {
    static THERE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *THERE.get_or_init(|| {
        let there = crate::telemetry::looks_up(BASE.load(Relaxed) + COMPONENT_10);
        tracing::info!("gear: {}", if there { "read from the title" } else { "its lookup is not there: no gear clicks" });
        there
    })
}
/// Title function: the group of a weapon, by its hash.
const GROUP_OF: usize = 0x213_C320;

type ApplyFn = unsafe extern "system" fn(*mut c_void, *const c_void) -> u8;
type VehicleFn = unsafe extern "system" fn(usize, usize) -> u8;
type WeaponFn = unsafe extern "system" fn(*mut u32, usize) -> u32;

static BASE: AtomicUsize = AtomicUsize::new(0);
static SIZE: AtomicUsize = AtomicUsize::new(0);
static APPLY_WAS: AtomicUsize = AtomicUsize::new(0);
static VEHICLE_WAS: AtomicUsize = AtomicUsize::new(0);
static WEAPON_WAS: AtomicUsize = AtomicUsize::new(0);

static TITLES: Mutex<[Option<Trigger>; 2]> = Mutex::new([None; 2]);
/// When the title last switched off its effect on R2 (ms).
static R2_OFF_AT: AtomicU64 = AtomicU64::new(0);
static LIMITS: Mutex<Limits> = Mutex::new(Limits { wired: false, notched: [false; 2] });
static DRIVING: AtomicBool = AtomicBool::new(false);
/// The vehicle's class. Known values: 0 (cars), 1 (planes), 5 (helicopters), 7 (motorcycles), 8 (bicycles), 9 (boats).
static CLASS: AtomicU32 = AtomicU32::new(0);
static MOUNT: Mutex<Mount> = Mutex::new(Mount { since: 0, asked: false, started: true, ran: false, asking: false });

/// A vehicle that the player has just entered. Its pedals have no function until the engine runs, which shows in the
/// title's effects: first [`trigger::STARTING`] for the start, then the effect of the brake or the throttle (at once if
/// the engine was running already).
struct Mount {
    since: u64,
    asked: bool,
    started: bool,
    /// The title's effects have shown that the engine runs; a timeout alone does not set this.
    ran: bool,
    /// The title requested a start in the previous step.
    asking: bool,
}

impl Mount {
    /// Processes the title's current effects and the time since which R2 has had none. Returns whether the vehicle
    /// still has to be started.
    fn step(&mut self, at: u64, titles: &[Option<Trigger>; 2], off_at: u64, bike: bool) -> bool {
        let asks = titles[1] == Some(trigger::STARTING);
        // The engine was running and has been turned off with the player still seated: the title requests a start
        // again, which counts as a new one.
        if self.started && asks && !self.asking {
            *self = Mount { since: at, asked: false, started: false, ran: false, asking: false };
        }
        self.asking = asks;
        self.asked |= asks;
        let runs = titles[0].is_some_and(trigger::is_vehicle_brake) || titles[1].is_some_and(trigger::is_throttle_notch);
        // Between two attempts to start, the title switches its effects off for a moment.
        let over = self.asked && !asks && at.saturating_sub(off_at) >= 100;
        self.ran |= runs || over;
        self.started |= self.ran || (!asks && at.saturating_sub(self.since) > 8000);
        // For a car, the effect begins with the title's request. On a motorcycle the title requests nothing for the
        // first second, so the kick lever is applied from the beginning.
        !self.started && (asks || bike || self.asked)
    }
}

/// Phase of the ABS pulses at `hz` per second: whether the current pulse is in its first half. `works`: the ABS is
/// active.
fn knocks(works: bool, hz: u8) -> bool {
    static SINCE: Mutex<Option<Instant>> = Mutex::new(None);
    let mut since = SINCE.lock().unwrap_or_else(|e| e.into_inner());
    if !works {
        *since = None;
        return false;
    }
    let turns = since.get_or_insert_with(Instant::now).elapsed().as_secs_f32() * f32::from(hz);
    turns.fract() < 0.5
}

/// When the hook in the title's vehicle part last ran (ms).
static DRIVING_AT: AtomicU64 = AtomicU64::new(0);


/// The last result of the check for an empty weapon, for the log.
static EMPTY: AtomicBool = AtomicBool::new(false);
/// How long the title's effect on R2 has to be off before a weapon without ammunition counts as empty (ms). The title
/// also switches it off while a gun gets ready for its next round, so the time is longer than that, by weapon group
/// (measured, in ms: pistols 160, automatic weapons 120 at most, revolvers 450, a pump-action shotgun 620, a sniper
/// rifle 600, a grenade launcher 750). It is extended where the gun is slowed to `pace` percent.
fn empty_after(group: u32, pace: u8) -> u64 {
    use trigger::group as g;
    let ms = match group {
        g::PISTOL | g::SMG | g::RIFLE | g::MG | g::HEAVY => 300,
        g::REVOLVER => 650,
        _ => 1000,
    };
    ms * 100 / u64::from(pace.clamp(10, 100))
}
static STARTING: AtomicU32 = AtomicU32::new(0);
static HASH: AtomicU32 = AtomicU32::new(0);
static GROUP: AtomicU32 = AtomicU32::new(0);

fn read<T: Copy>(at: usize) -> Option<T> {
    crate::loader::peek(at)
}

/// Whether the layer adds the speed limiter of the PS5 to the title's effects. This build of the title has no notch on R2 while the player drives, so that it can only
/// come from a layer that has replaced the title's function for vehicles.
struct Limits {
    /// The minigame that starts a car has been played. At its end a script of the title requests the same notch, with any layer.
    wired: bool,
    /// In cars, and on motorcycles.
    notched: [bool; 2],
}

impl Limits {
    /// Processes a new effect of the title on R2. `replaced`: the layer has replaced the title's function for vehicles.
    /// `drives`: the player drives a car, or a motorcycle (true).
    fn step(&mut self, effect: Trigger, replaced: bool, drives: Option<bool>) {
        self.wired |= effect == trigger::HOTWIRE;
        let Some(seen) = drives.filter(|_| replaced && !self.wired && trigger::is_throttle_notch(effect)).map(|bike| &mut self.notched[usize::from(bike)]) else { return };
        if !std::mem::replace(seen, true) {
            tracing::info!("title: the launcher adds the notch of the speed limiter{}", if drives == Some(true) { ", on motorcycles too" } else { "" });
        }
    }
}

/// For tests: sets whether it has one, for both.
#[cfg(test)]
pub(crate) fn as_if_limited(is: bool) {
    LIMITS.lock().unwrap_or_else(|e| e.into_inner()).notched = [is; 2];
}

/// Whether the layer has a speed limiter for cars, or for motorcycles (`bike`): its notch has been seen in such a vehicle.
pub(crate) fn limited(bike: bool) -> bool {
    LIMITS.lock().unwrap_or_else(|e| e.into_inner()).notched[usize::from(bike)]
}

/// Reads the effects in the title's list `{ pointer, count }`; returns whether an effect on a trigger has changed.
fn note(list: usize) -> bool {
    let (Some(objects), Some(count)) = (read::<usize>(list), read::<u32>(list + 8)) else { return false };
    if count == 0 || count > 64 {
        return false;
    }
    let (base, size) = (BASE.load(Relaxed), SIZE.load(Relaxed));
    let in_title = |a: usize| a >= base && a < base + size;
    let mut any = false;
    for i in 0..count as usize {
        let Some(object) = read::<usize>(objects + i * 8) else { return any };
        let Some((table, target)) = read::<usize>(object).zip(read::<u32>(object + 8)) else { continue };
        if in_title(table) && target == 1 && let Some(strength) = read::<f32>(object + 0x10) {
            crate::fishing::motor(strength);
        }
        if !in_title(table) || !(2..=3).contains(&target) {
            continue;
        }
        let Some(kind) = read::<usize>(table + 8).filter(|&f| in_title(f)) else { continue };
        let Some(values) = read::<[u8; 16]>(object + 0x10) else { continue };
        // SAFETY: the object's own "which kind" method, as the title calls it.
        let kind = unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(usize) -> i32>(kind)(object) };
        if let Some(effect) = trigger::decode(kind, &values) {
            let slot = (target - 2) as usize;
            let mut titles = TITLES.lock().unwrap_or_else(|e| e.into_inner());
            if titles[slot] != Some(effect) {
                // The time is stored before other threads can see the new effect.
                if slot == 1 && effect == Trigger::Off {
                    R2_OFF_AT.store(unsafe { GetTickCount64() }, Relaxed);
                }
                if slot == 1 {
                    let drives = match crate::ride::kind() { Some(Kind::Other) => Some(false), Some(Kind::Motorcycle) => Some(true), _ => None }.filter(|_| DRIVING.load(Relaxed));
                    LIMITS.lock().unwrap_or_else(|e| e.into_inner()).step(effect, VEHICLE_WAS.load(Relaxed) != base + VEHICLE, drives);
                }
                titles[slot] = Some(effect);
                any = true;
            }
        } else if crate::haptics::measure::ON {
            // One line per kind: 1 is a rumble motor, and no other one is known for a trigger.
            static KINDS: AtomicU32 = AtomicU32::new(1 << 1);
            let bit = 1 << (kind & 31);
            if KINDS.fetch_or(bit, Relaxed) & bit == 0 {
                tracing::info!("title: an effect of the unknown kind {kind} for {}: {values:02X?}", ["L2", "R2"][(target - 2) as usize]);
            }
        }
    }
    any
}

unsafe extern "system" fn apply(pad: *mut c_void, list: *const c_void) -> u8 {
    let _inside = crate::unload::Inside::enter();
    let _timed = crate::cost::Timed::start(crate::cost::Site::Apply);
    // Before the layer processes them: its report for them may be sent at once.
    if !crate::unload::gone() && note(list as usize) {
        crate::out::title_changed();
    }
    unsafe { std::mem::transmute::<usize, ApplyFn>(APPLY_WAS.load(Acquire))(pad, list) }
}

unsafe extern "system" fn vehicle(owner: usize, player: usize) -> u8 {
    let _inside = crate::unload::Inside::enter();
    let game = crate::cost::Timed::start(crate::cost::Site::GameVehicle);
    let done = unsafe { std::mem::transmute::<usize, VehicleFn>(VEHICLE_WAS.load(Acquire))(owner, player) };
    drop(game);
    let _timed = crate::cost::Timed::start(crate::cost::Site::Vehicle);
    if crate::unload::gone() {
        return done;
    }
    let driving = || {
        let id = read::<u32>(player + 156)?;
        // SAFETY: the lookup that the title's own vehicle part makes, on the title's thread.
        let holder = unsafe {
            std::mem::transmute::<usize, unsafe extern "system" fn(u32) -> usize>(BASE.load(Relaxed) + PLAYER_VEHICLE)(id)
        };
        let vehicle = read::<usize>(holder + 2200).filter(|&v| v != 0 && read::<u8>(holder + 16).is_some_and(|f| f & 0x20 != 0))?;
        let class = read::<u8>(vehicle + 250)?;
        CLASS.store(u32::from(class), Relaxed);
        crate::craft::player_vehicle(vehicle);
        // The engine's values are always read, as the pedals have no resistance without a running engine.
        crate::telemetry::poll(vehicle);
        // The wheels only where an enabled option or the haptic feedback needs them.
        let wheels = crate::haptics::wheels::asks();
        if crate::abs::asked() || crate::ride::spin_asked() || wheels {
            crate::abs::poll(vehicle);
        } else {
            crate::abs::clear();
        }
        if wheels {
            crate::wheels::frame(vehicle);
        }
        crate::pedals::frame(vehicle);
        // The vehicle's gear, read as in mitschud's PR #3695: the handling component by the vehicle's id, +0xd4; only
        // if an option needs it. A motorcycle (class 7) has it as well (measured: values 0 to 4).
        if crate::settings::gears() && gear_lookup() {
            let gear = read::<u32>(vehicle + 156).and_then(|id| {
                // SAFETY: the title's lookup, on its thread, with its own vehicle's id.
                let lookup = crate::cost::Timed::start(crate::cost::Site::GearLookup);
                let c = unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u32) -> usize>(BASE.load(Relaxed) + COMPONENT_10)(id) };
                drop(lookup);
                read::<i32>(c + GEAR_AT).filter(|g| (0..=32).contains(g))
            });
            crate::ride::note_gear(gear.unwrap_or(-1));
        } else {
            crate::ride::note_gear(-1);
        }
        Some(true)
    };
    let driving = owner != 0 && player != 0 && driving().unwrap_or(false);
    if !driving {
        crate::ride::note_gear(-1);
        crate::telemetry::clear();
        crate::abs::clear();
        crate::craft::player_vehicle(0);
        crate::pedals::clear();
    }
    DRIVING_AT.store(unsafe { GetTickCount64() }, Relaxed);
    if DRIVING.swap(driving, Relaxed) != driving {
        let class = CLASS.load(Relaxed);
        if driving {
            tracing::info!("player: in a vehicle of class {class}");
            *MOUNT.lock().unwrap_or_else(|e| e.into_inner()) =
                Mount { since: unsafe { GetTickCount64() }, asked: false, started: false, ran: false, asking: false };
        } else {
            tracing::info!("player: on foot");
        }
    }
    done
}

unsafe extern "system" fn weapon(out: *mut u32, held: usize) -> u32 {
    let _inside = crate::unload::Inside::enter();
    let _timed = crate::cost::Timed::start(crate::cost::Site::Weapon);
    let done = unsafe { std::mem::transmute::<usize, WeaponFn>(WEAPON_WAS.load(Acquire))(out, held) };
    if crate::unload::gone() {
        return done;
    }
    let hash = read::<usize>(held.wrapping_add(0x28)).and_then(|d| read::<u32>(d.wrapping_add(0x20))).unwrap_or(0);
    if HASH.swap(hash, Relaxed) != hash {
        // SAFETY: the lookup behind the title's GET_WEAPONTYPE_GROUP; it only reads.
        let group = if hash == 0 {
            0
        } else {
            unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u32) -> u32>(BASE.load(Relaxed) + GROUP_OF)(hash) }
        };
        GROUP.store(group, Relaxed);
        crate::haptics::reload::changed();
        tracing::info!("weapon: {hash:#010x} {} ({group:#010x})", group_name(group));
    }
    crate::magic::works(held, hash);
    done
}

pub(crate) fn group_name(group: u32) -> &'static str {
    use trigger::group as g;
    match group {
        0 => "unarmed",
        g::PISTOL => "pistol",
        g::REVOLVER => "revolver",
        g::SMG => "SMG",
        g::RIFLE => "rifle",
        g::REPEATER => "repeater",
        g::MG | g::HEAVY => "machine gun",
        g::SHOTGUN => "shotgun",
        g::SNIPER => "sniper rifle",
        g::LAUNCHER => "launcher",
        g::THROWN => "thrown weapon",
        g::MELEE => "melee weapon",
        g::STUN_GUN => "stun gun",
        _ => "other weapon",
    }
}

/// The vehicle's class, as the title last had it.
pub(crate) fn class() -> u32 {
    CLASS.load(Relaxed)
}

pub(crate) fn base() -> usize {
    BASE.load(Relaxed)
}

/// Stores the address of the title, if that is the title's image. This is sufficient for everything that only reads it.
pub(crate) fn found(base: usize) -> bool {
    let size = image_size(base);
    let is = size >= APPLY_SLOT + 8;
    if is {
        SIZE.store(size, Relaxed);
        BASE.store(base, Relaxed);
    }
    is
}

/// Addresses for build 1.0.2.1, as known from one of the layers (mouselook.rs): the HUD manager with its table of
/// components sorted by hash, the function in a component's vtable by which the title checks it, the hash of the shop
/// menu, and the UI's modal manager.
const UI_HUD_MGR: usize = 0x0999_ABD8;
const HUD_STD_STATE_VFN: usize = 0x04DF_8430;
const HUD_SHOP_MENU: u32 = 0x4CE0_2008;
const UI_MODAL_MGR: usize = 0x09E2_4DF8;

/// Reads the title's memory; None where it is not readable.
struct Regions;

impl Regions {
    fn get<T: Copy>(&mut self, at: usize) -> Option<T> {
        crate::loader::peek(at)
    }
}

const CONTROLS_COUNT: usize = 0x0AB7_7BD4;
const CONTROL_SIZE: usize = 0x160;

/// State of a control: its flags, and the active byte of each of its mappings.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Control {
    pub(crate) flags: u8,
    pub(crate) active: Vec<u8>,
}

/// State of the title's controls with these hashes (`None` for one that does not exist), read in the same way as in
/// some layers; only in build 1.0.2.1. The petrol station's menu disables the controls of the pedals (`standing` in
/// ride.rs).
pub(crate) fn controls(hashes: &[u32]) -> Option<Vec<Option<Control>>> {
    let _timed = crate::cost::Timed::start(crate::cost::Site::Controls);
    let base = BASE.load(Relaxed);
    if base == 0 || !gear_lookup() {
        return None;
    }
    let mut r = Regions;
    let count = r.get::<u32>(base + CONTROLS_COUNT)? as usize;
    let table = r.get::<usize>(base + CONTROLS_COUNT + 4)?;
    if count == 0 || count >= 100_000 || table & 3 != 0 {
        return None;
    }
    // The index of each hash in the table, searched once per table.
    static FOUND: Mutex<(usize, usize, Vec<(u32, Option<usize>)>)> = Mutex::new((0, 0, Vec::new()));
    let mut found = FOUND.lock().unwrap_or_else(|e| e.into_inner());
    if found.0 != table || found.1 != count || hashes.iter().any(|h| !found.2.iter().any(|(k, _)| k == h)) {
        let mut at = vec![None; hashes.len()];
        for n in 0..count {
            let Some(hash) = r.get::<u32>(table + n * CONTROL_SIZE + 0x128) else { continue };
            if let Some(k) = hashes.iter().position(|&h| h == hash) {
                at[k] = Some(n);
            }
        }
        *found = (table, count, hashes.iter().copied().zip(at).collect());
    }
    let mut state = |n: usize| {
        let control = table + n * CONTROL_SIZE;
        let flags = r.get::<u8>(control + 0x158)?;
        let (maps, list) = (r.get::<u32>(control + 4)? as usize, r.get::<usize>(control + 8)?);
        let active = (0..maps.min(16)).map(|k| r.get::<usize>(list + k * 8).and_then(|m| r.get::<u8>(m + 0x41)).unwrap_or(9)).collect();
        Some(Control { flags, active })
    };
    let at: Vec<Option<usize>> = hashes.iter().map(|h| found.2.iter().find(|(k, _)| k == h).and_then(|&(_, n)| n)).collect();
    Some(at.into_iter().map(|n| n.and_then(&mut state)).collect())
}

/// Whether the title shows its shop menu, and whether it shows a modal dialog; read in the same way as in some layers.
/// `None` if the table is not available.
pub(crate) fn shop_menu() -> Option<(bool, bool)> {
    let _timed = crate::cost::Timed::start(crate::cost::Site::Shop);
    let base = BASE.load(Relaxed);
    if base == 0 {
        return None;
    }
    let mgr = read::<usize>(base + UI_HUD_MGR)?;
    let (entries, count) = (read::<usize>(mgr + 0x20)?, usize::from(read::<u16>(mgr + 0x28)?));
    if !(1..=4096).contains(&count) {
        return None;
    }
    let shown = |comp: usize| {
        Some(
            read::<usize>(read::<usize>(comp)? + 0x28)? == base + HUD_STD_STATE_VFN
                && read::<u8>(comp + 0x3A)? == 2
                && read::<u16>(comp + 0x38)? == 0
                && read::<u32>(comp + 0x34).is_some_and(|v| v & 2 != 0 || v & 1 == 0),
        )
    };
    let (mut lo, mut hi, mut shop) = (0, count, false);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        match read::<u32>(entries + mid * 16)?.cmp(&HUD_SHOP_MENU) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => {
                shop = read::<usize>(entries + mid * 16 + 8).and_then(shown).unwrap_or(false);
                break;
            }
        }
    }
    let modal = read::<usize>(base + UI_MODAL_MGR).and_then(|m| read::<u32>(m + 0x14)).is_some_and(|v| v != 0);
    Some((shop, modal))
}

/// For tests: sets the state as the hooks would.
#[cfg(test)]
pub(crate) fn as_if(driving: bool, weapon: (u32, u32), titles: [Option<Trigger>; 2]) {
    DRIVING.store(driving, Relaxed);
    DRIVING_AT.store(unsafe { GetTickCount64() }, Relaxed);
    (HASH.store(weapon.0, Relaxed), GROUP.store(weapon.1, Relaxed));
    *TITLES.lock().unwrap_or_else(|e| e.into_inner()) = titles;
}

/// The effects that the title has set on L2 and R2.
pub(crate) fn effects() -> [Option<Trigger>; 2] {
    *TITLES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the player is in a vehicle, as the title last had it.
pub(crate) fn driving() -> bool {
    DRIVING.load(Relaxed)
}

#[cfg(test)]
pub(crate) fn drives(now: bool) {
    DRIVING.store(now, Relaxed);
}

/// Whether the title requests a vibration on R2, as it does for a weapon that keeps firing.
pub(crate) fn fires_on() -> bool {
    matches!(TITLES.lock().unwrap_or_else(|e| e.into_inner())[1], Some(Trigger::Vibration { .. }))
}

/// Whether the title requests a weapon's pull on R2: the player is aiming a gun that can fire.
pub(crate) fn pulls() -> bool {
    matches!(TITLES.lock().unwrap_or_else(|e| e.into_inner())[1], Some(Trigger::Weapon { .. }))
}

/// The weapon group by which the effects on R2 are chosen for the weapon in hand.
pub(crate) fn r2_group() -> u32 {
    trigger::r2_group(GROUP.load(Relaxed), HASH.load(Relaxed))
}

/// The group of the weapon in hand.
pub(crate) fn group() -> u32 {
    GROUP.load(Relaxed)
}

/// The weapon in hand: its hash, and whether it is a gun.
pub(crate) fn gun() -> (u32, bool) {
    (HASH.load(Relaxed), trigger::weapon_profile(GROUP.load(Relaxed)).is_some() && !tool())
}

/// The weapon hash for which the title was last asked what it is, and the answers: a tool, a stun gun.
static ASKED: AtomicU64 = AtomicU64::new(0);
const A_TOOL: u64 = 1 << 32;
const A_STUN_GUN: u64 = 1 << 33;

/// Called by the script in each frame. After a change of weapon it asks the title whether the new one is a tool, such
/// as a grinder or a device for locks: the title lists tools as weapons, possibly in the group of a gun. And whether it
/// is a stun gun.
pub(crate) fn poll(api: &crate::vh::Api) {
    /// _IS_WEAPON_A_TOOL and _IS_WEAPON_TASER (weapon hash) -> bool.
    const IS_A_TOOL: u64 = 0xB83C_8C83_6360_98C5;
    const IS_A_STUN_GUN: u64 = 0xDC35_5DE1_3BB7_DFB8;
    let hash = HASH.load(Relaxed);
    if ASKED.load(Relaxed) as u32 != hash {
        let is = |id: u64| hash != 0 && api.has(id) && api.ask(id, &[u64::from(hash)])[0] & 0xFF != 0;
        let [tool, stuns] = [is(IS_A_TOOL), is(IS_A_STUN_GUN)];
        ASKED.store(u64::from(hash) | if tool { A_TOOL } else { 0 } | if stuns { A_STUN_GUN } else { 0 }, Relaxed);
        if tool && crate::haptics::measure::ON {
            tracing::info!("weapon: {hash:#010x} is a tool");
        }
        if stun_gun() && crate::haptics::measure::ON {
            tracing::info!("weapon: {hash:#010x} is a stun gun; by the title's native: {stuns} (there: {})", api.has(IS_A_STUN_GUN));
        }
    }
}

/// Whether the title's answer about the weapon in hand is `what`.
fn answered(what: u64) -> bool {
    let is = ASKED.load(Relaxed);
    is as u32 == HASH.load(Relaxed) && is & what != 0
}

/// Whether the weapon in hand is a tool.
pub(crate) fn tool() -> bool {
    answered(A_TOOL)
}

/// Whether the weapon in hand is a stun gun: by its group, or by the title's answer.
pub(crate) fn stun_gun() -> bool {
    GROUP.load(Relaxed) == trigger::group::STUN_GUN || answered(A_STUN_GUN)
}

/// Whether R2 is pushed back for a round now. If the gun has the recoil effect in the actuators (haptics/recoil.rs), the push is
/// synchronized with it.
fn kicks() -> bool {
    if crate::haptics::recoil::on() {
        crate::haptics::recoil::kicked().is_some_and(|(_, ago)| ago < crate::haptics::recoil::THROWS)
    } else {
        crate::shot::kicks()
    }
}

/// The current state, except for what only the controller's reports contain. `pulls`: how far L2 and R2 are pressed.
pub(crate) fn now(pulls: [u8; 2]) -> Now {
    // The title's vehicle part does not run in a menu or a loading screen: its last reading counts for 1 s only
    // (`fresh`).
    let at = unsafe { GetTickCount64() };
    let titles = *TITLES.lock().unwrap_or_else(|e| e.into_inner());
    // The title sets the pull on R2 together with the aiming resistance on L2, and removes it when the weapon cannot
    // fire. The delay avoids a false detection at every change of weapon.
    let aiming = matches!(titles[0], Some(t) if t != Trigger::Off && !trigger::is_vehicle_brake(t));
    // Other threads may have stored a time later than `at`: the age is then 0.
    let off_for = at.saturating_sub(R2_OFF_AT.load(Relaxed));
    // The title also removes the pull during a reload and between a shotgun's shots. The weapon counts as empty only if
    // no ammunition is carried and no reload is in progress, and after a shot only once the next round would have been
    // ready (with rounds still loaded, the number carried may be 0).
    let waits = empty_after(r2_group(), crate::pace::gun());
    let empty = aiming && titles[1] == Some(Trigger::Off) && off_for >= waits && crate::ammo::nothing_left(at) == Some(true);
    if EMPTY.swap(empty, Relaxed) != empty {
        tracing::info!("weapon: {}", if empty { "aimed, nothing left at all: R2 clicks at its end" } else { "not empty any more, or not aimed" });
    }
    let fresh = at.saturating_sub(DRIVING_AT.load(Relaxed)) < 1000;
    let in_vehicle = fresh && DRIVING.load(Relaxed);
    // Without the natives: by the title's vehicle class.
    let by_class = || match CLASS.load(Relaxed) {
        7 => Kind::Motorcycle,
        8 => Kind::Bicycle,
        9 => Kind::Boat,
        1 => Kind::Plane,
        5 => Kind::Helicopter,
        _ => Kind::Other,
    };
    let kind = if in_vehicle { crate::ride::kind().unwrap_or_else(by_class) } else { Kind::Other };
    let bike = kind == Kind::Motorcycle;
    let drive = if in_vehicle { crate::pedals::now(pulls) } else { Default::default() };
    let runs;
    let starting = {
        let mut mount = MOUNT.lock().unwrap_or_else(|e| e.into_inner());
        let still = in_vehicle && kind != Kind::Bicycle && !crate::ride::jetski() && mount.step(at, &titles, R2_OFF_AT.load(Relaxed), bike);
        runs = mount.ran;
        // The title keeps its start effect for a moment after the engine has started.
        still.then_some(if bike { Start::Bike } else { Start::Car }).filter(|_| !drive.runs)
    };
    let told = match starting {
        None => 0,
        Some(Start::Car) => 1,
        Some(Start::Bike) => 2,
    };
    if STARTING.swap(told, Relaxed) != told {
        tracing::info!("vehicle: {}", ["started, or left", "a car starts", "a motorcycle starts"][told as usize]);
    }
    // Used only with the engine running: before that, R2 may belong to the starting minigame.
    let (slow, hard) = crate::ride::launch(pulls[1]);
    let (air, spins) = (crate::ride::air(), crate::ride::spins());
    let o = crate::settings::options();
    let car = in_vehicle && kind.on_road();
    let engine = if car { crate::ride::engine(pulls[1], o.cough, o.limit) } else { (false, false) };
    let fast = in_vehicle && crate::ride::fast(kind);
    // A motorcycle only if it is a fast one: the wheel of a scooter hardly spins.
    let pulls_away = in_vehicle && (runs && kind == Kind::Other || matches!(kind, Kind::Boat | Kind::Plane) || kind == Kind::Motorcycle && fast);
    let back = crate::ride::launch_back(pulls[0]).1;
    static ARMED: AtomicBool = AtomicBool::new(false);
    let armed = HASH.load(Relaxed) == trigger::STICKY && trigger::sticky_held(ARMED.load(Relaxed), pulls[1]);
    ARMED.store(armed, Relaxed);
    let rev = if car { crate::telemetry::turns(pulls, kind == Kind::Motorcycle) } else { (None, false) };
    let shift = if car { crate::ride::shift() } else { None };
    // The beats of the engine on the throttle end where it has another effect: at a gear change, at a landing, at top
    // speed, and with a dead engine. And in a menu, where the engine speed is not updated.
    let runs_on = at.saturating_sub(DRIVING_AT.load(Relaxed)) < 200 && drive.sort != crate::pedals::Sort::Electric;
    let beats = runs_on && shift.is_none() && starting.is_none() && !drive.dead && air.1.is_none() && !air.0 && !engine.1 && !crate::ride::jetski() && crate::settings::style() == trigger::Style::Enhanced;
    let abs = in_vehicle && matches!(kind, Kind::Other | Kind::Motorcycle) && crate::abs::on();
    // Snow on the ground, from a weather mod or from the title itself.
    let snow = in_vehicle && crate::rain::lies() > 0.5;
    let rate = crate::ammo::rate(HASH.load(Relaxed));
    Now {
        titles,
        notched: limited(bike),
        shifts: in_vehicle && crate::limiter::can_shift(),
        starting,
        drive,
        empty,
        group: if tool() { 0 } else { GROUP.load(Relaxed) },
        hash: HASH.load(Relaxed),
        in_vehicle,
        on_foot: fresh && !DRIVING.load(Relaxed),
        kind,
        rolls: crate::ride::rolls(),
        air_start: in_vehicle && crate::ride::air_start(pulls[1]),
        switch: crate::ride::switch(),
        slow: slow && pulls_away,
        heavy: in_vehicle && crate::ride::heavy(),
        burnout: in_vehicle && crate::ride::burnout(),
        airborne: in_vehicle && air.0,
        pulls,
        cough: in_vehicle && engine.0,
        nozzle: crate::ride::nozzle(),
        // Set only in a vehicle, but independent of the hook, which may not run while a menu is open.
        held_up: crate::ride::held_up(),
        looks: crate::inspect::looks(),
        shift,
        limit: in_vehicle && engine.1,
        landed: in_vehicle && air.1.is_some(),
        hard: air.1.unwrap_or(0),
        spins: in_vehicle && spins.0,
        caught: in_vehicle && spins.1,
        ratchet: in_vehicle && crate::ride::hand_clicks(),
        abs,
        abs_up: knocks(abs, trigger::ABS_HZ[usize::from(snow)]),
        snow,
        launch: !crate::craft::takes_off(kind) && (hard && pulls_away || in_vehicle && kind == Kind::Helicopter && crate::ride::lifts(pulls[1])),
        // In reverse only for a fast car, whose wheels spin.
        launch_back: back && pulls_away && kind == Kind::Other && fast,
        rev_limit: crate::revs::now(rev.0.filter(|_| beats), crate::revs::How::of(&o, bike)),
        rev_back: rev.1,
        revs: car && crate::telemetry::engine().is_some(),
        kayak: in_vehicle && crate::ride::hull().0,
        jetski: in_vehicle && crate::ride::jetski(),
        // The Shift-E FAN-E: the list has it among the bicycles, the title assigns it the
        // class of a motorcycle.
        scooter: in_vehicle && kind == Kind::Bicycle && CLASS.load(Relaxed) == 7,
        rolling: if in_vehicle && kind == Kind::Bicycle { crate::ride::rolling() } else { 0 },
        airboat: in_vehicle && crate::ride::hull().1,
        inflatable: in_vehicle && crate::ride::hull().2,
        air: if in_vehicle && crate::ride::hull().2 { crate::float::now(pulls) } else { 0 },
        fires: crate::ammo::fires(HASH.load(Relaxed)),
        rate,
        still: crate::ammo::still(HASH.load(Relaxed)),
        loading: crate::ammo::loading(),
        pace: crate::pace::gun(),
        shot: crate::shot::shot(),
        // Set only where a push is enabled: a state with a push is sent to the controller with priority (out.rs).
        kick: kicks() && trigger::pushes(o, r2_group(), rate),
        knocks: crate::jolts::now(),
        craft: match in_vehicle {
            true if kind == Kind::Bicycle => [None, crate::cycle::now()],
            true if crate::ride::hull().0 => crate::paddle::now(pulls),
            true => crate::craft::now(pulls),
            false => [None; 2],
        },
        armed,
        ..Now::default()
    }
}

/// A page of memory for jumps, within reach of a call at `near`.
pub(crate) fn page_near(near: usize) -> Option<usize> {
    room_near(near, 4096)
}

/// `size` bytes of memory within reach of a call at `near`, starting at a multiple of 64 KB.
pub(crate) fn room_near(near: usize, size: usize) -> Option<usize> {
    const STEP: usize = 0x1_0000;
    let near = near & !(STEP - 1);
    (1..0x7000usize).flat_map(|i| [near.checked_sub(i * STEP), near.checked_add(i * STEP)]).flatten().find_map(|at| {
        // SAFETY: only allocates free memory.
        let p = unsafe { VirtualAlloc(at as *const c_void, size, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) } as usize;
        (p != 0).then_some(p)
    })
}

/// The bytes of the call instruction at `at`, and its target.
pub(crate) fn call(at: usize) -> Option<([u8; 5], usize)> {
    let b = read::<[u8; 5]>(at).filter(|b| b[0] == 0xE8)?;
    Some((b, (at + 5).wrapping_add_signed(i32::from_le_bytes([b[1], b[2], b[3], b[4]]) as isize)))
}

/// Redirects the call at `at` to `to`. Returns the previous target, which is also stored in `was`, so that `to` can
/// call it.
///
/// The bytes of the call may span two aligned 8-byte words, and the title may execute them at any time. The jump to
/// `to` is therefore placed at an address for which only the upper half of the call's relative distance changes: that
/// half lies in one aligned word and is replaced in a single store.
///
/// # Safety
///
/// `at` must be a call in the mapped title whose last two bytes lie in one aligned 8-byte word. `to` must have the
/// signature of the function called there, and this module must stay loaded while the title's code points to it (see
/// unload.rs).
pub(crate) unsafe fn divert(at: usize, to: usize, was: &AtomicUsize) -> Result<usize, String> {
    let (old, goes) = call(at).ok_or("other code there")?;
    let into = goes & 0xFFFF;
    let jump = room_near(at, into + 14).ok_or("no memory near the title")? + into;
    // SAFETY: newly allocated memory; the two bytes belong to one instruction and lie in one aligned 8-byte word.
    unsafe {
        // jmp [rip+0]; the address
        (jump as *mut [u8; 6]).write([0xFF, 0x25, 0, 0, 0, 0]);
        ((jump + 6) as *mut usize).write_unaligned(to);
        let mut before = 0;
        if VirtualProtect(jump as *const c_void, 14, PAGE_EXECUTE_READ, &mut before) == 0 {
            return Err("the jump cannot be made to run".into());
        }
        let far = i32::try_from(jump as isize - (at + 5) as isize).map_err(|_| "too far")?.to_le_bytes();
        if far[..2] != old[1..3] {
            return Err("the jump is not where it should be".into());
        }
        was.store(goes, Release);
        patch(at + 3, &old[3..], &far[2..])?;
    }
    Ok(goes)
}

/// Installs the hooks in the title. On an error, those not yet installed are left out. None of them changes the title's
/// behaviour.
///
/// # Safety
///
/// `base` must be the mapped title of the build that the offsets are for; this module must stay loaded while the
/// title's code points to it (see unload.rs).
pub(crate) unsafe fn install(base: usize) -> Result<(), String> {
    if !found(base) {
        return Err("not the title's image".into());
    }
    let sites = [
        ("vehicle", base + VEHICLE_CALL, vehicle as *const () as usize, &VEHICLE_WAS),
        ("weapon", base + WEAPON_CALL, weapon as *const () as usize, &WEAPON_WAS),
    ];
    // All locations are checked before anything is written.
    let mut calls = Vec::new();
    for (name, at, _, _) in &sites {
        calls.push(call(*at).ok_or_else(|| format!("{name}: other code there"))?);
    }
    let slot = base + APPLY_SLOT;
    let now = read::<usize>(slot).filter(|&f| f == base + APPLY || readable(f, 16)).ok_or("the apply slot is not a function")?;
    let page = page_near(base + VEHICLE_CALL).ok_or("no memory near the title")?;
    unsafe {
        for (i, (_, _, to, _)) in sites.iter().enumerate() {
            let jump = page + i * 16;
            // jmp [rip+0]; the address
            (jump as *mut [u8; 6]).write([0xFF, 0x25, 0, 0, 0, 0]);
            ((jump + 6) as *mut usize).write_unaligned(*to);
        }
        let mut was = 0;
        if VirtualProtect(page as *const c_void, 4096, PAGE_EXECUTE_READ, &mut was) == 0 {
            return Err("the jumps cannot be made to run".into());
        }
        for (i, ((name, at, _, original), (old, goes))) in sites.iter().zip(&calls).enumerate() {
            original.store(*goes, Release);
            let far = i32::try_from((page + i * 16) as isize - (at + 5) as isize).map_err(|_| "too far")?.to_le_bytes();
            patch(*at, old, &[0xE8, far[0], far[1], far[2], far[3]]).map_err(|e| format!("{name}: {e}"))?;
        }
        tracing::info!("title: effects {}", if now == base + APPLY { "the title's own" } else { "already read by the layer" });
        if !redirect(slot, apply as *const () as usize, &APPLY_WAS) {
            return Err("the apply slot cannot be written".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sequence of the title's effects after a vehicle is entered: the start effect lasts until the engine runs.
    #[test]
    fn a_start_lasts_until_the_vehicle_runs() {
        let off = [Some(Trigger::Off); 2];
        let asks = [Some(trigger::STARTING); 2];
        let runs = [Some(Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1])), Some(Trigger::Off)];
        let new = || Mount { since: 1000, asked: false, started: false, ran: false, asking: false };
        let mut car = new();
        assert!(!car.step(1010, &off, 900, false), "not before the title says so: it may be running");
        assert!(car.step(1440, &asks, 900, false) && car.step(4000, &asks, 900, false));
        assert!(car.step(4100, &asks, 900, false));
        assert!(car.step(5160, &off, 5160, false), "a moment's gap between two tries");
        assert!(car.step(5161, &asks, 5160, false));
        assert!(!car.step(5400, &off, 5300, false) && !car.step(5500, &runs, 5300, false));
        assert!(!car.step(5600, &off, 5300, false) && car.ran, "once only");
        let mut quiet = new();
        assert!(!quiet.step(40_000, &off, 900, false) && !quiet.ran, "time alone does not start an engine");
        let mut bike = new();
        assert!(bike.step(1010, &off, 900, true), "the lever is there from mounting on");
        assert!(bike.step(2300, &asks, 900, true) && bike.step(2400, &asks, 900, true), "as often as the player kicks");
        assert!(!bike.step(3800, &off, 3650, true));
        let mut running = new();
        assert!(running.step(1500, &off, 900, true) && !running.step(2600, &runs, 900, true));
        assert!(!new().step(9100, &off, 900, true), "never for ever");
    }

    #[test]
    fn a_layer_with_a_speed_limiter_is_known_by_its_notch() {
        let (notch, off) = (Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 1, 0, 0]), Trigger::Off);
        let of = |replaced, drives, effects: &[Trigger]| {
            let mut limits = Limits { wired: false, notched: [false; 2] };
            effects.iter().for_each(|&effect| limits.step(effect, replaced, drives));
            limits.notched
        };
        let (car, motorcycle, none) = (Some(false), Some(true), [false; 2]);
        assert_eq!([of(true, car, &[trigger::STARTING, off, notch, off]), of(true, car, &[notch, trigger::HOTWIRE, off])], [[true, false]; 2]);
        assert_eq!(of(true, motorcycle, &[off, notch]), [false, true]);
        assert_eq!(of(false, car, &[notch]), none, "the title's own function: a script has requested it");
        assert_eq!([of(true, None, &[notch]), of(true, car, &[trigger::HOTWIRE, off, notch]), of(true, car, &[trigger::STARTING, off])], [none; 3]);
    }

    /// After the last round, R2 gets the click of an empty weapon as soon as the next round would have been ready, and
    /// not before.
    #[test]
    fn an_empty_gun_is_known_as_soon_as_it_could_fire_again() {
        use trigger::group as g;
        for (group, ready) in [(g::PISTOL, 160), (g::SMG, 67), (g::RIFLE, 100), (g::MG, 100), (g::REVOLVER, 450), (g::SHOTGUN, 639), (g::SNIPER, 600), (g::LAUNCHER, 750), (g::REPEATER, 700)] {
            let waits = empty_after(group, 100);
            assert!(waits > ready + ready / 4 && waits <= 1000, "{group:#x}: {waits}");
            assert!(empty_after(group, 36) > ready * 100 / 36, "in slow motion");
        }
        assert_eq!((empty_after(g::PISTOL, 100), empty_after(0, 100), empty_after(g::PISTOL, 0)), (300, 1000, 3000));
    }

    /// The group is sufficient, whatever the native returns; the native is, for a weapon of another group.
    #[test]
    fn a_stun_gun_is_known_by_its_group_or_by_the_native() {
        let game = |stuns: u32, tools: u32| {
            crate::vh::fake::game(Box::new(move |id, cells| match (id, cells) {
                (0xB83C_8C83_6360_98C5, [of]) => Some([u64::from(*of == u64::from(tools)), 0]),
                (0xDC35_5DE1_3BB7_DFB8, [of]) => Some([u64::from(*of == u64::from(stuns)), 0]),
                _ => panic!("{id:x} {cells:?}"),
            }))
        };
        let is = |weapon: (u32, u32), stuns: u32, tools: u32| {
            as_if(false, weapon, [None; 2]);
            let before = stun_gun();
            poll(&game(stuns, tools));
            (before, stun_gun(), tool())
        };
        assert_eq!(is((0xF591_E1D5, trigger::group::STUN_GUN), 0, 0), (true, true, false));
        assert_eq!(is((7, 0x1234), 7, 0), (false, true, false));
        assert_eq!(is((8, trigger::group::PISTOL), 7, 8), (false, false, true));
        assert_eq!(is((9, trigger::group::PISTOL), 7, 8), (false, false, false));
        // Without a weapon nothing is queried.
        assert_eq!(is((0, 0), 0, 0), (false, false, false));
    }

    /// The engine is turned off and started again with the player seated: the title requests a start again, and the
    /// start effect is applied again.
    #[test]
    fn a_start_after_the_engine_was_off() {
        let off = [Some(Trigger::Off); 2];
        let asks = [Some(trigger::STARTING); 2];
        let runs = [Some(Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1])), Some(Trigger::Off)];
        let mut car = Mount { since: 1000, asked: false, started: false, ran: false, asking: false };
        assert!(car.step(1440, &asks, 900, false));
        assert!(!car.step(5400, &off, 5300, false) && !car.step(5500, &runs, 5300, false) && car.started);
        assert!(!car.step(20_000, &off, 19_000, false), "off, and not asked yet");
        assert!(car.step(21_000, &asks, 19_000, false) && car.step(22_000, &asks, 19_000, false));
        assert!(!car.step(23_000, &off, 22_900, false) && !car.step(23_100, &runs, 22_900, false));
        let mut bike = Mount { since: 1000, asked: false, started: true, ran: true, asking: false };
        assert!(bike.step(30_000, &asks, 900, true) && bike.step(30_100, &off, 30_100, true), "the lever stays between kicks");
        assert!(!bike.step(31_000, &runs, 30_100, true));
    }
}
