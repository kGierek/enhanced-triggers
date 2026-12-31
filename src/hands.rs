//! Jason and Lucia holding hands, which they do for as long as R2 is held. The title has no trigger effect for this and
//! does not report the state. It is inferred from the tasks of the player's ped, the distance between the two
//! characters and R2.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ammo::PLAYER_PED_ID;
use crate::vh::Api;

/// GET_IS_TASK_ACTIVE (ped, task) -> bool.
const TASK_ACTIVE: u64 = 0x3855_BEAA_4F89_FCCE;
/// PLAYER::_GET_PARTNER_PED () -> ped (name from VISE's list).
const PARTNER: u64 = 0xDA47_D31E_9BE2_9968;
/// GET_ENTITY_COORDS (entity, bool) -> vector.
const COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
/// Tasks of the player's ped: on foot; and the one of free hands. The latter is not active while the player holds the
/// other character's hand, and is active again after the release (measured).
const ON_FOOT: u64 = 16;
const HANDS_FREE: u64 = 19;
/// Maximum distance between the two characters (m). The second value applies once they are beside each other: they walk
/// about 2 m apart, so a single limit would switch the state on and off repeatedly.
const NEAR: [f32; 2] = [2.0, 3.0];
/// R2 counts as pulled above this position (0 to 255).
const HELD: u8 = 20;
const EVERY: u64 = 50;
/// How long the last result stays valid (ms). While they walk, the game may not report the other character for about
/// 0.35 s (measured), and in the pause menu the script is suspended.
const FRESH: u64 = 500;

/// [`HANDS_FREE`] ends at most this long after R2 is pulled (ms). If it is still active after that, R2 is used for
/// something else.
const SLOW: u64 = 1000;

/// When the player was last beside the other character with empty hands (0: not at present); and since when they have
/// been holding hands (0: they are not).
static BESIDE: AtomicU64 = AtomicU64::new(0);
static SINCE: AtomicU64 = AtomicU64::new(0);
/// When they last stopped holding hands.
static ENDED: AtomicU64 = AtomicU64::new(0);
/// Start of the last hold; kept after its end.
static LAST: AtomicU64 = AtomicU64::new(0);

fn ticks() -> u64 {
    // SAFETY: only reads the clock.
    unsafe { GetTickCount64() }
}

/// Whether R2 is used for holding hands, and whether they are holding hands. The former is already the case when they
/// are beside each other before R2 is pulled, so that the effect is in place in time: in this situation, R2 always
/// takes the other's hand. `was`: the previous state; `apart`: distance (m); `pulled_for`: for how long R2 has been
/// pulled (ms).
fn step(was: bool, on_foot: bool, hands_free: bool, apart: f32, pulled_for: Option<u64>) -> (bool, bool) {
    let beside = on_foot && apart <= NEAR[usize::from(was)];
    let other = hands_free && pulled_for.is_some_and(|ms| ms > SLOW);
    (beside && !other, beside && !hands_free && pulled_for.is_some())
}

/// Heartbeat: two short beats, then a pause.
pub(crate) fn beats(ms: u64) -> bool {
    matches!(ms % 1000, 0..=99 | 280..=379)
}

/// For how long they have been holding hands (ms). None: they are not.
pub(crate) fn held() -> Option<u64> {
    let (at, seen, since) = (ticks(), BESIDE.load(Relaxed), SINCE.load(Relaxed));
    (seen != 0 && at.saturating_sub(seen) < FRESH && since != 0).then(|| at.saturating_sub(since))
}

/// Time in which the hearts of the light bar fade out after they have let go (ms).
const FADES: u64 = 800;

/// For the hearts of the light bar: the time since they took each other's hand (ms), so that they coincide with the heart in
/// R2, and the progress of their fade-out in tenths. None: neither.
pub(crate) fn hearts() -> Option<(u64, u8)> {
    let (at, from, ended) = (ticks(), LAST.load(Relaxed), ENDED.load(Relaxed));
    let ago = at.saturating_sub(ended);
    held().map(|ms| (ms, 0)).or_else(|| (from != 0 && ended > from && ago < FADES).then(|| (at.saturating_sub(from), (10 * ago / FADES) as u8)))
}

/// The hold, given by its start time, in which the hands can meet now. They meet about a second after R2 is pulled,
/// even if R2 is released shortly before that (measured).
pub(crate) fn meet() -> Option<u64> {
    let hold = LAST.load(Relaxed);
    (hold != 0 && (held().is_some() || ticks().saturating_sub(ENDED.load(Relaxed)) < 300)).then_some(hold)
}

/// Tests only: they have been holding hands since then, or are not holding hands.
#[cfg(test)]
pub(crate) fn holds(since: Option<u64>) {
    let since = since.unwrap_or(0);
    [&LAST, &SINCE].iter().for_each(|s| s.store(since, Relaxed));
    BESIDE.store(if since != 0 { ticks() } else { 0 }, Relaxed);
}

/// Whether they are holding hands, or were shortly before: the title's sound for the release begins up to a second
/// later.
pub(crate) fn lately() -> bool {
    held().is_some() || ticks().saturating_sub(ENDED.load(Relaxed)) < 1500
}

/// Whether R2 is used for holding hands now, and whether the heartbeat is active at this moment. While L1 is held
/// (weapon wheel, prompts for the other character), only if they are holding hands already.
pub(crate) fn now(wheel: bool, pulls: [u8; 2]) -> (bool, bool) {
    felt(ticks(), BESIDE.load(Relaxed), SINCE.load(Relaxed), wheel, pulls[1])
}

fn felt(at: u64, seen: u64, since: u64, wheel: bool, r2: u8) -> (bool, bool) {
    let beside = seen != 0 && at.saturating_sub(seen) < FRESH;
    let hold = beside && since != 0 && r2 > HELD;
    (hold || beside && !wheel, hold && beats(at.saturating_sub(since)))
}

/// Called by the script each frame.
pub(crate) fn poll(api: &Api, weapon: u32, driving: bool) {
    static ASKED: AtomicU64 = AtomicU64::new(0);
    static PULLED: AtomicU64 = AtomicU64::new(0);
    static SAID: AtomicU32 = AtomicU32::new(0);
    let said = || SAID.fetch_add(1, Relaxed) < 200;
    let at = ticks();
    let pulled = crate::pad::for_triggers().1[1] > HELD;
    let from = if !pulled { 0 } else { match PULLED.load(Relaxed) { 0 => at, from => from } };
    PULLED.store(from, Relaxed);
    // Ends the hold. `why`: reason, for the log.
    let over = |why: &str| {
        let was = SINCE.swap(0, Relaxed);
        if was != 0 {
            ENDED.store(at, Relaxed);
        }
        if was != 0 && said() {
            tracing::info!("hands: let go after {:.1} s: {why}", at.saturating_sub(was) as f32 / 1000.0);
        }
    };
    let none = |why: &str| {
        BESIDE.store(0, Relaxed);
        over(why);
    };
    if crate::settings::value(crate::settings::HANDS) == 0 && crate::settings::value(crate::settings::HANDS_BEAT) == 0 && !crate::settings::hands_light() && !crate::haptics::plays() {
        return none("off");
    }
    if driving || weapon != 0 {
        return none(if driving { "in a vehicle" } else { "a weapon in the hand" });
    }
    // Missing values end the state only after [`FRESH`].
    let untold = |why: &str| {
        if at.saturating_sub(BESIDE.load(Relaxed)) >= FRESH {
            none(why);
        }
    };
    if at.saturating_sub(ASKED.load(Relaxed)) < EVERY || ![PLAYER_PED_ID, TASK_ACTIVE, PARTNER, COORDS].iter().all(|&id| api.has(id)) {
        return;
    }
    ASKED.store(at, Relaxed);
    // Characters that the game removes or creates while it loads must not be queried.
    if crate::watch::loading(api) {
        return untold("the game loads");
    }
    let (me, other) = (api.ask(PLAYER_PED_ID, &[]), api.ask(PARTNER, &[]));
    if me == [0; 2] || other == [0; 2] || other == me {
        return untold("the other ped is not reported");
    }
    // A vector consists of x and y in the first cell and z in the second.
    let of = |e: [u64; 2]| { let c = api.ask(COORDS, &[e[0], e[1], 1]); [c[0] as u32, (c[0] >> 32) as u32, c[1] as u32].map(f32::from_bits) };
    let (a, b) = (of(me), of(other));
    let apart = (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt();
    let is = |task| api.ask(TASK_ACTIVE, &[me[0], me[1], task])[0] & 0xFF != 0;
    let (on_foot, hands_free) = (is(ON_FOOT), is(HANDS_FREE));
    let (beside, hold) = step(BESIDE.load(Relaxed) != 0, on_foot, hands_free, apart, (from != 0).then(|| at.saturating_sub(from)));
    if beside != (BESIDE.swap(if beside { at } else { 0 }, Relaxed) != 0) && said() {
        tracing::info!("hands: {} the other, {apart:.1} m apart, on foot {on_foot}, hands free {hands_free}", if beside { "beside" } else { "not beside" });
    }
    if !hold {
        over(if !pulled { "R2 let go" } else if !on_foot { "not on foot" } else if hands_free { "the hands are free" } else { "too far apart" });
    } else if SINCE.compare_exchange(0, at, Relaxed, Relaxed).is_ok() {
        LAST.store(at, Relaxed);
        if said() {
            tracing::info!("hands: held, {apart:.1} m apart, {} ms after the pull", at.saturating_sub(from));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beside_each_other_r2_is_their_hands() {
        assert_eq!(step(false, true, true, 0.8, None), (true, false), "there before the pull");
        assert_eq!(step(false, true, true, 0.8, Some(200)), (true, false), "the player slows down first");
        assert_eq!(step(false, true, false, 0.8, Some(400)), (true, true));
        assert_eq!(step(false, true, true, 0.8, Some(1500)), (false, false), "something else");
        assert_eq!(step(false, true, false, 6.0, Some(400)), (false, false));
        assert_eq!(step(false, false, false, 0.8, Some(400)), (false, false));
        assert_eq!(step(false, true, false, f32::NAN, Some(400)), (false, false));
    }

    #[test]
    fn a_step_aside_changes_nothing() {
        assert!(!step(false, true, true, 2.4, None).0 && step(true, true, true, 2.4, None).0 && !step(true, true, true, 3.1, None).0);
    }

    #[test]
    fn it_is_felt_as_long_as_it_was_just_seen() {
        let at = 100_000;
        assert_eq!(felt(at, 0, 0, false, 255), (false, false), "no ped beside the player");
        assert_eq!(felt(at, at - 40, 0, false, 0), (true, false), "waits for the pull");
        assert_eq!(felt(at, at - 40, 0, true, 0), (false, false), "the weapon wheel is free");
        assert_eq!(felt(at, at - 40, at - 50, true, 255), (true, true), "held, L1 or not");
        assert_eq!(felt(at, at - 40, at - 150, false, 255), (true, false), "between the beats");
        assert_eq!(felt(at, at - 400, at - 5000, false, 255), (true, true), "not reported for a moment");
        assert_eq!(felt(at, at - 500, at - 5000, false, 255), (false, false));
        assert_eq!(felt(at, at - 40, at - 50, false, 10), (true, false), "just let go");
    }

    #[test]
    fn two_beats_a_second() {
        let begun = (0..3000).filter(|&ms| beats(ms) && (ms == 0 || !beats(ms - 1))).collect::<Vec<_>>();
        assert_eq!(begun, [0, 280, 1000, 1280, 2000, 2280]);
    }
}
