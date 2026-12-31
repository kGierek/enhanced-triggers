//! Time at which the player flicks away the butt of a cigarette or a joint, for a snap in the right hand
//! (haptics/clicks.rs).
//!
//! The title reports the state of the interaction with an item in the hand; one of these states is that the item is
//! thrown away. The snap occurs only in that state, and not when the butt falls because the player is hit. The time
//! from the beginning of the state to the snap is constant ([`AWAY`]), derived from the title's own sound for it (bank
//! 492), and therefore known in advance, which compensates for the latency of the output. In addition, the item is no
//! longer attached to the player once it has left the hand: if this happens earlier than expected, the snap occurs at
//! that moment, and the observed time applies to the next one.

use std::sync::Mutex;

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::haptics::clicks::flicks;
use crate::haptics::measure;
use crate::vh::Api;

/// Natives:
/// - TASK::GET_ITEM_INTERACTION_STATE (ped) -> hash of the state.
/// - (ped, 0) -> entity: the item of the interaction.
/// - DOES_ENTITY_EXIST (entity) -> bool.
/// - IS_ENTITY_ATTACHED (entity) -> bool.
const STATE: u64 = 0x390A_1492_955C_235D;
const THING: u64 = 0x58EB_2497_FA5F_EFF1;
const EXISTS: u64 = 0xD1F0_E988_2BD4_2914;
const TIED: u64 = 0x40A6_3F48_1195_29C5;

/// States in which a joint (`smoke_joint_discard`, as in watch.rs) and a cigarette are thrown away, and the time from
/// the beginning of the state until the item leaves the hand (s, game time). Derived from the title's sound: it begins
/// at 0.305 and 0.965 s, its click follows 0.017 s later, and it lags 0.070 s behind the event (haptics/small.rs).
const AWAY: [(u32, &str, f32); 2] = [(0x79EE_BF15, "joint", 0.252), (0xF9D1_E8D1, "cigarette", 0.912)];
/// Delay of the snap after that moment (s): the output to the controller is slower than the picture and faster than the
/// title's sound, and the snap is intended to occur between the two. And how long before that moment the snap is
/// scheduled (s): a weaker pulse precedes it (`SET` in haptics/clicks.rs).
const AFTER: f32 = 0.030;
const BEFORE: f32 = 0.040;
/// Maximum deviation of the observed time from [`AWAY`] (s). With a larger one the item was removed for another reason.
const NEAR: f32 = 0.30;
/// Maximum number of log lines.
const LINES: u32 = 60;

struct Smoke {
    state: u32,
    /// Beginning of the state by the game's clock (ms), and its duration at the last check (s).
    since: u32,
    last: f32,
    /// The item, once it has been attached to the player in this state; whether it has left the player, and whether the
    /// snap has been scheduled.
    thing: [u64; 2],
    gone: bool,
    flicked: bool,
    /// Current value of the time for each entry of [`AWAY`] (s).
    takes: [f32; AWAY.len()],
    lines: u32,
}

impl Smoke {
    const NEW: Self = Self { state: 0, since: 0, last: 0.0, thing: [0; 2], gone: false, flicked: false, takes: [AWAY[0].2, AWAY[1].2], lines: 0 };

    /// One frame; `ms`: the game's clock. Returns the delay until the snap (s), once per butt, and a line for the log.
    fn step(&mut self, api: &Api, player: [u64; 2], ms: u32) -> (Option<f32>, Option<String>) {
        let state = api.ask(STATE, &player)[0] as u32;
        let mut says = None;
        if state != self.state {
            if measure::ON && self.lines < LINES {
                says = Some(format!("smoke: state {state:08X} after {:08X}, that was {:.2} s", self.state, f64::from(ms.wrapping_sub(self.since)) / 1000.0));
            }
            (self.state, self.since, self.last, self.thing, self.gone, self.flicked) = (state, ms, 0.0, [0; 2], false, false);
        }
        let Some(i) = AWAY.iter().position(|a| a.0 == state) else { return (None, says) };
        let (now, last) = (ms.wrapping_sub(self.since) as f32 / 1000.0, self.last);
        self.last = now;
        let is = |id: u64, of: [u64; 2]| api.ask(id, &of)[0] & 0xFF != 0;
        let mut leaves = false;
        if [THING, EXISTS, TIED].iter().all(|&id| api.has(id)) && !self.gone {
            if self.thing == [0; 2] {
                let thing = api.ask(THING, &[player[0], player[1], 0]);
                if thing != [0; 2] && is(EXISTS, thing) && is(TIED, thing) {
                    self.thing = thing;
                }
            } else if !(is(EXISTS, self.thing) && is(TIED, self.thing)) {
                (self.gone, leaves) = (true, true);
            }
        }
        let (name, known) = (AWAY[i].1, self.takes[i]);
        if leaves {
            // Midpoint between this check and the previous one.
            let left = 0.5 * (last + now);
            if (left - AWAY[i].2).abs() < NEAR {
                self.takes[i] = left;
            }
            if self.lines < LINES {
                says = Some(format!("smoke: the butt of a {name} has left the hand {left:.2} s after the throw began, expected after {known:.2} s"));
            }
        }
        if self.flicked || !(leaves || now >= known - BEFORE) {
            return (None, says);
        }
        self.flicked = true;
        (Some(if leaves { 0.0 } else { (known + AFTER - now).max(0.0) }), says)
    }
}

/// Called by small.rs in each frame in which this effect is enabled.
pub(crate) fn poll(api: &Api, player: [u64; 2]) {
    static SMOKE: Mutex<Smoke> = Mutex::new(Smoke::NEW);
    if !api.has(STATE) {
        return;
    }
    let mut smoke = SMOKE.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: no preconditions.
    let ms = if api.has(crate::pace::TIMER) { api.ask(crate::pace::TIMER, &[])[0] as u32 } else { unsafe { GetTickCount64() as u32 } };
    let (after, says) = smoke.step(api, player, ms);
    if let Some(after) = after {
        flicks(after);
    }
    if let Some(says) = says {
        smoke.lines += 1;
        tracing::info!("{says}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vh::fake::game;

    const PLAYER: [u64; 2] = [7, 1];
    const BUTT: [u64; 2] = [31, 1];
    const HOLDS: u32 = 0xDAB1_9AE6;

    fn new() -> Smoke {
        Smoke::NEW
    }

    /// The player smokes for 1 s and is then in the state `then` for `lasts` seconds, at 30 FPS. The butt is attached
    /// until the time `tied` after the beginning of that state (None: the title does not report it). Returns the time
    /// of each scheduling and the time of the snap (s after the beginning of the state).
    fn throws(smoke: &mut Smoke, then: u32, lasts: f32, tied: Option<f32>) -> Vec<(f32, f32)> {
        let mut all = vec![];
        for n in 0..(30.0 * (2.0 + lasts)) as u32 {
            let ms = 500_000 + n * 1000 / 30;
            let t = (ms - 500_000) as f32 / 1000.0 - 1.0;
            let state = if t < 0.0 { HOLDS } else if t < lasts { then } else { 0 };
            let api = game(Box::new(move |id, asked| match (id, asked) {
                (STATE, [7, 1]) => Some([state.into(), 0]),
                (THING, [7, 1, 0]) => Some(if tied.is_some() && state != 0 { BUTT } else { [0; 2] }),
                (EXISTS, [31, 1]) => Some([1, 0]),
                (TIED, [31, 1]) => Some([u64::from(tied.is_some_and(|until| t < until)), 0]),
                _ => panic!("{id:x} {asked:?}"),
            }));
            if let Some(after) = smoke.step(&api, PLAYER, ms).0 {
                all.push((t, t + after));
            }
        }
        all
    }

    /// One snap per butt, scheduled in advance and for the exact time, regardless of the frame times.
    #[test]
    fn it_snaps_once_and_in_time() {
        for (state, _, takes) in AWAY {
            for tied in [None, Some(takes + 0.01)] {
                let all = throws(&mut new(), state, 1.5, tied);
                assert!(all.len() == 1 && all[0].0 < takes && (all[0].1 - takes - AFTER).abs() < 0.002, "{all:?}");
            }
        }
    }

    /// The butt leaves the hand earlier than expected: the snap occurs at once, and the next one is on time.
    #[test]
    fn a_butt_that_leaves_the_hand_early_snaps_at_once() {
        let mut smoke = new();
        let (first, then) = (throws(&mut smoke, AWAY[1].0, 1.5, Some(0.75)), throws(&mut smoke, AWAY[1].0, 1.5, Some(0.75)));
        assert!(first.len() == 1 && (0.75..0.79).contains(&first[0].0) && first[0].0 == first[0].1, "{first:?}");
        assert!(then.len() == 1 && then[0].0 < 0.75 && (then[0].1 - 0.75 - AFTER).abs() < 0.02, "{then:?}");
        // Later than expected: the next one uses that time. Much later: the item was removed for another reason.
        let mut smoke = new();
        let later = |smoke: &mut Smoke, tied: f32| throws(smoke, AWAY[0].0, 1.5, Some(tied))[0].1 - AFTER;
        assert!((later(&mut smoke, 0.35) - 0.252).abs() < 0.002 && (later(&mut smoke, 1.2) - 0.35).abs() < 0.02 && (later(&mut smoke, 1.2) - 0.35).abs() < 0.02);
    }

    /// Interrupted before the throw, or while smoking: the butt falls without a snap.
    #[test]
    fn what_falls_is_not_flicked() {
        assert!(throws(&mut new(), AWAY[1].0, 0.5, Some(9.0)).is_empty());
        assert!(throws(&mut new(), 0x268B_2F28, 1.5, Some(0.4)).is_empty());
        assert!(throws(&mut new(), 0, 1.5, None).is_empty());
    }
}
