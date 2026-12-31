//! Pedals that do not tire the finger: the resistance of a pedal fades while the pedal is held still, and returns as soon as
//! the finger moves on, eases off, or presses the brake. Long vibrations of the engine and the wheels fade as well. This module determines how far each of
//! them has faded; feel.rs and pedals.rs apply it to the shape of the pedals, below all momentary effects, so that these
//! are always felt in full.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// Number of steps from the full resistance to none.
pub(crate) const STEPS: u8 = 16;
/// Duration of a step (ms) while the resistance fades, and time in which all of it returns (ms). A finger that eases off
/// crosses a third of the travel in about 80 ms, and has to find the resistance when it presses again.
const FADES: u64 = 45;
const RETURNS: u64 = 40;
/// Range (of 255) within which a trigger counts as held still, and the time (ms) after which the resistance fades.
const STILL: u8 = 12;
const HELD: u64 = 800;
/// Position below which a trigger counts as released.
const LET_GO: u8 = 25;
/// The trigger yields by more than this during a step because its resistance has decreased: the next step waits (ms), so
/// that the finger can adapt.
const YIELDS: u8 = 8;
const WAITS: u64 = 200;
/// The pedal is pressed again: by more than this above its lowest recent position, which follows it at this rate (per
/// second), or by more than this above the position at which the resistance began to fade.
const PRESS: u8 = 14;
const FOLLOWS: f32 = 30.0;
const FAR: u8 = 40;
/// The finger eases off: by this much below its deepest recent position, which follows it at this rate (per second). That
/// is more than the tremble of a finger that holds the pedal still.
const BACK: u8 = 12;
const SINKS: f32 = 4.0;
/// Time (ms) after which a vibration fades, and the longest gap in it.
const LONG: u64 = 1500;
const GAP: u64 = 500;

/// The state of the fading, in steps up to [`STEPS`] (nothing left).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Rest {
    /// Of the resistance of L2 and R2.
    pub pedals: [u8; 2],
    /// Of a long vibration.
    pub buzz: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Phase {
    /// The resistance is present, or returning (`gone` decreases).
    #[default]
    Present,
    /// It is fading or has faded. `from`: position at the beginning; `last`: position at the last step; `low` and
    /// `deep`: lowest and deepest recent position.
    Fading { from: u8, last: u8, low: f32, deep: f32 },
}

/// One trigger.
#[derive(Clone, Copy, Debug, Default)]
struct Pedal {
    /// Position and time since which it has been held still.
    at: u8,
    since: u64,
    phase: Phase,
    gone: u8,
    /// Time of the next step.
    next: u64,
    /// Time of the last call.
    ms: u64,
}

impl Pedal {
    /// `may`: whether the resistance may fade.
    fn step(&mut self, pull: u8, may: bool, ms: u64) -> u8 {
        let passed = ms.saturating_sub(self.ms);
        self.ms = self.ms.max(ms);
        if pull < LET_GO {
            *self = Pedal { at: pull, since: ms, ms: self.ms, ..Pedal::default() };
            return 0;
        }
        if !may || self.phase == Phase::Present && pull.abs_diff(self.at) > STILL {
            (self.at, self.since) = (pull, ms);
        }
        match &mut self.phase {
            Phase::Present => {
                // As much as has to return since the last call, and at least one step.
                self.gone = self.gone.saturating_sub((passed * u64::from(STEPS)).div_ceil(RETURNS).clamp(1, u64::from(STEPS)) as u8);
                if may && ms.saturating_sub(self.since) >= HELD {
                    self.phase = Phase::Fading { from: pull, last: pull, low: f32::from(pull), deep: f32::from(pull) };
                    self.next = ms;
                }
            }
            Phase::Fading { from, last, low, deep } => {
                *low = (*low + FOLLOWS * passed as f32 / 1000.0).min(f32::from(pull));
                *deep = (*deep - SINKS * passed as f32 / 1000.0).max(f32::from(pull));
                let pressed = f32::from(pull) - *low > f32::from(PRESS) || self.gone < STEPS && pull.saturating_sub(*from) > FAR;
                if !may || pressed || *deep - f32::from(pull) >= f32::from(BACK) {
                    self.phase = Phase::Present;
                    (self.at, self.since, self.next) = (pull, ms, ms);
                } else if self.gone < STEPS && ms >= self.next {
                    let yields = pull.saturating_sub(*last) > YIELDS;
                    (*last, *low) = (pull, f32::from(pull));
                    if yields {
                        self.next = ms + WAITS;
                    } else {
                        (self.gone, self.next) = (self.gone + 1, ms + FADES);
                    }
                }
            }
        }
        self.gone
    }
}

/// A vibration: when it began, and when it was last present.
#[derive(Clone, Copy, Debug, Default)]
struct Buzz(Option<(u64, u64)>);

impl Buzz {
    fn step(&mut self, on: bool, ms: u64) -> u8 {
        self.0 = self.0.filter(|&(_, last)| ms.saturating_sub(last) <= GAP);
        if on {
            self.0 = Some((self.0.map_or(ms, |(since, _)| since), ms));
        }
        let over = self.0.and_then(|(since, _)| ms.saturating_sub(since).checked_sub(LONG));
        over.map_or(0, |over| (over / FADES + 1).min(u64::from(STEPS)) as u8)
    }
}

static STATE: Mutex<([Pedal; 2], Buzz)> = Mutex::new((
    [Pedal { at: 0, since: 0, phase: Phase::Present, gone: 0, next: 0, ms: 0 }; 2],
    Buzz(None),
));

/// The state for the positions `pulls` of the triggers. `may`: whether the resistance of L2 and R2 may fade; `buzzes`:
/// whether a vibration of the engine or the wheels is present. `None`: no vehicle with pedals, or the option is off. While
/// the brake of a moving vehicle is pressed, that of the throttle does not fade either, and returns at once: the finger
/// goes back to it next.
pub(crate) fn step(pulls: [u8; 2], sees: Option<([bool; 2], bool)>, ms: u64) -> Rest {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((may, buzzes)) = sees else {
        *state = Default::default();
        return Rest::default();
    };
    let (pedals, buzz) = &mut *state;
    // At a standstill and in reverse L2 may fade: it holds the vehicle, or is the throttle.
    let may = [may[0], may[1] && (may[0] || pulls[0] < LET_GO)];
    let was = [pedals[0].gone, pedals[1].gone];
    let is = Rest { pedals: std::array::from_fn(|i| pedals[i].step(pulls[i], may[i], ms)), buzz: buzz.step(buzzes, ms) };
    if crate::haptics::measure::ON {
        static SAID: AtomicU32 = AtomicU32::new(0);
        for i in 0..2 {
            // The beginning of the return, and the end of the fading.
            let what = if was[i] == STEPS && is.pedals[i] < STEPS { "returns" } else if was[i] < STEPS && is.pedals[i] == STEPS { "has faded" } else { continue };
            if SAID.fetch_add(1, Relaxed) < 200 {
                tracing::info!("TEST rest: {} {what}, at {} of 255", ["L2", "R2"][i], pulls[i]);
            }
        }
    }
    is
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The state every 4 ms for the positions `pull(ms)` over `ms`.
    fn trace(p: &mut Pedal, from: u64, ms: u64, may: bool, pull: impl Fn(u64) -> u8) -> Vec<u8> {
        (0..ms / 4).map(|i| p.step(pull(4 * i), may, from + 4 * i)).collect()
    }

    fn held(pull: u8) -> Pedal {
        let mut p = Pedal::default();
        assert_eq!(trace(&mut p, 10_000, 2000, true, |_| pull).last(), Some(&STEPS));
        p
    }

    #[test]
    fn a_held_pedal_fades_in_single_steps() {
        for tremble in [0, 4] {
            let mut p = Pedal::default();
            let is = trace(&mut p, 10_000, 3000, true, |ms| if ms / 60 % 2 == 0 { 200 + tremble } else { 200 - tremble });
            assert!(is[..195].iter().all(|&g| g == 0), "in full for 0.8 s");
            assert!(is.windows(2).all(|w| w[1] == w[0] || w[1] == w[0] + 1));
            let done = 4 * is.iter().position(|&g| g == STEPS).unwrap();
            assert!((1400..1700).contains(&done), "{done} ms");
        }
        assert_eq!(held(255).gone, STEPS);
    }

    #[test]
    fn a_pedal_that_is_pressed_keeps_its_resistance() {
        // The whole travel in 1 to 8 s.
        for ms in [1000, 3000, 8000] {
            let is = trace(&mut Pedal::default(), 10_000, ms, true, |t| (t * 255 / ms) as u8);
            assert!(is.iter().all(|&g| g == 0), "{ms}");
        }
    }

    /// Below a constant force the trigger moves on by up to 2 of 255 with each step: this is not taken for a new press.
    #[test]
    fn a_trigger_that_yields_is_not_pressed() {
        for by in [1, 2] {
            let mut p = Pedal::default();
            let is: Vec<u8> = (0..1500).map(|i| p.step(180 + by * p.gone, true, 10_000 + 4 * i)).collect();
            assert!(is.windows(2).all(|w| w[1] >= w[0]) && is.last() == Some(&STEPS), "{by}");
        }
        // If it moves far, the fading waits and the resistance that is left remains.
        let mut p = Pedal::default();
        let is: Vec<u8> = (0..400).map(|i| p.step(150 + 10 * p.gone.min(10), true, 10_000 + 4 * i)).collect();
        assert!(is[399] < STEPS / 2, "{is:?}");
    }

    #[test]
    fn the_resistance_returns_as_soon_as_the_finger_moves() {
        let full = |p: &mut Pedal, to: u8| {
            let from = if p.at == 0 { 0 } else { p.at };
            let is = trace(p, 13_000, 500, true, |t| (i32::from(from) + (i32::from(to) - i32::from(from)) * t.min(200) as i32 / 200) as u8);
            assert!(is.windows(2).all(|w| w[1] <= w[0]), "without a jump: {is:?}");
            is[124] == 0
        };
        assert!(full(&mut held(150), 200) && full(&mut held(150), 170), "pressed on");
        assert!(full(&mut held(255), 185) && full(&mut held(255), 240) && full(&mut held(180), 165), "eased off");
        // The finger goes from the stop to a third of the travel in 80 ms and presses again: all of it is there.
        let mut p = held(255);
        let is = trace(&mut p, 13_000, 120, true, |t| if t < 80 { (255 - t) as u8 } else { 175 });
        assert!(is[..3].iter().all(|&g| g == STEPS) && is[25] == 0, "{is:?}");
        // One that trembles, or sinks slowly, holds it still.
        let still = |p: &mut Pedal, way: &dyn Fn(u64) -> u8| trace(p, 13_000, 5000, true, way).iter().all(|&g| g == STEPS);
        assert!(still(&mut held(180), &|t| if t / 60 % 2 == 0 { 185 } else { 175 }), "trembles");
        assert!(still(&mut held(180), &|t| (180 - 3 * t / 1000) as u8), "sinks");
        // Released: it is there at once.
        let mut p = held(255);
        assert_eq!((p.step(0, true, 13_000), p.step(255, true, 13_050)), (0, 0));
        // It fades again after the same time.
        assert_eq!(trace(&mut p, 13_054, 700, true, |_| 255).last(), Some(&0));
        assert_eq!(trace(&mut p, 13_754, 1300, true, |_| 255).last(), Some(&STEPS));
    }

    #[test]
    fn a_brake_fades_at_a_standstill_only() {
        let mut p = Pedal::default();
        assert!(trace(&mut p, 10_000, 5000, false, |_| 200).iter().all(|&g| g == 0));
        assert_eq!(trace(&mut p, 15_000, 780, true, |_| 200).last(), Some(&0));
        assert_eq!(trace(&mut p, 15_780, 1000, true, |_| 200).last(), Some(&STEPS));
        assert_eq!(trace(&mut p, 16_780, 300, false, |_| 200).last(), Some(&0));
    }

    /// The throttle has its resistance while the vehicle is braked. Without the brake, at a standstill and in reverse it fades.
    #[test]
    fn the_brake_brings_that_of_the_throttle_back() {
        let run = |may: [bool; 2], l2: u8, from: u64, ms: u64| (0..ms / 5).map(|i| step([l2, 200], Some((may, false)), from + 5 * i)).last().unwrap().pedals[1];
        let drives = [false, true];
        assert_eq!((step([0; 2], None, 1000), run(drives, 0, 2000, 3000)), (Rest::default(), STEPS));
        assert_eq!([run(drives, 120, 5000, 60), run(drives, 120, 5060, 3000), run(drives, 0, 8060, 700), run(drives, 0, 8760, 1500)], [0, 0, 0, STEPS]);
        // A burnout, or reversing with the foot on the other pedal.
        assert_eq!(run([true; 2], 200, 10_260, 3000), STEPS);
        step([0; 2], None, 20_000);
    }

    #[test]
    fn a_long_vibration_fades() {
        let mut b = Buzz::default();
        let mut to = |on: bool, from: u64, to: u64| (from..to).step_by(10).map(|ms| b.step(on, ms)).last().unwrap();
        assert_eq!([to(true, 1000, 2500), to(true, 2500, 2510), to(true, 2510, 2700), to(true, 2700, 3200)], [0, 1, 5, STEPS]);
        // A short gap does not begin a new one; a longer one does.
        assert_eq!([to(false, 3200, 3400), to(true, 3400, 3500), to(false, 3500, 4100), to(true, 4100, 4300)], [STEPS, STEPS, 0, 0]);
    }
}
