//! Nitrous injection of a vehicle: when it begins and when it ends.
//! haptics/nitrous.rs generates the effects in the grips, pedals.rs those on R2.
//!
//! The title keeps the level of the bottle, its capacity and whether gas is being injected in the component of the engine, which
//! telemetry.rs reads in every frame. IS_NITROUS_ACTIVE returns the same flag. Measured: an injection lasts about 3 s and
//! increases the acceleration by 1.7 m/s².

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::haptics::measure::ON;
use crate::haptics::nitrous::{Does, does, wanted};
use crate::pedals::ticks;

/// Offset in the component of the engine: level and capacity (f32; 0 without such a system), and whether gas is being injected
/// (one byte).
pub(crate) const FIELDS: usize = 0xA4;
/// A state that was not updated for this long (ms) is no longer valid, as in the pause menu.
const STALE: u64 = 400;

/// The system in one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Bottle {
    level: f32,
    capacity: f32,
    active: bool,
}

impl Bottle {
    /// None: the vehicle has no such system, or the values are not plausible.
    fn new([level, capacity, active]: [u32; 3]) -> Option<Self> {
        let [level, capacity] = [level, capacity].map(f32::from_bits);
        let plausible = capacity > 0.0 && capacity < 1e6 && (-0.001..=1.001).contains(&(level / capacity)) && active & 0xFF <= 1;
        plausible.then_some(Self { level, capacity, active: active & 0xFF == 1 })
    }
}

struct State {
    /// Start of the current injection (ms).
    since: Option<u64>,
    /// For the log: the capacity that was logged last.
    told: f32,
}

impl State {
    const NEW: Self = Self { since: None, told: 0.0 };

    /// The state can no longer be read, as after the vehicle was left. An injection in progress ends with the duration 0:
    /// its end was not observed.
    fn stops(&mut self) -> Option<Does> {
        self.since.take().map(|_| Does::Ends(0))
    }

    /// One frame at `ms`.
    fn step(&mut self, bottle: Option<Bottle>, ms: u64) -> Option<Does> {
        let Some(bottle) = bottle else { return self.stops() };
        match (self.since, bottle.active) {
            (None, true) => {
                self.since = Some(ms);
                Some(Does::Begins)
            }
            (Some(since), false) => {
                self.since = None;
                Some(Does::Ends(ms.saturating_sub(since)))
            }
            _ => None,
        }
    }
}

static STATE: Mutex<State> = Mutex::new(State::NEW);
/// Start of the current injection (ms, 0: none), and time of the last frame.
static SINCE: AtomicU64 = AtomicU64::new(0);
static AT: AtomicU64 = AtomicU64::new(0);

/// Whether one of the enabled options needs the state.
fn asked() -> bool {
    wanted() || crate::settings::options().drive.nitrous > 0
}

/// Time (ms) since the current injection began; None: none.
pub(crate) fn lasts(ms: u64) -> Option<u64> {
    let since = SINCE.load(Relaxed);
    (since != 0 && ms.saturating_sub(AT.load(Relaxed)) <= STALE).then(|| ms.saturating_sub(since))
}

/// Whether the script has stopped at `ms`, as in the pause menu; the state is then that of the last frame.
pub(crate) fn halts(ms: u64) -> bool {
    is_stale(AT.load(Relaxed), ms)
}

fn is_stale(at: u64, ms: u64) -> bool {
    at != 0 && ms.saturating_sub(at) > STALE
}

/// Called every frame on the title's thread with the fields of the component. None: they cannot be read.
pub(crate) fn frame(fields: Option<[u32; 3]>) {
    if !asked() {
        return clear();
    }
    let (bottle, ms) = (fields.and_then(Bottle::new), ticks());
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let event = state.step(bottle, ms);
    (SINCE.store(state.since.unwrap_or(0), Relaxed), AT.store(ms, Relaxed));
    if let Some(event) = event {
        does(event);
    }
    if ON && let Some(bottle) = bottle {
        if state.told != bottle.capacity {
            state.told = bottle.capacity;
            tracing::info!("nitrous: {:.2} of {:.2} in the bottle", bottle.level, bottle.capacity);
        }
        if let Some(event) = event {
            tracing::info!("nitrous: {event:?}, {:.2} of {:.2} left; the title's trigger effects: {:?}", bottle.level, bottle.capacity, crate::title::effects());
        }
    }
}

/// The player is not driving, or no enabled option needs the state.
pub(crate) fn clear() {
    if AT.swap(0, Relaxed) != 0 {
        SINCE.store(0, Relaxed);
        let mut was = std::mem::replace(&mut *STATE.lock().unwrap_or_else(|e| e.into_inner()), State::NEW);
        if let Some(event) = was.stops() {
            does(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bottle(level: f32, active: bool) -> Option<Bottle> {
        Bottle::new([level.to_bits(), 5.0f32.to_bits(), 0xCDCD_CD00 | u32::from(active)])
    }

    #[test]
    fn only_plausible_values_are_a_bottle() {
        assert_eq!(bottle(5.0, false), Some(Bottle { level: 5.0, capacity: 5.0, active: false }));
        assert!(bottle(0.0, true).is_some_and(|b| b.active));
        for [level, capacity] in [[0.0, 0.0], [1.0, f32::NAN], [f32::NAN, 5.0], [9.0, 5.0], [-1.0, 5.0], [1.0, f32::INFINITY]] {
            assert_eq!(Bottle::new([level.to_bits(), capacity.to_bits(), 0]), None, "{level} of {capacity}");
        }
        assert_eq!(Bottle::new([1.0f32.to_bits(), 5.0f32.to_bits(), 7]), None);
    }

    #[test]
    fn an_injection_begins_and_ends_once() {
        let mut state = State::NEW;
        assert_eq!(state.step(bottle(5.0, false), 1000), None);
        assert_eq!(state.step(bottle(5.0, true), 1033), Some(Does::Begins));
        assert_eq!(state.step(bottle(3.0, true), 2000), None);
        assert_eq!(state.step(bottle(0.0, false), 4033), Some(Does::Ends(3000)));
        // Interrupted for a moment: it begins again, as its end has stopped the pops.
        assert_eq!(state.step(bottle(1.0, true), 4100), Some(Does::Begins));
        assert_eq!(state.step(bottle(1.0, false), 4200), Some(Does::Ends(100)));
        assert_eq!(state.step(bottle(1.0, true), 4900), Some(Does::Begins));
        // Another vehicle: it is over at once, without an observed end.
        assert_eq!((state.step(None, 5000), state.since), (Some(Does::Ends(0)), None));
        assert_eq!((state.step(None, 5033), state.stops()), (None, None));
    }

    #[test]
    fn a_state_without_updates_is_stale() {
        assert_eq!([(0, 9000), (9000, 9000), (9000, 9000 + STALE), (9000, 9001 + STALE)].map(|(at, ms)| is_stale(at, ms)), [false, false, false, true]);
    }
}
