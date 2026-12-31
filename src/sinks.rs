//! The player's car or motorcycle sinks: the moment at which the water stops its engine, for the light bar
//! ([`crate::light::drowns`]) and for L2 and R2, which have no resistance from then on (feel.rs).
//!
//! The water alone is no sign of it: cars drive through it, stay afloat for a while, and their engine goes on for some seconds even at
//! the bottom. The engine has to stop while the vehicle is in the water with the player in it.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::ride::Kind;
use crate::vh::Api;

/// GET_ENTITY_SUBMERGED_LEVEL (entity) -> float.
const SUBMERGED: u64 = 0xC026_17CE_B588_3C08;
/// Share of the vehicle that is in the water when its engine drowns, at least; below the second one the vehicle is out of the water
/// again.
const IN_WATER: f32 = 0.5;
const OUT_OF_IT: f32 = 0.2;
/// For how long after the engine has stopped the water is looked for (ms), as the vehicle may still be going under; and the interval
/// between two looks.
const LATE: u64 = 2000;
const LOOKS: u64 = 100;

/// The vehicle that the player is in.
struct Car {
    entity: [u64; 2],
    /// When its engine last ran, and when it drowned (ms).
    ran: Option<u64>,
    drowned: Option<u64>,
    looked: u64,
}

impl Car {
    const NONE: Self = Self { entity: [0; 2], ran: None, drowned: None, looked: 0 };

    /// One frame at the time `at` (ms) in the vehicle `entity`, whose engine runs if `runs`. `water`: queries how much of the vehicle is
    /// in the water (0 to 1). Returns when the engine drowned.
    fn step(&mut self, at: u64, entity: [u64; 2], runs: bool, water: impl FnOnce() -> f32) -> Option<u64> {
        if entity != self.entity {
            *self = Self { entity, ..Self::NONE };
        }
        if runs {
            (self.ran, self.drowned) = (Some(at), None);
            return None;
        }
        let due = self.drowned.is_some() || self.ran.is_some_and(|ran| at.saturating_sub(ran) <= LATE);
        if due && at.saturating_sub(self.looked) >= LOOKS {
            self.looked = at;
            let level = water();
            if self.drowned.is_none() && level >= IN_WATER {
                self.drowned = Some(at);
            } else if level < OUT_OF_IT {
                self.drowned = None;
            }
        }
        self.drowned
    }
}

static CAR: Mutex<Car> = Mutex::new(Car::NONE);
/// When the engine of the player's vehicle drowned (ms); 0: it has not.
static DROWNED: AtomicU64 = AtomicU64::new(0);

/// Called by the script in every frame in which the player is in `vehicle`; `at`: ms.
pub(crate) fn poll(api: &Api, vehicle: [u64; 2], at: u64) {
    let road = matches!(crate::ride::kind(), None | Some(Kind::Other | Kind::Motorcycle)) && !crate::ride::jetski();
    if !road || !api.has(SUBMERGED) {
        return leaves();
    }
    let engine = crate::telemetry::engine();
    let water = || Some(f32::from_bits(api.ask(SUBMERGED, &vehicle)[0] as u32)).filter(|v| v.is_finite()).unwrap_or(0.0);
    let drowned = CAR.lock().unwrap_or_else(|e| e.into_inner()).step(at, vehicle, engine.is_some_and(|e| e.on && crate::light::runs(&e)), water);
    let was = DROWNED.swap(drowned.map_or(0, |at| at.max(1)), Relaxed);
    if was == 0 && drowned.is_some() {
        tracing::info!("vehicle: its engine has drowned, {:.2} of it in the water", water());
    }
    tell(at, engine, water);
}

/// The player is in no such vehicle.
pub(crate) fn leaves() {
    if DROWNED.swap(0, Relaxed) != 0 {
        tracing::info!("vehicle: out of the one whose engine has drowned");
    }
    *CAR.lock().unwrap_or_else(|e| e.into_inner()) = Car::NONE;
}

/// The time since the engine of the player's vehicle has drowned (ms). None: it has not.
pub(crate) fn since(at: u64) -> Option<u64> {
    let drowned = DROWNED.load(Relaxed);
    (drowned != 0).then(|| at.saturating_sub(drowned))
}

/// Diagnostic builds: how far the vehicle is in the water, twice a second while it is in it.
fn tell(at: u64, engine: Option<crate::telemetry::Engine>, water: impl FnOnce() -> f32) {
    static TOLD: Mutex<(u32, u64)> = Mutex::new((0, 0));
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if !crate::haptics::measure::ON || told.0 >= 200 || at.saturating_sub(told.1) < 500 {
        return;
    }
    told.1 = at;
    let level = water();
    if level > 0.05 {
        told.0 += 1;
        let engine = engine.map_or("not known".to_owned(), |e| format!("{}, {:.0} rpm", if e.on { "on" } else { "off" }, e.rpm));
        tracing::info!("TEST sinks: {level:.2} of the vehicle in the water, engine {engine}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAR: [u64; 2] = [5, 1];

    /// Frames of 33 ms: the times (ms) at which the engine counts as drowned, from the first to the last one. `runs` and `water`: by the time.
    fn over(ms: u64, runs: impl Fn(u64) -> bool, water: impl Fn(u64) -> f32) -> Option<(u64, u64)> {
        let mut car = Car::NONE;
        let all: Vec<u64> = (0..ms / 33).map(|n| 1000 + 33 * n).filter(|&at| car.step(at, CAR, runs(at - 1000), || water(at - 1000)).is_some()).map(|at| at - 1000).collect();
        Some((*all.first()?, *all.last()?))
    }

    /// The engine goes on for seconds at the bottom, then stops.
    #[test]
    fn the_engine_drowns_when_it_stops_in_the_water() {
        let (first, last) = over(20_000, |ms| ms < 6000, |ms| if ms < 200 { 0.0 } else { 1.0 }).unwrap();
        assert!((6000..=6150).contains(&first) && last > 19_900, "{first} {last}");
        // It stops as the car floats, and the car goes under a second later.
        let (first, _) = over(20_000, |ms| ms < 6000, |ms| if ms < 7000 { 0.4 } else { 0.9 }).unwrap();
        assert!((7000..=7150).contains(&first), "{first}");
    }

    #[test]
    fn neither_water_nor_a_stopped_engine_is_enough() {
        assert_eq!(over(20_000, |_| true, |_| 1.0), None, "it drives through the water");
        assert_eq!(over(20_000, |ms| ms < 6000, |_| 0.3), None, "a ford: the wheels are in the water");
        assert_eq!(over(20_000, |_| false, |_| 1.0), None, "a wreck that lies in the water");
        assert_eq!(over(20_000, |ms| ms < 6000, |ms| if ms < 12_000 { 0.0 } else { 1.0 }), None, "it was switched off long before");
    }

    #[test]
    fn it_is_over_out_of_the_water_or_as_the_engine_runs() {
        let (_, last) = over(20_000, |ms| ms < 6000, |ms| if ms < 9000 { 1.0 } else { 0.1 }).unwrap();
        assert!((8900..=9150).contains(&last), "{last}");
        let (_, last) = over(20_000, |ms| !(6000..9000).contains(&ms), |_| 1.0).unwrap();
        assert!((8950..=9000).contains(&last), "{last}");
        // Another vehicle: its engine has not run yet.
        let mut car = Car::NONE;
        assert_eq!((car.step(1000, CAR, true, || 1.0), car.step(1033, CAR, false, || 1.0)), (None, Some(1033)));
        assert_eq!(car.step(1200, [6, 1], false, || 1.0), None);
    }
}
