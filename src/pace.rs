//! The speed of the game's time, and of the gun in the player's hand. In slow motion (ability of the character) the gun
//! fires fewer rounds per second, and its vibration on R2 has to match.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::vh::Api;

/// Natives that return milliseconds: of the game's time, which slow motion slows down; and of the frames, which it does
/// not. Both limit the contribution of a very long frame, so a low frame rate does not count as slow motion.
pub(crate) const TIMER: u64 = 0x582C_0998_B098_1713;
pub(crate) const UNSCALED: u64 = 0xDEFC_528D_B7C4_73AB;

/// Speed of the game's time in percent, in steps of 10.
static PACE: AtomicU8 = AtomicU8::new(100);
/// The same for the gun in the player's hand.
static GUN: AtomicU8 = AtomicU8::new(100);

/// Fire rate of the gun in the player's hand, in percent of its normal rate.
pub(crate) fn gun() -> u8 {
    GUN.load(Relaxed)
}

/// Whether the gun is currently faster than the rest of the game.
pub(crate) fn ahead() -> bool {
    GUN.load(Relaxed) > PACE.load(Relaxed)
}

/// Speed of the gun while the game's time runs at `share` percent, or at `pace` in steps. In the slow motion of the
/// character's ability, the game runs at 15%, but the player and the gun at 36% (measured over 60 intervals between
/// rounds). After some kills the game runs at 10% for a moment, and so does the gun.
fn gun_at(share: u32, pace: u8) -> u8 {
    if (13..36).contains(&share) { pace.max(36) } else { pace }
}

/// The frequency `hz` at a speed of `pace` percent, at least 1.
pub(crate) fn slowed(hz: u8, pace: u8) -> u8 {
    if pace == 0 || pace >= 100 { hz } else { ((u16::from(hz) * u16::from(pace) + 50) / 100).max(1) as u8 }
}

/// Speed in steps of 10 percent, from the elapsed milliseconds of both timers. The previous speed `was` is kept up to a
/// difference of 7 percent. Above 85 percent, the speed counts as normal.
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

/// A clock for short events on the light bar: it runs with the game's time, so that an event lasts as long in the game as it
/// does without slow motion, but at least at a third of the normal speed.
struct Events {
    /// Its time at the last frame of the script, when that was (ms), and its speed since then.
    ms: f64,
    at: u64,
    speed: f64,
}

impl Events {
    const SLOWEST: f64 = 1.0 / 3.0;
    /// Game time from this speed on counts as normal: the measured value varies a little.
    const NORMAL: f32 = 0.85;

    fn now(&self, at: u64) -> f64 {
        self.ms + at.saturating_sub(self.at) as f64 * self.speed
    }

    /// Continues at this speed of the game's time (None: not known).
    fn goes(&mut self, at: u64, speed: Option<f32>) {
        self.ms = self.now(at);
        self.at = at.max(self.at);
        self.speed = speed.filter(|v| v.is_finite() && *v < Self::NORMAL).map_or(1.0, |v| f64::from(v).max(Self::SLOWEST));
    }
}

static EVENTS: Mutex<Events> = Mutex::new(Events { ms: 0.0, at: 0, speed: 1.0 });

fn ticks() -> u64 {
    // SAFETY: a plain query.
    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }
}

/// Called by the script in every frame with the speed of the game's time, as a share of the normal one (focus.rs).
pub(crate) fn goes(speed: Option<f32>) {
    EVENTS.lock().unwrap_or_else(|e| e.into_inner()).goes(ticks(), speed);
}

/// The time of the clock for events on the light bar (ms). It never goes back.
pub(crate) fn event_ms() -> u64 {
    EVENTS.lock().unwrap_or_else(|e| e.into_inner()).now(ticks()) as u64
}

struct Last {
    at: Instant,
    timer: u32,
    unscaled: u32,
}

/// Called by the script each frame. `gun`: whether the player holds a gun; without one, the speed is not needed.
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
        // A timer that stands still or jumps is not used.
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
    fn events_last_longer_in_slow_motion_but_at_most_three_times() {
        let mut events = Events { ms: 0.0, at: 0, speed: 1.0 };
        assert_eq!(events.now(5000), 5000.0);
        events.goes(5000, Some(0.5));
        assert_eq!(events.now(5700), 5350.0);
        // Aiming in Focus, and the weapon wheel.
        for speed in [0.15, 0.10] {
            events.goes(5000, Some(speed));
            assert!((events.now(7100) - 5700.0).abs() < 0.01);
        }
        // Normal speed, or not known; a reading of another thread that is a little older does not turn it back.
        events.goes(7100, Some(0.97));
        assert!((events.now(7200) - 5800.0).abs() < 0.01 && events.now(7050) >= 5699.9);
        events.goes(7300, None);
        assert!((events.now(7400) - 6000.0).abs() < 0.01);
    }

    #[test]
    fn the_buzz_goes_with_the_time() {
        assert_eq!([100, 0, 50, 30, 10].map(|pace| slowed(13, pace)), [13, 13, 7, 4, 1]);
        assert_eq!(slowed(3, 10), 1, "never none");
    }

    /// Measured milliseconds of both timers, in the slow motion of the character's ability and after a kill.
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
