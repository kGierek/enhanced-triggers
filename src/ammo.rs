//! Ammunition for the weapon in hand. The title releases R2 in the same way while a weapon
//! reloads, between a shotgun's shots and when no ammunition is left; only the round count
//! distinguishes these cases. The native counts carried rounds, not loaded ones (from an
//! in-game log: a weapon fires with 0 carried), and another native reports whether the
//! player is reloading.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use crate::vh::Api;

pub(crate) const PLAYER_PED_ID: u64 = 0x6471_F11F_F69D_8A77;
const AMMO_TYPE: u64 = 0xCD94_608B_8015_2C74;
const AMMO_BY_TYPE: u64 = 0xAA86_B93E_C62D_DFCE;
const IS_PED_RELOADING: u64 = 0x739B_A6AE_DB4E_FF39;

/// Nothing carried and nothing being loaded, as last read, and when.
static NOTHING: AtomicBool = AtomicBool::new(false);
static READ_AT: AtomicU64 = AtomicU64::new(0);

/// Whether nothing is carried and nothing is being loaded; `None` when the
/// natives have not told lately (not a gun, or the layer has not got them).
pub(crate) fn nothing_left(at: u64) -> Option<bool> {
    (at.wrapping_sub(READ_AT.load(Relaxed)) < 500).then(|| NOTHING.load(Relaxed))
}

/// From the script, each frame.
pub(crate) fn poll(api: &Api, weapon: u32, gun: bool) {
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
