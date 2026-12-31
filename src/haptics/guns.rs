//! Strengths of the kinds of guns. They apply to both forms in which a shot is felt, in addition to the strength of each
//! form: to the title's own shot sounds (kinds.rs) and to the recoil (recoil.rs).
//!
//! The recoil receives the weapon group with each round. The title's shot sounds do not contain it. They begin 70 to
//! 350 ms after their round, and are attributed to the player's last round, or to the gun in hand if the last round was
//! not shortly before. This is determined once for each sound, as it begins. A vehicle's own guns are not in the
//! player's hand and belong to no kind.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use super::heard::SOURCES;
use super::kinds::Kind;
use super::recoil::micros;
use crate::trigger::group;

/// Number of kinds.
pub(crate) const GUNS: usize = 8;

/// The kind of a weapon group: its place among the options (settings.rs). [`GUNS`]: any other weapon, whose strength is
/// always 1.
pub(super) fn kind(group: u32) -> u8 {
    match group {
        group::PISTOL => 0,
        group::REVOLVER => 1,
        group::SMG => 2,
        group::RIFLE | group::REPEATER => 3,
        group::MG | group::HEAVY => 4,
        group::SHOTGUN => 5,
        group::SNIPER => 6,
        group::LAUNCHER => 7,
        _ => GUNS as u8,
    }
}

/// Strength of a kind: 1 is 100%, 0 is off.
pub(super) fn strength(kind: u8) -> f32 {
    crate::settings::haptics_gun(kind.into())
}

/// The kind of the gun in hand.
fn held() -> u8 {
    if crate::title::tool() { GUNS as u8 } else { kind(crate::title::group()) }
}

/// Strength of the gun in hand.
pub(super) fn in_hand() -> f32 {
    strength(held())
}

// ---- The title's shot sounds -----------------------------------------------

/// The player's last round: its time (µs, see [`micros`], upper 56 bits) and the kind of its gun (lower 8 bits). 0: none.
static LAST: AtomicU64 = AtomicU64::new(0);

/// A shot sound that begins within this time after a round (µs) is attributed to it.
const ITS_OWN: u64 = 500_000;

/// Whether the rounds of all guns have to be detected, not only those of automatic weapons.
pub(crate) fn counts() -> bool {
    super::plays() && crate::settings::haptics_each_gun()
}

/// Called by the script in the frame in which a gun of this weapon group, in the player's hand, fires a round.
pub(crate) fn round(group: u32) {
    LAST.store(micros() << 8 | u64::from(kind(group)), Relaxed);
}

/// The kind of gun that a shot sound beginning at `now` belongs to.
fn fired(now: u64) -> u8 {
    let last = LAST.load(Relaxed);
    if last != 0 && now.saturating_sub(last >> 8) < ITS_OWN { last as u8 } else { held() }
}

/// Factor for the sound that each source of the title's mixer plays (`f32` bits). Used on the mixer thread only.
static SHARES: [AtomicU32; SOURCES] = [const { AtomicU32::new(1.0f32.to_bits()) }; SOURCES];

/// Called by kinds.rs when the source `id` begins a sound of the kind `sound`.
pub(super) fn begins(id: u16, sound: Kind) {
    if let Some(share) = SHARES.get(usize::from(id)) {
        let is = if sound == Kind::Shots { strength(fired(micros())) } else { 1.0 };
        share.store(is.to_bits(), Relaxed);
    }
}

/// Factor for the sound that the source `id` plays.
pub(super) fn share(id: u16) -> f32 {
    SHARES.get(usize::from(id)).map_or(1.0, |share| f32::from_bits(share.load(Relaxed)))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::settings;
    use crate::title::as_if;

    /// Discards the last round, and leaves the player without a weapon.
    pub(in super::super) fn unarmed() {
        LAST.store(0, Relaxed);
        as_if(false, (0, 0), [None; 2]);
    }

    /// The groups in the order of the options.
    const GROUPS: [&[u32]; GUNS] = [
        &[group::PISTOL], &[group::REVOLVER], &[group::SMG], &[group::RIFLE, group::REPEATER], &[group::MG, group::HEAVY], &[group::SHOTGUN], &[group::SNIPER],
        &[group::LAUNCHER],
    ];
    const NO_GUNS: [u32; 5] = [0, group::THROWN, group::MELEE, 0xC715_F939, 0x1234];

    #[test]
    fn each_weapon_group_has_the_strength_of_its_kind() {
        settings::reset();
        let all = || GROUPS.map(|groups| groups.iter().map(|&g| strength(kind(g))).collect::<Vec<_>>());
        let others = || NO_GUNS.map(|g| strength(kind(g)));
        // The switch is off: the strengths are kept but not applied.
        for (n, group) in GROUPS.iter().enumerate() {
            settings::set(settings::HAPTICS_SHOTS_PISTOLS + n, 2 * n as u8);
            assert!(group.iter().all(|&g| usize::from(kind(g)) == n));
        }
        assert!(all().iter().flatten().chain(&others()).all(|&s| s == 1.0) && !counts());
        settings::set(settings::HAPTICS_SHOTS_EACH, 1);
        for (n, of) in all().iter().enumerate() {
            assert!(of.iter().all(|&s| s == 2.0 * n as f32 / 20.0), "{n}: {of:?}");
        }
        assert_eq!(others(), [1.0; 5]);
        settings::reset();
    }

    /// The rounds of another gun do not change a sound that has begun.
    #[test]
    fn a_shot_sound_belongs_to_the_last_round_or_to_the_gun_in_hand() {
        const ID: u16 = 3000;
        settings::reset();
        unarmed();
        settings::read_for_tests("haptics_shots_each = on\r\nhaptics_shots_pistols = 50%\r\nhaptics_shots_rifles = off\r\nhaptics_shots_smgs = 200%\r\n");
        let now = |sound: Kind| { begins(ID, sound); share(ID) };
        assert_eq!((now(Kind::Shots), in_hand()), (1.0, 1.0), "without a weapon, as with a vehicle's own guns");
        as_if(true, (7, group::PISTOL), [None; 2]);
        assert_eq!((now(Kind::Shots), in_hand(), now(Kind::Explosions), now(Kind::Handling)), (0.5, 0.5, 1.0, 1.0));
        // An automatic pistol is a pistol, although R2 has the effects of a submachine gun with it.
        as_if(false, (crate::trigger::K17, group::PISTOL), [None; 2]);
        assert_eq!((crate::title::r2_group(), in_hand()), (group::SMG, 0.5));
        round(group::RIFLE);
        assert_eq!((now(Kind::Shots), in_hand()), (0.0, 0.5));
        round(group::SMG);
        assert_eq!((share(ID), now(Kind::Shots)), (0.0, 2.0));
        let at = LAST.load(Relaxed) >> 8;
        assert_eq!([0, 350_000, 499_999, 500_000].map(|later| strength(fired(at + later))), [2.0, 2.0, 2.0, 0.5]);
        round(group::THROWN);
        assert_eq!(now(Kind::Shots), 1.0);
        // An id beyond the table.
        begins(SOURCES as u16, Kind::Shots);
        assert_eq!(share(SOURCES as u16), 1.0);
        begins(ID, Kind::Other);
        unarmed();
        settings::reset();
    }
}
