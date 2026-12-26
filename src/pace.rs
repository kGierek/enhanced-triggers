//! The speed of the game's time and of the gun in the player's hand: when slowed down (the character's
//! ability), the gun fires fewer rounds per second, and its vibration on R2 has to match.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::vh::Api;

/// Milliseconds of the game's time, slowed with it; and of the frames, not slowed. Both
/// leave out what a very long frame has too much, so a low frame rate is no slow motion.
pub(crate) const TIMER: u64 = 0x582C_0998_B098_1713;
pub(crate) const UNSCALED: u64 = 0xDEFC_528D_B7C4_73AB;

/// In percent.
static PACE: AtomicU8 = AtomicU8::new(100);
/// The same for the gun in the player's hand.
static GUN: AtomicU8 = AtomicU8::new(100);

/// Fire rate of the gun in the player's hand, in percent of its normal rate.
pub(crate) fn gun() -> u8 {
    GUN.load(Relaxed)
}

/// Whether the gun is faster than the rest of the game now.
pub(crate) fn ahead() -> bool {
    GUN.load(Relaxed) > PACE.load(Relaxed)
}

/// The gun's pace while the title's time runs at `share` percent, which is `pace` in its steps. In the
/// character's slow motion this is 15, while the player and the gun are faster than the rest: 36,
/// measured in game (60 gaps between rounds). For a moment after some kills it is 10, and the gun follows it.
fn gun_at(share: u32, pace: u8) -> u8 {
    if (13..36).contains(&share) { pace.max(36) } else { pace }
}

/// `hz` at `pace` percent, 1 at least.
pub(crate) fn slowed(hz: u8, pace: u8) -> u8 {
    if pace == 0 || pace >= 100 { hz } else { ((u16::from(hz) * u16::from(pace) + 50) / 100).max(1) as u8 }
}

/// From `scaled` and `real` ms gone by: the pace in steps of 10 percent, `was` kept
/// unless it is clearly another; under 15 percent off normal is normal.
fn step(scaled: u32, real: u32, was: u8) -> u8 {
    let pace = (scaled * 100 / real.max(1)).min(100);
    if pace > 85 {
        100
    } else if pace.abs_diff(u32::from(was)) <= 7 {
        was
    } else {
        ((pace + 5) / 10 * 10).max(10) as u8
    }
}

struct Last {
    at: Instant,
    timer: u32,
    unscaled: u32,
}

/// From the script, each frame; `gun`: one is in hand, else nothing goes by it.
pub(crate) fn poll(api: &Api, gun: bool) {
    static LAST: Mutex<(Option<Last>, u32)> = Mutex::new((None, 0));
    let mut held = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let (last, lines) = &mut *held;
    if !gun || !api.has(TIMER) || !api.has(UNSCALED) {
        *last = None;
        PACE.store(100, Relaxed);
        GUN.store(100, Relaxed);
        return;
    }
    let at = Instant::now();
    if last.as_ref().is_some_and(|l| at.duration_since(l.at) < Duration::from_millis(120)) {
        return;
    }
    let new = Last { at, timer: api.ask(TIMER, &[])[0] as u32, unscaled: api.ask(UNSCALED, &[])[0] as u32 };
    if let Some(l) = &*last
        && at.duration_since(l.at) < Duration::from_secs(1)
    {
        let (scaled, real) = (new.timer.wrapping_sub(l.timer), new.unscaled.wrapping_sub(l.unscaled));
        let was = PACE.load(Relaxed);
        // Nothing by a timer that stands or jumps.
        let is = if (20..5000).contains(&real) && scaled < 5000 { step(scaled, real, was) } else { 100 };
        GUN.store(gun_at(scaled.min(5000) * 100 / real.max(1), is), Relaxed);
        if is != was {
            PACE.store(is, Relaxed);
            if *lines < 100 {
                *lines += 1;
                tracing::info!("time: the game runs at {is}% ({scaled} of {real} ms, {} ms by the clock)", at.duration_since(l.at).as_millis());
            }
        }
    }
    *last = Some(new);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_buzz_goes_with_the_time() {
        assert_eq!([100, 0, 50, 30, 10].map(|pace| slowed(13, pace)), [13, 13, 7, 4, 1]);
        assert_eq!(slowed(3, 10), 1, "never none");
    }

    /// Timings (ms) as recorded in an in-game log, in the character's slow motion and after a kill.
    #[test]
    fn a_gun_is_faster_than_the_rest_in_the_characters_slow_motion() {
        let gun = |scaled: u32, real: u32| gun_at(scaled * 100 / real, step(scaled, real, 100));
        assert_eq!([gun(20, 134), gun(19, 140), gun(23, 150)], [36; 3]);
        assert_eq!([gun(13, 134), gun(14, 144), gun(15, 149)], [10; 3]);
        assert_eq!([gun(46, 141), gun(70, 140), gun(110, 141), gun(140, 140)], [36, 50, 80, 100]);
    }

    #[test]
    fn the_pace_is_steady() {
        assert_eq!([step(120, 120, 100), step(110, 120, 100), step(130, 120, 100)], [100; 3]);
        assert_eq!([step(36, 120, 100), step(41, 120, 30), step(33, 120, 30), step(60, 120, 30)], [30, 30, 30, 50]);
        assert_eq!((step(118, 120, 30), step(1, 120, 100), step(5, 0, 100)), (100, 10, 100));
    }
}
