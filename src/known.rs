//! A car that the police know: the light bar warns as the player gets into it (light.rs).
//!
//! The police of the title remember the vehicles of a crime, also after a chase, and compare them with the vehicle that a ped
//! uses; the icon of a car below the wanted stars stands for the same.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use crate::ride::VEHICLE_USING;
use crate::vh::Api;

/// (ped as two cells, faction (0: the police in charge of the place), compare with the case in progress, not used, compare with
/// what is known from earlier ones, a search option) -> int: 3 the ped's vehicle is recognized, 1 it is not, or there is none.
/// The title's own condition for a recognized vehicle passes the same values.
const RECOGNITION: u64 = 0x030E_16E5_AB6D_70F9;
const RECOGNIZED: i32 = 3;
/// IS_PED_SITTING_IN_ANY_VEHICLE (ped) -> bool: not while getting in or out (top.rs).
const SITS: u64 = 0x1246_0107_7D95_5A79;
/// Time after the player has sat down within which the title may still answer (ms).
const LATEST: u64 = 2500;
/// The same vehicle again within this time after it was left is still the same exit (ms).
const EXITS: u64 = 2000;
/// A longer interval between two looks is a pause, or the first look (ms).
const PAUSE: u64 = 1000;
/// Duration of the warning (ms): the two colours three times.
pub(crate) const WARNS: u64 = 6 * crate::light::QUICK;

struct Enters {
    /// The vehicle that the player uses, from the moment at which the player begins to get in; zeros: none.
    vehicle: [u64; 2],
    /// Since when the player has been sitting in it (ms).
    sat: Option<u64>,
    /// Nothing more is asked for this vehicle.
    done: bool,
    /// The last vehicle that was left, and when (ms); and the time of the last look (ms).
    left: ([u64; 2], u64),
    seen: u64,
}

impl Enters {
    const NEW: Self = Self { vehicle: [0; 2], sat: None, done: true, left: ([0; 2], 0), seen: 0 };

    /// One look. `calm`: no loading screen and no switch to the other character, after which the player may be in a vehicle
    /// without having got in. Returns whether the warning begins.
    fn step(&mut self, at: u64, vehicle: [u64; 2], sits: bool, calm: bool, recognized: impl FnOnce() -> bool) -> bool {
        let gone = at.saturating_sub(std::mem::replace(&mut self.seen, at)) > PAUSE;
        if vehicle != self.vehicle {
            if self.vehicle != [0; 2] {
                self.left = (self.vehicle, at);
            }
            let returns = vehicle == self.left.0 && at.saturating_sub(self.left.1) < EXITS;
            (self.vehicle, self.sat, self.done) = (vehicle, None, vehicle == [0; 2] || gone || !calm || returns);
        }
        if sits && self.sat.is_none() {
            self.sat = Some(at);
        }
        self.done |= self.sat.is_some_and(|since| at.saturating_sub(since) > LATEST);
        if self.done || !recognized() {
            return false;
        }
        self.done = true;
        true
    }
}

/// When the last warning began (ms; 0: never).
static WARNED: AtomicU64 = AtomicU64::new(0);

/// Whether the light bar warns at `at` (ms).
pub(crate) fn warns(at: u64) -> bool {
    let from = WARNED.load(Relaxed);
    from != 0 && at.saturating_sub(from) < WARNS
}

/// Called by the script ten times per second while the option is on; `calm`: see [`Enters::step`].
pub(crate) fn poll(api: &Api, player: [u64; 2], at: u64, calm: bool) {
    static ENTERS: Mutex<Enters> = Mutex::new(Enters::NEW);
    if ![VEHICLE_USING, SITS, RECOGNITION].iter().all(|&id| api.has(id)) {
        return;
    }
    let vehicle = api.ask(VEHICLE_USING, &[player[0], player[1], 0]);
    let sits = vehicle != [0; 2] && api.ask(SITS, &player)[0] & 0xFF != 0;
    let recognized = || api.ask(RECOGNITION, &[player[0], player[1], 0, 1, 1, 1, 1])[0] as i32 == RECOGNIZED;
    if ENTERS.lock().unwrap_or_else(|e| e.into_inner()).step(at, vehicle, sits, calm, recognized) {
        WARNED.store(at, Relaxed);
        static LINES: AtomicU32 = AtomicU32::new(0);
        if LINES.fetch_add(1, Relaxed) < 50 {
            tracing::info!("light bar: the police know this vehicle ({})", if sits { "after sitting down" } else { "while getting in" });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAR: [u64; 2] = [5, 1];
    const OTHER: [u64; 2] = [6, 1];

    /// Looks every 100 ms from `at` on for `ms`: at which of them the warning begins.
    fn looks(enters: &mut Enters, at: &mut u64, ms: u64, vehicle: [u64; 2], sits: bool, recognized: bool) -> Vec<u64> {
        let from = *at;
        let mut begins = Vec::new();
        while *at < from + ms {
            if enters.step(*at, vehicle, sits, true, || recognized) {
                begins.push(*at - from);
            }
            *at += 100;
        }
        begins
    }

    #[test]
    fn it_warns_once_per_vehicle_and_only_while_getting_in() {
        let (mut enters, mut at) = (Enters::NEW, 10_000);
        assert!(looks(&mut enters, &mut at, 1000, [0; 2], false, false).is_empty());
        // Recognized at once, before the player sits.
        assert_eq!(looks(&mut enters, &mut at, 1500, CAR, false, true), [0]);
        assert!(looks(&mut enters, &mut at, 60_000, CAR, true, true).is_empty());
        // Getting out, with a moment in which the title names no vehicle.
        assert!(looks(&mut enters, &mut at, 800, CAR, false, true).is_empty());
        assert!(looks(&mut enters, &mut at, 200, [0; 2], false, true).is_empty());
        assert!(looks(&mut enters, &mut at, 300, CAR, false, true).is_empty());
        assert!(looks(&mut enters, &mut at, 5000, [0; 2], false, true).is_empty());
        // Back into the same one later: again.
        assert_eq!(looks(&mut enters, &mut at, 1000, CAR, false, true), [0]);
        // From one vehicle into another one that is known only once the player sits in it.
        assert!(looks(&mut enters, &mut at, 1200, OTHER, false, false).is_empty());
        assert_eq!(looks(&mut enters, &mut at, 1000, OTHER, true, true), [0]);
    }

    #[test]
    fn it_does_not_warn_while_driving() {
        let (mut enters, mut at) = (Enters::NEW, 10_000);
        looks(&mut enters, &mut at, 1000, [0; 2], false, false);
        assert!(looks(&mut enters, &mut at, 6000, CAR, true, false).is_empty());
        assert!(looks(&mut enters, &mut at, 1000, CAR, true, true).is_empty(), "seen by the police during the drive");
        // In a vehicle at the first look, after a pause, or after a loading screen.
        for (first, calm) in [(true, true), (false, false)] {
            let mut enters = Enters::NEW;
            if !first {
                enters.step(9_900, [0; 2], false, true, || false);
            }
            assert!(!enters.step(10_000, CAR, true, calm, || true) && !enters.step(10_100, CAR, true, true, || true));
        }
    }
}
