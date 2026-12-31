//! A note, a sign or a picture at which the player looks closely with L2. With a gun in hand the title keeps the effects of aiming on
//! L2 and R2 there, although L2 does not aim. Both triggers are free then.
//!
//! The title reports that the player looks, but not that its prompt is shown, and the resistance is on L2 before it is pressed. The
//! triggers therefore stay free near the place from which the player has looked, until a round is fired or the player moves away.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use crate::falls::{PEOPLE, one};
use crate::ground::player_ped;
use crate::haptics::measure;
use crate::vh::Api;

/// VI_IS_PLAYER_IN_AMBIENT_INSPECT (player) -> bool.
const INSPECTS: u64 = 0x07A9_8578_D6B1_A671;
/// State name of the interaction with the object that the title runs for a moment as the player begins to look (animals.rs).
const LOOKS: u32 = 0xD614_6CF3;
/// The triggers stay free within this distance of the place from which the player has looked (m).
const NEAR: f32 = 1.3;

type Place = [f32; 3];

static FREE: AtomicBool = AtomicBool::new(false);

/// Whether L2 looks at something instead of aiming.
pub(crate) fn looks() -> bool {
    FREE.load(Relaxed)
}

/// What the title reports in a frame.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Now {
    looks: bool,
    at: Option<Place>,
    /// Number of rounds fired so far.
    rounds: u32,
}

/// The place from which the player has looked last, and the number of rounds at that time.
#[derive(Clone, Copy, Default)]
struct Inspect(Option<(Place, u32)>);

impl Inspect {
    const NEW: Self = Self(None);

    /// Returns whether the triggers are free.
    fn step(&mut self, now: Now) -> bool {
        if now.looks {
            self.0 = now.at.map(|at| (at, now.rounds));
        }
        let near = |from: Place| now.at.is_some_and(|at| (0..3).map(|i| (at[i] - from[i]).powi(2)).sum::<f32>().sqrt() < NEAR);
        self.0 = self.0.filter(|(from, rounds)| near(*from) && *rounds == now.rounds);
        now.looks || self.0.is_some()
    }
}

/// Called by the script in each frame. `gun`: one is in the player's hand, and the player is on foot.
pub(crate) fn poll(api: &Api, gun: bool) {
    static STATE: Mutex<Inspect> = Mutex::new(Inspect::NEW);
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if !gun {
        // The place is kept: the player may put the gun away and take it out again.
        return FREE.store(false, Relaxed);
    }
    let base = crate::title::base();
    let reported = api.has(INSPECTS) && api.ask(INSPECTS, &[0])[0] & 0xFF != 0;
    let begins = base != 0 && crate::animals::interaction(base).is_some_and(|i| i.state == LOOKS);
    let at = (base != 0).then(|| Some(one(player_ped(base)?, PEOPLE)?.place)).flatten();
    let free = state.step(Now { looks: reported || begins, at, rounds: crate::shot::rounds() });
    let was = FREE.swap(free, Relaxed);
    if measure::ON {
        tells(api, [reported, begins, free, was]);
    }
}

/// Diagnostic builds: logs each change, with what the title reports about aiming at that time.
fn tells(api: &Api, [reported, begins, free, was]: [bool; 4]) {
    /// IS_PLAYER_FREE_AIMING (player), VI_IS_PED_AIMING and VI_IS_PED_AIMING_WEAPON (ped) -> bool.
    const AIMS: [u64; 3] = [0xB41E_3162_6C90_6982, 0x4A30_2195_3243_129D, 0xFD2A_24DE_2B00_8690];
    static LAST: AtomicU32 = AtomicU32::new(0);
    static LINES: AtomicU32 = AtomicU32::new(0);
    let bits = u32::from(reported) | u32::from(begins) << 1 | u32::from(free) << 2;
    if LAST.swap(bits, Relaxed) == bits || LINES.fetch_add(1, Relaxed) >= 80 {
        return;
    }
    let player = api.ask(crate::ammo::PLAYER_PED_ID, &[]);
    let aims = [0, 1, 2].map(|i| api.has(AIMS[i]).then(|| api.ask(AIMS[i], if i == 0 { &[0] } else { &player })[0] & 0xFF != 0));
    tracing::info!("TEST inspect: by the title {reported} (there: {}), begins {begins}; the triggers are free {was} -> {free}; L2 at {}; it aims {aims:?}", api.has(INSPECTS), crate::pad::for_triggers().1[0]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_triggers_stay_free_near_the_note() {
        let mut state = Inspect::NEW;
        let mut at = |looks: bool, x: f32, rounds: u32| state.step(Now { looks, at: Some([x, 5.0, 1.0]), rounds });
        assert!(!at(false, 0.0, 7));
        assert!(at(true, 0.0, 7) && at(false, 0.2, 7) && at(false, 1.2, 7));
        // Away from it, and back again without having looked.
        assert!(!at(false, 1.4, 7) && !at(false, 0.0, 7));
        // A round is fired there.
        assert!(at(true, 0.0, 7) && at(false, 0.0, 7) && !at(false, 0.0, 8) && !at(false, 0.0, 8));
        assert!(at(true, 0.0, 8) && at(false, 0.0, 8));
    }

    #[test]
    fn without_a_position_only_the_look_itself_counts() {
        let mut state = Inspect::NEW;
        let mut at = |looks| state.step(Now { looks, at: None, rounds: 0 });
        assert!(at(true) && !at(false) && at(true));
    }
}
