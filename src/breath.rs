//! The air that the player has left under water, for the light bar: from [`LAST`] seconds before its end on, the bar
//! flashes over the water colour, faster and faster, and in another colour once no air is left (light.rs).
//!
//! The title reports a value that decreases while the player is under water. How fast it decreases can depend on the
//! character and on the swimming speed. The time left is therefore calculated from the measured rate, in the title's own
//! time. If the value does not decrease, as with a diving apparatus, nothing is shown.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use crate::vh::Api;

/// _GET_PED_UNDERWATER_BREATH_REMAINING (ped) -> float.
const REMAINS: u64 = 0x25E9_6F6F_9C85_BA19;
/// Time before the end of the air from which on the bar flashes (s), and the interval between two flashes then and at the
/// end (ms).
const LAST: f32 = 15.0;
const EVERY: [f32; 2] = [2000.0, 800.0];
/// Time over which the rate is measured (s), and the shortest one for a first result.
const SPAN: [f64; 2] = [4.0, 1.5];
/// A rate below this share of the highest value of the dive per second means that the air does not run out.
const SLOWLY: f32 = 0.001;
/// Below this share of the highest value of the dive no air is left.
const NONE: f32 = 0.005;

/// One dive.
struct Breath {
    /// The values of the last seconds with their times (s), the oldest first.
    was: Vec<(f64, f32)>,
    /// Highest value of the dive.
    most: f32,
    /// When the bar last flashed (ms).
    flashed: Option<u64>,
}

impl Breath {
    const NEW: Self = Self { was: Vec::new(), most: 0.0, flashed: None };

    /// The time left (s) for the value `air` at the time `at` (s); 0: none. None: not known yet, or the air does not run out.
    fn left(&mut self, at: f64, air: f32) -> Option<f32> {
        if self.was.last().is_some_and(|w| !(0.0..1.0).contains(&(at - w.0))) {
            self.was.clear();
        }
        self.most = self.most.max(air);
        self.was.push((at, air));
        // One value from before the span is kept, so that the span is always covered.
        while self.was.len() > 2 && at - self.was[1].0 >= SPAN[0] {
            self.was.remove(0);
        }
        if self.most > 0.0 && air <= NONE * self.most {
            return Some(0.0);
        }
        let (from, had) = self.was[0];
        let took = at - from;
        let rate = (had - air) / took.max(0.1) as f32;
        (took >= SPAN[1] && rate > SLOWLY * self.most).then(|| air / rate)
    }

    /// Whether the bar flashes now, `ms` in real time, with this time left (s).
    fn flashes(&mut self, ms: u64, left: Option<f32>) -> bool {
        let Some(left) = left.filter(|left| *left <= LAST) else {
            self.flashed = None;
            return false;
        };
        let every = EVERY[1] + (EVERY[0] - EVERY[1]) * left / LAST;
        let now = self.flashed.is_none_or(|was| ms.saturating_sub(was) >= every as u64);
        if now {
            self.flashed = Some(ms);
        }
        now
    }
}

/// When the bar last flashed (ms; 0: it does not), and whether no air is left.
static FLASHED: AtomicU64 = AtomicU64::new(0);
static OUT: AtomicBool = AtomicBool::new(false);

/// Called by the script about ten times per second. `under`: whether the player is under water; `ms`: real time.
pub(crate) fn poll(api: &Api, ped: [u64; 2], under: bool, ms: u64) {
    static DIVE: Mutex<Option<Breath>> = Mutex::new(None);
    let mut dive = DIVE.lock().unwrap_or_else(|e| e.into_inner());
    if !under || !api.has(REMAINS) {
        if dive.take().is_some() {
            FLASHED.store(0, Relaxed);
        }
        return;
    }
    let air = f32::from_bits(api.ask(REMAINS, &ped)[0] as u32);
    let begins = dive.is_none();
    let breath = dive.get_or_insert(Breath::NEW);
    // The title's time does not advance in a menu, and is slower in slow motion.
    let at = crate::ground::clock(crate::title::base()).map_or(ms as f64, f64::from) / 1000.0;
    let left = if air.is_finite() { breath.left(at, air) } else { None };
    if breath.flashes(ms, left) {
        OUT.store(left == Some(0.0), Relaxed);
        FLASHED.store(ms.max(1), Relaxed);
    } else if breath.flashed.is_none() {
        FLASHED.store(0, Relaxed);
    }
    tell(begins, at, air, left);
}

/// The time since the last flash (ms), and whether no air is left. None: enough air.
pub(crate) fn low(ms: u64) -> Option<(u64, bool)> {
    let at = FLASHED.load(Relaxed);
    (at != 0).then(|| (ms.saturating_sub(at), OUT.load(Relaxed)))
}

/// Diagnostic builds: the value every two seconds, for the first dives.
fn tell(begins: bool, at: f64, air: f32, left: Option<f32>) {
    if !crate::haptics::measure::ON {
        return;
    }
    static TOLD: Mutex<(u32, f64)> = Mutex::new((0, 0.0));
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if told.0 < 200 && (begins || !(0.0..2.0).contains(&(at - told.1))) {
        *told = (told.0 + 1, at);
        tracing::info!("light bar: air under water {air:.3}, left {}", left.map_or("unknown".into(), |s| format!("{s:.1} s")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dive in steps of 100 ms: the times of the flashes (s), with whether no air was left. `air`: the value at each time.
    fn dive(long: f64, air: impl Fn(f64) -> f32) -> Vec<(f64, bool)> {
        let mut breath = Breath::NEW;
        (0..(10.0 * long) as u64).filter_map(|n| {
            let at = n as f64 / 10.0;
            let left = breath.left(at, air(at));
            breath.flashes(100 * n, left).then_some((at, left == Some(0.0)))
        }).collect()
    }

    /// The last 15 seconds, whatever the unit of the value and the rate at which it decreases.
    #[test]
    fn it_flashes_faster_and_faster_until_nothing_is_left() {
        for (most, lasts) in [(60.0f32, 60.0f64), (1.0, 60.0), (100.0, 45.0), (30_000.0, 90.0)] {
            let all = dive(lasts + 6.0, |at| (most * (1.0 - at / lasts) as f32).max(0.0));
            let (last, none): (Vec<(f64, bool)>, Vec<(f64, bool)>) = all.iter().partition(|f| !f.1);
            assert!((lasts - 15.2..=lasts - 14.8).contains(&last[0].0) && (10..=14).contains(&last.len()), "{most}: {last:?}");
            let apart: Vec<f64> = last.windows(2).map(|w| w[1].0 - w[0].0).collect();
            assert!((1.8..=2.05).contains(&apart[0]) && *apart.last().unwrap() < 1.2 && apart.windows(2).all(|w| w[1] <= w[0] + 0.11), "{apart:?}");
            assert!((lasts - 0.6..=lasts + 0.9).contains(&none[0].0) && none.windows(2).all(|w| (0.75..=0.95).contains(&(w[1].0 - w[0].0))), "{none:?}");
        }
    }

    /// Faster strokes use the air up sooner: the time left follows the rate.
    #[test]
    fn it_follows_the_rate() {
        // 40 of 60 s are left; then three times as fast.
        let all = dive(40.0, |at| if at < 20.0 { 60.0 - at as f32 } else { (40.0 - 3.0 * (at as f32 - 20.0)).max(0.0) });
        assert!((21.0..24.5).contains(&all[0].0), "{:?}", all[0]);
    }

    #[test]
    fn with_enough_air_or_without_a_value_nothing_is_shown() {
        assert!(dive(40.0, |_| 1800.0).is_empty() && dive(40.0, |_| 0.0).is_empty() && dive(40.0, |at| 1800.0 - at as f32).is_empty());
        // The air is back, as at the surface.
        let mut breath = Breath::NEW;
        let mut flashes = |n: u64, air: f32| { let left = breath.left(n as f64 / 10.0, air); breath.flashes(100 * n, left) };
        assert!((0..100).any(|n| flashes(n, 15.0 - n as f32 / 10.0)) && !(100..160).any(|n| flashes(n, 60.0)));
    }
}
