//! The light bar at full gas or full brake (issue #5): it blinks in the launcher's own
//! colour, and gets it back as you let go. Only its colour is changed, never its setup.

use std::time::Duration;

use crate::feel::Now;
use crate::ride::{Kind, Rolls};
use crate::trigger as t;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pedal {
    Gas,
    Brake,
}

/// A trigger this far down (of 255) is full; it stays so until it is under `LET_GO`.
const FULL: u8 = 235;
const LET_GO: u8 = 217;

/// The pedal held full now; `was`: the one before, for the hysteresis.
pub(crate) fn pedal(now: &Now, was: Option<Pedal>) -> Option<Pedal> {
    let drives = now.in_vehicle && !now.paused && !now.held_up && now.starting.is_none() && !now.air_start && !now.kayak && !now.inflatable;
    if !drives || matches!(now.kind, Kind::Plane | Kind::Helicopter) {
        return None;
    }
    let two_wheels = matches!(now.kind, Kind::Motorcycle | Kind::Bicycle);
    // What L2 does: astern in a boat, the gas reversing; nothing on two wheels pushed back.
    let l2 = if now.jetski && now.rolls != Rolls::Forward || now.kind == Kind::Boat {
        Some(Pedal::Gas)
    } else if two_wheels && now.rolls == Rolls::Back {
        None
    } else if now.kind == Kind::Other && !now.titles[0].is_some_and(t::is_vehicle_brake) {
        Some(Pedal::Gas)
    } else {
        Some(Pedal::Brake)
    };
    let full = |pull: u8, p: Pedal| pull >= FULL || was == Some(p) && pull >= LET_GO;
    match l2 {
        Some(p) if full(now.pulls[0], p) => Some(p),
        _ => full(now.pulls[1], Pedal::Gas).then_some(Pedal::Gas),
    }
}

/// The bar where the layer sets no colour: the pad's default, as SDL and VODKA have it.
pub(crate) const DEFAULT: [u8; 3] = [0, 0, 0x40];

/// How long each half of the blink lasts: 2 a second at full gas, 2.5 at full brake.
pub(crate) fn half(p: Pedal) -> Duration {
    Duration::from_millis(if p == Pedal::Gas { 250 } else { 200 })
}

/// No two changes of the colour come closer than this, whatever the pedals do (a start,
/// a flip, the end, gas and brake in turn): flashes 3 a second and over can harm, so
/// there are 2.5 at most.
pub(crate) const APART: Duration = Duration::from_millis(200);

/// The colour to show: theirs, or in the dark half a quarter of it (1) or none (2).
pub(crate) fn shade(theirs: [u8; 3], level: u8, dark: bool) -> [u8; 3] {
    match level {
        _ if !dark => theirs,
        1 => theirs.map(|v| v / 4),
        _ => [0; 3],
    }
}

/// The other mod that has the light bar, if any: DualSense PS5 (its own answer,
/// `ps5`; none from a version without it, before it drove the bar) or DualSense+.
pub(crate) fn owner(ps5: Option<u8>, plus: bool) -> Option<&'static str> {
    if ps5.is_some_and(|v| v != 0) {
        Some("DualSense PS5")
    } else if plus {
        Some("DualSense+")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trigger::Trigger;

    const BRAKE: Trigger = Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1]);

    fn car(pulls: [u8; 2]) -> Now {
        Now { in_vehicle: true, titles: [Some(BRAKE), None], rolls: Rolls::Forward, pulls, ..Now::default() }
    }

    #[test]
    fn full_gas_and_full_brake_are_found() {
        assert_eq!(pedal(&car([0, 240]), None), Some(Pedal::Gas));
        assert_eq!(pedal(&car([240, 0]), None), Some(Pedal::Brake));
        assert_eq!(pedal(&car([240, 240]), None), Some(Pedal::Brake), "both: L2's");
        assert_eq!(pedal(&car([200, 230]), None), None);
        // Let go a little: still full, until under LET_GO.
        assert_eq!(pedal(&car([0, 220]), Some(Pedal::Gas)), Some(Pedal::Gas));
        assert_eq!(pedal(&car([0, 220]), Some(Pedal::Brake)), None);
        assert_eq!(pedal(&car([220, 0]), Some(Pedal::Brake)), Some(Pedal::Brake));
        assert_eq!(pedal(&car([0, 216]), Some(Pedal::Gas)), None);
        // L2 as the gas: reversing, a boat astern, a jet ski backwards.
        let back = Now { titles: [Some(Trigger::Off), None], ..car([240, 0]) };
        assert_eq!(pedal(&back, None), Some(Pedal::Gas));
        assert_eq!(pedal(&Now { kind: Kind::Boat, ..car([240, 0]) }, None), Some(Pedal::Gas));
        let jetski = Now { kind: Kind::Motorcycle, jetski: true, ..car([240, 0]) };
        assert_eq!(pedal(&Now { rolls: Rolls::Unknown, ..jetski }, None), Some(Pedal::Gas));
        assert_eq!(pedal(&jetski, None), Some(Pedal::Brake));
        // A motorcycle pushed back: L2 is nothing, R2 still the gas.
        let bike = Now { kind: Kind::Motorcycle, rolls: Rolls::Back, ..car([240, 0]) };
        assert_eq!(pedal(&bike, None), None);
        assert_eq!(pedal(&Now { pulls: [240, 240], ..bike }, None), Some(Pedal::Gas));
        assert_eq!(pedal(&Now { rolls: Rolls::Forward, ..bike }, None), Some(Pedal::Brake));
    }

    #[test]
    fn not_where_nothing_is_driven() {
        let full = car([255, 255]);
        for now in [
            Now { in_vehicle: false, ..full },
            Now { paused: true, ..full },
            Now { held_up: true, ..full },
            Now { starting: Some(crate::feel::Start::Bike), ..full },
            Now { air_start: true, ..full },
            Now { kayak: true, ..full },
            Now { inflatable: true, ..full },
            Now { kind: Kind::Plane, ..full },
            Now { kind: Kind::Helicopter, ..full },
        ] {
            assert_eq!(pedal(&now, Some(Pedal::Brake)), None, "{now:?}");
        }
    }

    #[test]
    fn it_blinks_at_2_or_2_and_a_half_a_second() {
        assert_eq!(half(Pedal::Gas), Duration::from_millis(250));
        assert_eq!(half(Pedal::Brake), Duration::from_millis(200));
        // Under 3 flashes a second, the halves never under the least gap.
        for p in [Pedal::Gas, Pedal::Brake] {
            assert!(half(p) >= APART);
        }
        // A flash is two changes: dark and back.
        assert!(APART * 2 > Duration::from_secs(1) / 3);
    }

    #[test]
    fn dimmed_or_dark() {
        let theirs = [200, 100, 7];
        assert_eq!(shade(theirs, 1, false), theirs);
        assert_eq!(shade(theirs, 2, false), theirs);
        assert_eq!(shade(theirs, 1, true), [50, 25, 1]);
        assert_eq!(shade(theirs, 2, true), [0; 3]);
    }

    #[test]
    fn another_mods_light_bar_is_left_alone() {
        assert_eq!(owner(None, false), None);
        assert_eq!(owner(Some(0), false), None, "DualSense PS5 with its lights off");
        assert_eq!(owner(Some(1), false), Some("DualSense PS5"));
        assert_eq!(owner(Some(0), true), Some("DualSense+"));
        assert_eq!(owner(Some(1), true), Some("DualSense PS5"));
    }
}
