//! The rounds for the weapon in hand. The title lets R2 go alike while a weapon
//! loads, between a shotgun's shots and when nothing is left at all; only the
//! rounds tell those apart. The native counts what is carried, not what is
//! loaded (his log: it fires with 0 carried), and another says whether the
//! player is loading.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::vh::Api;

pub(crate) const PLAYER_PED_ID: u64 = 0x6471_F11F_F69D_8A77;
const AMMO_TYPE: u64 = 0xCD94_608B_8015_2C74;
const AMMO_BY_TYPE: u64 = 0xAA86_B93E_C62D_DFCE;
const IS_PED_RELOADING: u64 = 0x739B_A6AE_DB4E_FF39;
const IS_PED_SHOOTING: u64 = 0x32F8_0E5E_CB9E_97D7;

/// Nothing carried and nothing being loaded, as last read, and when.
static NOTHING: AtomicBool = AtomicBool::new(false);
static READ_AT: AtomicU64 = AtomicU64::new(0);
/// Whether the player's ped is firing now, as the title's own native says.
static SHOOTING: AtomicBool = AtomicBool::new(false);
/// Semi-auto and single-shot single kick, and a three-round burst's start.
static SINGLE_UNTIL: AtomicU64 = AtomicU64::new(0);
static BURST_AT: AtomicU64 = AtomicU64::new(0);
const KICK_MS: u64 = 55;
const BURST_STEP_MS: u64 = 100;
const BURST_DEBOUNCE_MS: u64 = 250;

pub(crate) fn shooting() -> bool {
    SHOOTING.load(Relaxed)
}

/// Whether a semi-auto or single-shot weapon's one kick is on now.
pub(crate) fn single_pulse(now: u64) -> bool {
    let until = SINGLE_UNTIL.load(Relaxed);
    until != 0 && now < until
}

/// Whether a three-round burst's 10 Hz kicks (three of them) are on now.
pub(crate) fn burst_pulse(now: u64) -> bool {
    let start = BURST_AT.load(Relaxed);
    if start == 0 {
        return false;
    }
    let dt = now.wrapping_sub(start);
    (0..3).any(|i| {
        let at = i * BURST_STEP_MS;
        dt >= at && dt < at + KICK_MS
    })
}

/// Whether nothing is carried and nothing is being loaded; `None` when the
/// natives have not told lately (not a gun, or the layer has not got them).
pub(crate) fn nothing_left(at: u64) -> Option<bool> {
    (at.wrapping_sub(READ_AT.load(Relaxed)) < 500).then(|| NOTHING.load(Relaxed))
}

/// From the script, each frame.
pub(crate) fn poll(api: &Api, weapon: u32, gun: bool) {
    let mode = if gun { crate::weapon_catalog::mode_of(weapon, crate::title::group()) } else { None };
    let shooting_now = gun && shooting_native(api);
    let was = SHOOTING.swap(shooting_now, Relaxed);
    let now = unsafe { GetTickCount64() };
    if shooting_now
        && !was
        && crate::settings::options().weapon_fire_preset
    {
        match mode {
            Some(crate::weapon_catalog::FireMode::SemiAuto | crate::weapon_catalog::FireMode::Manual) => {
                SINGLE_UNTIL.store(now + KICK_MS, Relaxed);
            }
            Some(crate::weapon_catalog::FireMode::Burst) => {
                let last = BURST_AT.load(Relaxed);
                if last == 0 || now.wrapping_sub(last) >= BURST_DEBOUNCE_MS {
                    BURST_AT.store(now, Relaxed);
                }
            }
            _ => {}
        }
    }
    /// Lines, the weapon, whether there were spare rounds and whether it loaded.
    static LAST: Mutex<(u32, u32, bool, bool)> = Mutex::new((0, 0, false, false));
    if !gun || ![PLAYER_PED_ID, AMMO_TYPE, AMMO_BY_TYPE, IS_PED_RELOADING].iter().all(|&id| api.has(id)) {
        return;
    }
    let [a, b] = api.ask(PLAYER_PED_ID, &[]);
    if a == 0 && b == 0 {
        return;
    }
    let kind = api.ask(AMMO_TYPE, &[a, b, u64::from(weapon)])[0] as u32;
    if kind == 0 {
        return;
    }
    let spare = api.ask(AMMO_BY_TYPE, &[a, b, u64::from(kind)])[0] as i32;
    let loading = api.ask(IS_PED_RELOADING, &[a, b])[0] & 0xFF != 0;
    NOTHING.store(spare <= 0 && !loading, Relaxed);
    // SAFETY: a plain query.
    READ_AT.store(unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }, Relaxed);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.0 < 300 && (last.1, last.2, last.3) != (weapon, spare > 0, loading) {
        last.0 += 1;
        (last.1, last.2, last.3) = (weapon, spare > 0, loading);
        tracing::info!("ammo: weapon {weapon:#010x}, {spare} spare{}", if loading { ", loading" } else { "" });
    }
}

/// Whether the player's ped is firing, as the title's own native says.
fn shooting_native(api: &Api) -> bool {
    if !api.has(IS_PED_SHOOTING) {
        return false;
    }
    let [a, b] = api.ask(PLAYER_PED_ID, &[]);
    (a != 0 || b != 0) && api.ask(IS_PED_SHOOTING, &[a, b])[0] & 0xFF != 0
}
