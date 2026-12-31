//! Detects a flashbang that goes off near the player, regardless of who has thrown it. The title has an explosion type
//! of its own for it, and reports whether such an explosion is in progress within a radius around a position; this is
//! queried for the player's position. The strength of the effects depends on the distance, and there is none from
//! [`REACH`] on. If the title reports the player as stunned directly after the explosion, the effect in the grips is at
//! least that for the nearness [`STUNS`].
//!
//! The effect in the grips is implemented in haptics/dazed.rs. The light bar uses [`white`], the triggers use [`weak`].

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::haptics::dazed::{goes_off, lasts, was_nearer};
use crate::vh::Api;

/// IS_EXPLOSION_IN_SPHERE (type, position, radius) -> bool; IS_PED_BEING_STUNNED (ped, weapon; 0: any) -> bool;
/// GET_ENTITY_COORDS (entity, 1) -> position.
const GOES_OFF: u64 = 0x27D3_446F_29D2_27B9;
const STUNNED: u64 = 0x4BEC_7117_B045_331C;
const COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
/// Explosion types of the title, build 1.0.2.1: the flashbang; and smoke and gas, which are thrown as well.
const FLASHBANG: u64 = 53;
const GASES: [u64; 2] = [13, 14];
/// Distance up to which the effects have their full strength, and from which on there are none (m).
const CLOSE: f32 = 3.5;
const REACH: f32 = 13.0;
/// Time after an explosion within which a stun reported by the title is attributed to it (ms), and the minimum nearness
/// (0 to 1) that the effect in the grips then has.
const BY_IT: u64 = 1000;
const STUNS: f32 = 0.8;
/// Flashbangs that the player has thrown, by weapon hash: the title's own (weapon_thrown_flashbang), and the one that
/// the player can carry. The title may use a different explosion type for it. It still counts as a flashbang if there
/// is neither smoke nor gas within [`THERE`] (m) of its last position, [`FRAMES`] frames after it has disappeared.
const THROWN: [u32; 2] = [0x19CC_E48B, 0x82AC_E2D4];
const THERE: f32 = 4.0;
const FRAMES: u32 = 2;

type Place = [f32; 3];

/// Nearness of an explosion at the distance `far` (m), 0 to 1.
fn near(far: f32) -> f32 {
    ((REACH - far) / (REACH - CLOSE)).clamp(0.0, 1.0)
}

struct Near {
    /// Whether an explosion was in progress in the last frame; and when the last one began (ms; 0: never).
    on: bool,
    at: u64,
    /// A flashbang thrown by the player has disappeared: its last position, and the number of frames since then.
    gone: Option<(Place, u32)>,
}
static NEAR: Mutex<Near> = Mutex::new(Near { on: false, at: 0, gone: None });

/// Result of one frame.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Tells {
    /// A flashbang goes off at this distance from the player (m).
    Goes(f32),
    /// The title reports the player as stunned.
    Stunned,
}

impl Near {
    /// Processes one frame, at the time `at` (ms) and with the player at `here`. `goes(type, position, radius)`:
    /// whether an explosion of this type is in progress there; `stunned`: whether the title reports the player as
    /// stunned.
    fn step(&mut self, at: u64, here: Place, goes: impl Fn(u64, Place, f32) -> bool, stunned: impl Fn() -> bool) -> Option<Tells> {
        let on = goes(FLASHBANG, here, REACH);
        let began = on && !std::mem::replace(&mut self.on, on);
        self.on = on;
        if began {
            (self.at, self.gone) = (at, None);
            // The distance, determined by bisection to within half a metre.
            let (mut from, mut to) = (0.0, REACH);
            for _ in 0..5 {
                let half = 0.5 * (from + to);
                if goes(FLASHBANG, here, half) { to = half } else { from = half }
            }
            return Some(Tells::Goes(0.5 * (from + to)));
        }
        if let Some((place, frames)) = &mut self.gone {
            *frames += 1;
            if *frames > FRAMES {
                let place = *place;
                self.gone = None;
                if !on && at.saturating_sub(self.at) > BY_IT && !GASES.iter().any(|&g| goes(g, place, THERE)) {
                    self.at = at;
                    return Some(Tells::Goes((here[0] - place[0]).hypot(here[1] - place[1]).hypot(here[2] - place[2])));
                }
            }
        }
        (self.at != 0 && at.saturating_sub(self.at) < BY_IT && stunned()).then_some(Tells::Stunned)
    }
}

/// Time of the last explosion that had an effect on the player (ms; 0: never), and its nearness (`f32` bits).
static WENT: AtomicU64 = AtomicU64::new(0);
static HOW: AtomicU32 = AtomicU32::new(0);

fn went(now: u64) -> Option<(u64, f32)> {
    let at = WENT.load(Relaxed);
    (at != 0).then(|| (now.saturating_sub(at), f32::from_bits(HOW.load(Relaxed))))
}

/// For the light bar at the time `now` (ms): how far its light has faded, in tenths; None: there is none. It lasts as
/// long as the effect in the grips, unless a stun has extended the latter.
pub(crate) fn white(now: u64) -> Option<u8> {
    let (ms, near) = went(now)?;
    crate::light::dazed_over(ms, (1000.0 * lasts(near)) as u64)
}

/// For the triggers at the time `now` (ms): intensity of the tremble. It begins at 0.4 to 1 and falls to 0 within 0.6
/// to 1.5 s, depending on the nearness.
pub(crate) fn weak(now: u64) -> f32 {
    went(now).map_or(0.0, |(ms, near)| (0.4 + 0.6 * near) * (1.0 - ms as f32 / (600.0 + 900.0 * near)).max(0.0))
}

fn locked() -> std::sync::MutexGuard<'static, Near> {
    NEAR.lock().unwrap_or_else(|e| e.into_inner())
}

/// Called by small.rs when an object that the player has thrown has disappeared. `weapon`: hash of the weapon; `after`:
/// time since the throw (s); `place`: last position.
pub(crate) fn gone(weapon: u32, after: f64, place: Place) {
    // Only more than 1 s after the throw: a flashbang has a fuse, while a bottle breaks on impact.
    if THROWN.contains(&weapon) && after > 1.0 && place.iter().all(|x| x.is_finite()) {
        locked().gone = Some((place, 0));
    }
}

/// Called by the script, every frame in which one of the effects is enabled. `player`: the player's ped.
pub(crate) fn poll(api: &Api, player: [u64; 2]) {
    if !api.has(GOES_OFF) || !api.has(COORDS) {
        return;
    }
    // A vector has x and y in the first cell and z in the second.
    let [xy, z] = api.ask(COORDS, &[player[0], player[1], 1]);
    let here = [xy as u32, (xy >> 32) as u32, z as u32].map(f32::from_bits);
    let goes = |which: u64, [x, y, z]: Place, radius: f32| {
        api.ask(GOES_OFF, &[which, u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32, z.to_bits().into(), radius.to_bits().into()])[0] & 0xFF != 0
    };
    let stunned = || api.has(STUNNED) && api.ask(STUNNED, &[player[0], player[1], 0])[0] & 0xFF != 0;
    // SAFETY: a plain query.
    let at = unsafe { GetTickCount64() };
    match locked().step(at, here, goes, stunned) {
        Some(Tells::Goes(far)) => {
            goes_off(near(far));
            if near(far) > 0.0 {
                HOW.store(near(far).to_bits(), Relaxed);
                WENT.store(at, Relaxed);
            }
            tracing::info!("flashbang: {far:.1} m from the player: {:.2}", near(far));
        }
        Some(Tells::Stunned) => was_nearer(STUNS),
        None => {}
    }
}

/// Diagnostic builds: the types of the explosions in progress within [`THERE`] of a position.
pub(crate) fn around(api: &Api, [x, y, z]: Place) -> Vec<u64> {
    let there = |which: &u64| api.ask(GOES_OFF, &[*which, u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32, z.to_bits().into(), THERE.to_bits().into()])[0] & 0xFF != 0;
    (0..68).filter(there).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: Place = [100.0, 50.0, 3.0];

    /// Runs `frames` frames of 33 ms, beginning at the time `from`. `all`: the explosions: type, distance from the
    /// player, first frame, and the frame in which it is over; `stunned`: the frame from which on the title reports the
    /// player as stunned. Returns the results with their frames.
    fn run(near: &mut Near, from: u64, frames: u64, all: &[(u64, f32, u64, u64)], stunned: Option<u64>) -> Vec<(u64, Tells)> {
        (0..frames).filter_map(|n| {
            let goes = |which: u64, place: Place, radius: f32| all.iter().any(|&(w, far, a, b)| w == which && (a..b).contains(&n) && (place[0] + far - HERE[0]).abs().min((HERE[0] + far - place[0]).abs()) < radius);
            near.step(from + 33 * n, HERE, goes, || stunned.is_some_and(|s| n >= s)).map(|t| (n, t))
        }).collect()
    }

    #[test]
    fn an_explosion_near_the_player_is_reported_once() {
        let mut near = Near { on: false, at: 0, gone: None };
        for (i, far) in [1.0, 6.5, 12.6].into_iter().enumerate() {
            let told = run(&mut near, 100_000 * (i as u64 + 1), 90, &[(FLASHBANG, far, 10, 25)], None);
            let [(10, Tells::Goes(is))] = told[..] else { panic!("{told:?}") };
            assert!((is - far).abs() < 0.3, "{far} {is}");
        }
        // Too far away; a different type; and another one a second later.
        assert_eq!(run(&mut near, 500_000, 90, &[(FLASHBANG, 20.0, 10, 25), (0, 2.0, 10, 25)], None), []);
        assert_eq!(run(&mut near, 600_000, 90, &[(FLASHBANG, 3.0, 10, 20), (FLASHBANG, 5.0, 40, 50)], None).len(), 2);
        assert_eq!([0.0, CLOSE, 8.25, REACH, 40.0].map(super::near), [1.0, 1.0, 0.5, 0.0, 0.0]);
    }

    /// A stun that the title reports counts only directly after an explosion.
    #[test]
    fn a_stun_counts_only_after_an_explosion() {
        let mut near = Near { on: false, at: 0, gone: None };
        assert_eq!(run(&mut near, 100_000, 60, &[], Some(0)), [], "by something else");
        let told = run(&mut near, 200_000, 90, &[(FLASHBANG, 9.0, 10, 12)], Some(13));
        assert!(matches!(told[..], [(10, Tells::Goes(_)), (13, Tells::Stunned), ..]) && told.last().unwrap().0 < 45, "{told:?}");
    }

    /// A flashbang thrown by the player for which the title uses a different explosion type, and one that turns out to
    /// be gas.
    #[test]
    fn a_thrown_flashbang_counts_unless_it_is_gas() {
        let there = [HERE[0] + 8.0, HERE[1], HERE[2]];
        for (gas, tells) in [(false, 1), (true, 0)] {
            let mut near = Near { on: false, at: 0, gone: Some((there, 0)) };
            let all: &[(u64, f32, u64, u64)] = if gas { &[(GASES[0], 8.0, 1, 60)] } else { &[] };
            let told = run(&mut near, 100_000, 60, all, None);
            assert_eq!(told.len(), tells, "{told:?}");
            assert!(told.iter().all(|t| t.0 == 2 && matches!(t.1, Tells::Goes(far) if (far - 8.0).abs() < 0.01)));
        }
        // If the title does use the explosion type of a flashbang, the explosion counts once, not twice.
        let mut near = Near { on: false, at: 0, gone: Some((there, 0)) };
        assert_eq!(run(&mut near, 100_000, 60, &[(FLASHBANG, 8.0, 1, 20)], None).len(), 1);
    }

    #[test]
    fn a_thrown_flashbang_is_identified_by_its_flight_time() {
        let is = |weapon, after, z| { locked().gone = None; gone(weapon, after, [0.0, 0.0, z]); locked().gone.take().is_some() };
        assert_eq!([is(THROWN[0], 2.0, 0.0), is(THROWN[1], 3.4, 0.0), is(THROWN[1], 0.4, 0.0), is(1234, 3.4, 0.0), is(THROWN[0], 3.4, f32::NAN)], [true, true, false, false, false]);
    }

    /// The arguments passed to the title's natives, cell by cell.
    #[test]
    fn the_natives_receive_the_players_position() {
        let api = crate::vh::fake::game(Box::new(|id, cells| match (id, cells) {
            (COORDS, [7, 1, 1]) => Some([u64::from(100.0f32.to_bits()) | u64::from((-50.0f32).to_bits()) << 32, 3.0f32.to_bits().into()]),
            (GOES_OFF, [which, xy, z, r]) if (*xy as u32, (*xy >> 32) as u32, *z as u32) == (100.0f32.to_bits(), (-50.0f32).to_bits(), 3.0f32.to_bits()) => {
                Some([u64::from(*which == FLASHBANG && f32::from_bits(*r as u32) > 4.0), 0])
            }
            (STUNNED, [7, 1, 0]) => Some([0, 0]),
            _ => panic!("{id:x} {cells:?}"),
        }));
        *locked() = Near { on: false, at: 0, gone: None };
        poll(&api, [7, 1]);
        let (on, at) = { let n = locked(); (n.on, n.at) };
        assert!(on && at > 0);
        // The light bar is lit at once and until the effect in the grips ends; the tremble ends sooner.
        let of = |ms: u64| (white(at + ms), weak(at + ms));
        let (first, later) = (of(0), of(1000));
        assert!(first.0 == Some(0) && first.1 > 0.8 && later.0.is_some_and(|o| (3..9).contains(&o)) && later.1 < 0.4 * first.1, "{first:?} {later:?}");
        assert_eq!((of(1600).1, of(4100)), (0.0, (None, 0.0)));
        assert_eq!(around(&api, [100.0, -50.0, 3.0]), []);
        *locked() = Near { on: false, at: 0, gone: None };
    }
}
