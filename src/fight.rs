//! Whether the player is in a fight, for effects that must not be felt in one: rain and snow (rain.rs). Signs of a
//! fight are aiming a gun, a recent shot, melee combat, a loss of health, or a ped nearby that attacks the player. The
//! title is queried several times per second, and only while an effect needs the result. The fight ends some seconds
//! after the last sign, so that it continues while the player reloads or is behind a wall.

use std::time::Duration;

use crate::ammo::PLAYER_PED_ID;
use crate::trigger::group;
use crate::vh::Api;

/// IS_PED_IN_MELEE_COMBAT (ped) -> bool (steps.rs); GET_ENTITY_HEALTH (entity) -> int (watch.rs); GET_CONTROL_NORMAL
/// (pad 0, control) -> float, and INPUT_AIM (shot.rs).
const STRIKES: u64 = 0xE152_AEA6_B1DF_64D3;
const HEALTH: u64 = 0x158C_3F08_7DC9_7878;
const NORMAL: u64 = 0xACD8_4A9C_13C3_6472;
const AIM: u64 = 0xF84F_A74F;
/// TIME_SINCE_PED_LAST_SHOT (ped) -> float: seconds since the ped last fired, 0 where that is not known.
const FIRED: u64 = 0x38D4_FA96_D7A2_C93A;
/// COUNT_PEDS_IN_COMBAT_WITH_TARGET_WITHIN_RADIUS (target, position, radius (m), 0: any type of ped) -> int: number of
/// peds within the radius that attack the player. The title iterates over a list of at most 64 peds for it (build
/// 1.0.2.1).
const PURSUES_PLAYER: u64 = 0xF54F_F834_CC94_C2DF;
const COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
const NEAR: f32 = 60.0;
/// Interval of that query (ms); all others are made on every check.
const EVERY: u64 = 500;
/// Time from the last sign of a fight to its end (ms).
const OVER: u64 = 4000;

pub(crate) struct Fight {
    /// Time of the last sign of a fight (ms).
    last: Option<u64>,
    /// The player's ped (Jason or Lucia), and its health at the last check.
    was: Option<([u64; 2], i32)>,
    asked: u64,
}

impl Fight {
    pub(crate) const NEW: Self = Self { last: None, was: None, asked: 0 };

    /// Called several times per second; returns whether the player is in a fight. `at`: the time (ms); `sits`: in a
    /// vehicle, where L2 has another function.
    pub(crate) fn look(&mut self, api: &Api, at: u64, sits: bool) -> bool {
        if self.there(api, at, sits) {
            self.last = Some(at);
        }
        self.last.is_some_and(|last| at.saturating_sub(last) < OVER)
    }

    /// Whether there is a sign of a fight at this moment.
    fn there(&mut self, api: &Api, at: u64, sits: bool) -> bool {
        let ask = |id: u64, cells: &[u64]| if api.has(id) { api.ask(id, cells)[0] } else { 0 };
        let me = if api.has(PLAYER_PED_ID) { api.ask(PLAYER_PED_ID, &[]) } else { [0; 2] };
        if me == [0; 2] {
            return false;
        }
        // Less health than at the last check, with the same ped: the player has been hurt. Dead or not loaded yet, the
        // ped has a health of 0.
        let health = ask(HEALTH, &me) as i32;
        let hurt = self.was.replace((me, health)).is_some_and(|(who, was)| who == me && 0 < health && health < was);
        let fired = |ago: f32| ago > 0.0 && ago < OVER as f32 / 1000.0;
        let weapon = crate::title::gun().1 || crate::title::group() == group::THROWN;
        if hurt
            || crate::shot::last_round().is_some_and(|(ago, _)| ago < Duration::from_millis(OVER))
            || fired(f32::from_bits(ask(FIRED, &me) as u32))
            || !sits && weapon && f32::from_bits(ask(NORMAL, &[0, AIM]) as u32) > 0.0
            || ask(STRIKES, &me) & 0xFF != 0
        {
            return true;
        }
        if at.saturating_sub(self.asked) < EVERY || !api.has(COORDS) {
            return false;
        }
        self.asked = at;
        let [xy, z] = api.ask(COORDS, &[me[0], me[1], 1]);
        (ask(PURSUES_PLAYER, &[me[0], me[1], xy, z, NEAR.to_bits().into(), 0]) as i32) > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    #[test]
    fn a_fight_lasts_for_some_seconds_after_its_last_event() {
        // The title's answers: health, seconds since the last shot, whether L2 aims, whether there is melee combat, and
        // the number of attackers.
        static SAYS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
        static WHO: AtomicU64 = AtomicU64::new(7);
        let says = |n: usize| Some([SAYS[n].load(Relaxed), 0]);
        let api = crate::vh::fake::game(Box::new(move |id, cells| match id {
            PLAYER_PED_ID => Some([WHO.load(Relaxed), 1]),
            HEALTH => says(0),
            FIRED => says(1),
            NORMAL if cells == [0, AIM] => says(2),
            STRIKES => says(3),
            COORDS => Some([u64::from(3f32.to_bits()), u64::from(9f32.to_bits())]),
            PURSUES_PLAYER => {
                assert_eq!(cells[2..], [u64::from(3f32.to_bits()), u64::from(9f32.to_bits()), u64::from(60f32.to_bits()), 0]);
                says(4)
            }
            _ => None,
        }));
        let put = |n: usize, is: u64| SAYS[n].store(is, Relaxed);
        crate::title::as_if(false, (0, 0), [None; 2]);
        // A round fired by another test can still count as recent.
        while crate::shot::last_round().is_some_and(|(ago, _)| ago < Duration::from_millis(OVER)) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let (mut fight, mut at) = (Fight::NEW, 100_000u64);
        // Duration of the fight (s) within the next ten seconds.
        let mut goes = |sits: bool| {
            let looks = (0..100).filter(|_| { at += 100; fight.look(&api, at, sits) }).count();
            looks as f32 / 10.0
        };
        put(0, 200);
        assert_eq!(goes(false), 0.0, "the player stands");
        // The player is hurt; recovers; is switched to a ped with less health; dies; and respawns.
        put(0, 180);
        assert_eq!(goes(false), 4.0);
        put(0, 200);
        assert_eq!(goes(false), 0.0);
        (put(0, 150), WHO.store(9, Relaxed));
        assert_eq!(goes(false), 0.0);
        put(0, 0);
        assert_eq!(goes(false), 0.0);
        put(0, 200);
        assert_eq!(goes(false), 0.0);
        // The last shot was recent, long ago, or is not known.
        for (ago, is) in [(0.2f32, 10.0), (3.9, 10.0), (4.5, 0.0), (0.0, 0.0), (f32::NAN, 0.0)] {
            put(1, ago.to_bits().into());
            assert_eq!(goes(false), is, "{ago}");
            put(1, 0);
            goes(false);
        }
        // L2 aims with a gun or a grenade in hand. Unarmed or with a melee weapon it only focuses on a ped, and in a
        // vehicle it is the brake.
        put(2, 1f32.to_bits().into());
        for (weapon, sits, is) in [((0, 0), false, 0.0), ((5, group::PISTOL), false, 10.0), ((5, group::THROWN), false, 10.0), ((5, group::MELEE), false, 0.0), ((5, group::PISTOL), true, 0.0)] {
            crate::title::as_if(false, weapon, [None; 2]);
            assert_eq!(goes(sits), is, "{weapon:?} {sits}");
            crate::title::as_if(false, (0, 0), [None; 2]);
            goes(false);
        }
        put(2, 0);
        // Melee combat; and an attacker, which is queried less often.
        for n in [3, 4] {
            put(n, 1);
            assert!(goes(false) > 9.4, "{n}");
            put(n, 0);
            assert!((3.4..=4.1).contains(&goes(false)));
            assert_eq!(goes(false), 0.0);
        }
    }
}
