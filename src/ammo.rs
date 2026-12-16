//! The spare rounds for the weapon in hand, for the log only: the native counts
//! what is carried, not what is loaded, so nothing left there does not mean an
//! empty weapon. That the title tells itself: it lets R2 go (see `title.rs`).

use std::sync::Mutex;

use crate::vh::Api;

pub(crate) const PLAYER_PED_ID: u64 = 0x6471_F11F_F69D_8A77;
const AMMO_TYPE: u64 = 0xCD94_608B_8015_2C74;
const AMMO_BY_TYPE: u64 = 0xAA86_B93E_C62D_DFCE;

/// From the script, each frame.
pub(crate) fn poll(api: &Api, weapon: u32, gun: bool) {
    /// Turns, lines, the weapon and whether there were spare rounds.
    static LAST: Mutex<(u32, u32, u32, bool)> = Mutex::new((0, 0, 0, false));
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    last.0 = last.0.wrapping_add(1);
    if last.0 % 6 != 0 || !gun || last.1 >= 300 || ![PLAYER_PED_ID, AMMO_TYPE, AMMO_BY_TYPE].iter().all(|&id| api.has(id)) {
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
    if (last.2, last.3) != (weapon, spare > 0) {
        last.1 += 1;
        (last.2, last.3) = (weapon, spare > 0);
        tracing::info!("ammo: weapon {weapon:#010x}, {spare} spare");
    }
}
