//! Handbrake of a car or a truck: detects that the player pulls it and lets it go, for the effect in the grips
//! (haptics/fittings.rs).
//!
//! The title states whether the handbrake is on (IS_VEHICLE_HANDBRAKE_ON), but it also applies the handbrake by itself: to
//! a stationary car, and possibly while somebody gets in or out. Its statement is therefore sufficient only while the car
//! moves. At a standstill, cross must have been pressed as well, the button of the handbrake. With another assignment or a
//! keyboard, there is no effect at a standstill.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use crate::haptics::fittings::{Does, Lever, does};
use crate::pad;
use crate::ride::Kind;
use crate::vh::Api;

/// Speed above which the title's statement is sufficient (m/s).
const MOVES: f32 = 1.5;
/// Longest time from the press of the button to the title's statement (ms).
const BEFORE: u64 = 150;
/// Time without an effect after getting in: the button may still be held from running to the car (ms); and after a press
/// of triangle, the button for getting out.
const GETS_IN: u64 = 1000;
const GETS_OUT: u64 = 2000;
/// Pulled again within this time after it was let go: only the stop, without the ratchet (ms).
const QUICKLY: u64 = 250;
/// Within this time after the button was let go, its next press counts even if the title has left the handbrake on (ms).
const REPEATS: u64 = 2000;
/// A longer interval between two frames is a pause or another drive (ms).
const PAUSE: u64 = 500;

/// One frame in a car.
#[derive(Clone, Copy)]
struct Look {
    at: u64,
    /// The title's statement.
    on: bool,
    /// Speed (m/s).
    speed: f32,
    /// Only a lever that is pulled at a standstill counts.
    stands: bool,
    /// Cross is held; and the time of its last press, unless square or triangle was pressed since (ms).
    down: bool,
    pressed: Option<u64>,
    /// Triangle is held.
    exits: bool,
}

struct Hand {
    /// The first and the latest frame of this drive (ms).
    since: u64,
    last: u64,
    /// As in the previous frame.
    on: bool,
    down: bool,
    /// When triangle was last held (ms).
    exits: Option<u64>,
    /// The handbrake is pulled; true: with the button, whose release then ends it.
    pulled: Option<bool>,
    /// When it was let go (ms), and whether it had been pulled with the button.
    let_go: Option<(u64, bool)>,
}

impl Hand {
    const NEW: Self = Self { since: 0, last: 0, on: false, down: false, exits: None, pulled: None, let_go: None };

    /// Evaluates one frame. `fresh`: another vehicle than in the last frame; `drives`: whether the player is its driver.
    fn step(&mut self, now: Look, fresh: bool, drives: impl FnOnce() -> bool) -> Option<Lever> {
        let since = |at: u64| now.at.saturating_sub(at);
        if fresh || since(self.last) > PAUSE {
            *self = Self { since: now.at, on: now.on, down: now.down, ..Self::NEW };
        }
        self.last = now.at;
        if now.exits {
            self.exits = Some(now.at);
        }
        let (was_on, was_down) = (std::mem::replace(&mut self.on, now.on), std::mem::replace(&mut self.down, now.down));
        let (goes_on, goes_down) = (now.on && !was_on, now.down && !was_down);
        let moves = now.speed > MOVES;
        if let Some(button) = self.pulled {
            let held = if button { now.down } else { now.on };
            if held {
                return None;
            }
            (self.pulled, self.let_go) = (None, Some((now.at, button)));
            // At a standstill, the title may only have released a handbrake that it had applied by itself.
            return (button || moves).then_some(Lever::Released);
        }
        let button = now.down || now.pressed.is_some_and(|at| since(at) < BEFORE);
        let repeats = now.on && goes_down && self.let_go.is_some_and(|(at, button)| button && since(at) < REPEATS);
        let pulls = goes_on && (button || moves) || repeats;
        if !pulls || now.stands && moves || since(self.since) < GETS_IN || self.exits.is_some_and(|at| since(at) < GETS_OUT) || !drives() {
            return None;
        }
        self.pulled = Some(button);
        Some(if self.let_go.is_some_and(|(at, _)| since(at) < QUICKLY) { Lever::Again } else { Lever::Pulled })
    }
}

/// Whether the effect is switched on and can be played.
pub(crate) fn wanted() -> bool {
    let [.., share] = crate::settings::haptics_fittings();
    share > 0.0 && crate::haptics::plays() && crate::haptics::is_new()
}

/// Called by the script each frame in a car or a truck, while the effect is [`wanted`]. `on`: the title's statement;
/// `at`: the time (ms); `fresh`: another vehicle than in the last frame.
pub(crate) fn poll(api: &Api, on: bool, speed: f32, at: u64, fresh: bool) {
    static HAND: Mutex<Hand> = Mutex::new(Hand::NEW);
    // While the menu is open, the title does not receive the buttons.
    let (held, (pressed, which)) = if pad::menu_open() { (0, (0, 0)) } else { (pad::held(), pad::face_pressed()) };
    let now = Look { at, on, speed, down: held & pad::A != 0, pressed: (which & pad::A != 0).then_some(pressed), exits: held & pad::Y != 0, stands: crate::settings::handbrake_stands() };
    let drives = || crate::top::seat(api).is_some_and(|seat| seat.drives && seat.kind == Kind::Other);
    let Some(lever) = HAND.lock().unwrap_or_else(|e| e.into_inner()).step(now, fresh, drives) else { return };
    does(Does::Handbrake(lever));
    static LINES: AtomicU32 = AtomicU32::new(0);
    if crate::haptics::measure::ON && LINES.fetch_add(1, Relaxed) < 200 {
        tracing::info!("TEST handbrake: {lever:?} at {speed:.1} m/s, cross {}, the title has it {}", if now.down { "held" } else { "not held" }, if on { "on" } else { "off" });
    }
}

/// The handbrake on the light bar: only while the vehicle stands.
struct Light {
    /// When the player got in, and since when the vehicle has been slower than [`Light::STANDS`] (ms).
    since: u64,
    slow: Option<u64>,
    /// It stands, or has not moved off since.
    stands: bool,
}

impl Light {
    /// Speeds below which the vehicle stands, after `AFTER` ms, and above which it no longer does (m/s).
    const STANDS: f32 = 1.0;
    const DRIVES: f32 = 2.0;
    const AFTER: u64 = 300;

    /// Evaluates one frame. `pulled`: the title states that the handbrake is on, and its button is held. Without the button the
    /// statement does not suffice, as the title applies the handbrake of a stationary car by itself.
    fn step(&mut self, at: u64, fresh: bool, speed: f32, pulled: bool) -> bool {
        if fresh {
            *self = Self { since: at, slow: None, stands: false };
        }
        self.slow = if speed < Self::STANDS { self.slow.or(Some(at)) } else { None };
        self.stands = if self.stands { speed <= Self::DRIVES } else { self.slow.is_some_and(|since| at.saturating_sub(since) >= Self::AFTER) };
        self.stands && pulled && at.saturating_sub(self.since) >= GETS_IN
    }
}

/// When the light bar last had to show the handbrake (ms; 0: not now).
static LIT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Time after which that no longer counts (ms): the pause menu stops the script.
const STALE: u64 = 250;

/// Whether the player stands with the handbrake pulled.
pub(crate) fn lit() -> bool {
    // SAFETY: only reads the clock.
    let now = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    let at = LIT.load(Relaxed);
    at != 0 && now.saturating_sub(at) < STALE
}

/// Called by the script each frame in a car or a truck while the light bar shows the handbrake; as [`poll`].
pub(crate) fn lights(on: bool, speed: f32, at: u64, fresh: bool) {
    static LIGHT: Mutex<Light> = Mutex::new(Light { since: 0, slow: None, stands: false });
    let button = !pad::menu_open() && pad::held() & pad::A != 0;
    let shows = LIGHT.lock().unwrap_or_else(|e| e.into_inner()).step(at, fresh, speed, on && button);
    LIT.store(if shows { at } else { 0 }, Relaxed);
    // The title's statement, the button, and the result, as far as they change.
    static WAS: AtomicU32 = AtomicU32::new(0);
    static LINES: AtomicU32 = AtomicU32::new(0);
    let now = u32::from(on) | u32::from(button) << 1 | u32::from(shows) << 2;
    if WAS.swap(now, Relaxed) != now && speed < 3.0 && crate::haptics::measure::ON && LINES.fetch_add(1, Relaxed) < 200 {
        tracing::info!("light bar: the title has the handbrake {} at {speed:.1} m/s, cross {}: {}", if on { "on" } else { "off" }, if button { "held" } else { "not held" }, if shows { "shown" } else { "not shown" });
    }
}

#[cfg(test)]
mod tests {
    use super::Lever::*;
    use super::*;

    /// Time between two frames (ms).
    const FRAME: u64 = 16;

    #[test]
    fn the_light_shows_it_at_a_standstill_only() {
        let mut light = Light { since: 0, slow: None, stands: false };
        let mut at = 10_000;
        light.step(at, true, 20.0, false);
        // Returns after how long it was shown first, and whether it was shown at the end.
        let mut run = |ms: u64, speed: f32, pulled: bool| {
            let (from, mut first, mut last) = (at, None, false);
            while at < from + ms {
                at += FRAME;
                last = light.step(at, false, speed, pulled);
                first = first.or(last.then_some(at - from));
            }
            (first, last)
        };
        assert_eq!(run(5000, 20.0, true), (None, false), "a handbrake turn");
        let (first, last) = run(2000, 0.4, true);
        assert!(first.is_some_and(|ms| (300..340).contains(&ms)) && last, "{first:?}");
        assert_eq!(run(500, 0.0, false), (None, false), "applied by the title itself");
        // Creeping does not end it, driving off does.
        assert!(run(1000, 1.6, true).1);
        assert_eq!(run(1000, 2.4, true), (None, false));
        assert_eq!(run(1000, 1.6, true), (None, false), "not slow enough to stand");
        // Just got in, with the button still held.
        light.step(100_000, true, 0.0, true);
        assert!(!light.step(100_900, false, 0.0, true) && light.step(101_000, false, 0.0, true));
    }

    /// A drive that began a long time ago, as (state, time of the next frame).
    fn driving() -> (Hand, u64) {
        let mut hand = Hand::NEW;
        assert_eq!(hand.step(Look { at: 10_000, on: false, speed: 20.0, down: false, pressed: None, exits: false, stands: false }, true, || true), None);
        (0..100).for_each(|n| assert_eq!(hand.step(Look { at: 10_000 + n * FRAME, on: false, speed: 20.0, down: false, pressed: None, exits: false, stands: false }, false, || true), None));
        (hand, 10_000 + 100 * FRAME)
    }

    /// Runs `ms` milliseconds at this speed with these states: the title's statement, cross, triangle. Returns the events
    /// with their time since the start (ms).
    fn run(hand: &mut Hand, at: &mut u64, ms: u64, speed: f32, [on, down, exits]: [bool; 3]) -> Vec<(u64, Lever)> {
        let from = *at;
        let mut all = Vec::new();
        while *at < from + ms {
            let now = Look { at: *at, on, speed, down, pressed: down.then_some(from), exits, stands: false };
            all.extend(hand.step(now, false, || true).map(|lever| (*at - from, lever)));
            *at += FRAME;
        }
        all
    }

    /// While the car moves, the title's statement is sufficient, whichever button it comes from.
    #[test]
    fn a_moving_car_needs_no_button() {
        let (mut hand, mut at) = driving();
        for speed in [2.0, 30.0] {
            assert_eq!(run(&mut hand, &mut at, 300, speed, [true, false, false]), [(0, Pulled)]);
            assert_eq!(run(&mut hand, &mut at, 400, speed, [false, false, false]), [(0, Released)]);
        }
        // It comes to a standstill with the handbrake on, which the title releases as it drives off.
        assert_eq!(run(&mut hand, &mut at, 300, 10.0, [true, false, false]), [(0, Pulled)]);
        assert_eq!(run(&mut hand, &mut at, 300, 0.0, [true, false, false]), []);
        assert_eq!(run(&mut hand, &mut at, 300, 0.5, [false, false, false]), []);
    }

    /// A stationary car: the title applies the handbrake by itself, so the button decides. It is let go with the button,
    /// also if the title leaves the handbrake on.
    #[test]
    fn a_stationary_car_needs_the_button() {
        let (mut hand, mut at) = driving();
        assert_eq!(run(&mut hand, &mut at, 1000, 0.0, [true, false, false]), []);
        assert_eq!(run(&mut hand, &mut at, 1000, 0.0, [false, false, false]), []);
        assert_eq!(run(&mut hand, &mut at, 300, 0.0, [true, true, false]), [(0, Pulled)]);
        assert_eq!(run(&mut hand, &mut at, 5000, 0.0, [true, false, false]), [(0, Released)]);
        // Cross alone is not the handbrake: it has other uses, such as the phone.
        assert_eq!(run(&mut hand, &mut at, 300, 0.0, [true, true, false]), []);
        assert_eq!(run(&mut hand, &mut at, 300, 0.0, [false, true, false]), []);
        // Pressed for a shorter time than the title takes, and too long before.
        for (ago, is) in [(100, Some(Pulled)), (200, None)] {
            let (mut hand, at) = driving();
            assert_eq!(hand.step(Look { at, on: true, speed: 0.0, down: false, pressed: Some(at - ago), exits: false, stands: false }, false, || true), is, "{ago} ms");
            assert_eq!(hand.step(Look { at: at + FRAME, on: true, speed: 0.0, down: false, pressed: Some(at - ago), exits: false, stands: false }, false, || true), is.map(|_| Released));
        }
    }

    /// Pulled again within a quarter of a second, only the stop is played; so it is while the title leaves it on.
    #[test]
    fn quick_repeats_have_no_ratchet() {
        for kept in [false, true] {
            let (mut hand, mut at) = driving();
            assert_eq!(run(&mut hand, &mut at, 200, 0.0, [true, true, false]), [(0, Pulled)]);
            for _ in 0..3 {
                assert_eq!(run(&mut hand, &mut at, 160, 0.0, [kept, false, false]), [(0, Released)]);
                assert_eq!(run(&mut hand, &mut at, 160, 0.0, [true, true, false]), [(0, Again)], "{kept}");
            }
            assert_eq!(run(&mut hand, &mut at, 600, 0.0, [kept, false, false]), [(0, Released)]);
            assert_eq!(run(&mut hand, &mut at, 160, 0.0, [true, true, false]), [(0, Pulled)], "{kept}");
        }
    }

    /// Not for a passenger, nor while the player gets in or out.
    #[test]
    fn only_the_driver_has_it() {
        let (mut hand, at) = driving();
        let pulls = Look { at, on: true, speed: 20.0, down: true, pressed: Some(at), exits: false, stands: false };
        assert_eq!(hand.step(pulls, false, || false), None);
        assert_eq!(hand.step(Look { at: at + FRAME, on: false, down: false, ..pulls }, false, || false), None);
        // Another vehicle: nothing for a second, and nothing for a handbrake that is on already.
        for (wait, is) in [(500, None), (1200, Some(Pulled))] {
            let (mut hand, at) = driving();
            assert_eq!(hand.step(Look { at, on: true, speed: 0.0, down: true, pressed: Some(at), exits: false, stands: false }, true, || true), None);
            let mut last = None;
            for n in 1..=wait / FRAME {
                last = hand.step(Look { at: at + n * FRAME, on: n == wait / FRAME, speed: 5.0, down: false, pressed: None, exits: false, stands: false }, false, || true);
            }
            assert_eq!(last, is, "after {wait} ms");
        }
        // Triangle: the player gets out, and runs with cross.
        let (mut hand, mut at) = driving();
        assert_eq!(run(&mut hand, &mut at, 100, 8.0, [false, false, true]), []);
        assert_eq!(run(&mut hand, &mut at, 1000, 8.0, [true, true, false]), []);
        assert_eq!(run(&mut hand, &mut at, 1200, 8.0, [false, false, false]), []);
        assert_eq!(run(&mut hand, &mut at, 100, 8.0, [true, true, false]), [(0, Pulled)]);
        // After a pause it begins anew.
        at += 5000;
        assert_eq!(run(&mut hand, &mut at, 500, 8.0, [true, true, false]), []);
    }

    /// With the option for a standstill, a lever that is pulled while driving is silent, and so is its release. One that is
    /// pulled at a standstill is released as usual, also if the car moves by then.
    #[test]
    fn only_at_a_standstill() {
        let (mut hand, mut at) = driving();
        let mut go = |on: bool, speed: f32| {
            at += 400;
            (0..20).filter_map(|n| hand.step(Look { at: at + n * FRAME, on, speed, stands: true, down: on, pressed: on.then_some(at), exits: false }, false, || true)).collect::<Vec<_>>()
        };
        assert_eq!([go(true, 20.0), go(false, 18.0), go(true, 0.0), go(false, 0.0), go(true, 0.3), go(false, 3.0)], [vec![], vec![], vec![Pulled], vec![Released], vec![Pulled], vec![Released]]);
    }
}
