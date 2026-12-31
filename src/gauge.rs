//! The fuel in the tank of the player's vehicle, for the five player lights (light.rs, out.rs): while the player drives, and
//! while the vehicle is refuelled.
//!
//! The title fills the tank only when its refuelling scene is over. Until then the level rises here, for as long as the fuel
//! flows ([`crate::ride::nozzle`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::light::Fuel;
use crate::ride::PETROL;
use crate::settings;
use crate::vh::Api;

/// Interval between two readings of the tank while driving (ms).
const EVERY: u64 = 500;
/// Time in which an empty tank fills up at the pump (ms).
const FILLS: f32 = 10_000.0;
/// A longer interval between two frames is a pause, in which nothing flows (ms); and the time after which the last report is no
/// longer valid, as in the pause menu.
const PAUSE: u64 = 250;
const STALE: u64 = 1000;
/// With the option for getting in and a low level: how long the gauge is shown after getting in (ms), the level below which it
/// stays on, and the one above which it goes off again (thousandths).
const SHOWN: u64 = 6000;
const LOW: [u16; 2] = [200, 220];

/// The tank of the vehicle that the player drives or refuels.
struct Tank {
    /// Its content as a share (0 to 1); None: no tank, or not known.
    share: Option<f32>,
    /// When the player got in, when the tank was last read, and the time of the last report (ms).
    since: u64,
    read: u64,
    told: u64,
    /// The level at the pump, which rises while the fuel flows; None: the vehicle is not being refuelled.
    fills: Option<f32>,
    /// The level is low, for the option that shows it only then.
    low: bool,
}

/// A share from the capacity and the content that the title returns (litres).
fn share_of([capacity, level]: [f32; 2]) -> Option<f32> {
    (capacity.is_finite() && level.is_finite() && capacity > 0.1).then(|| (level / capacity).clamp(0.0, 1.0))
}

impl Tank {
    const NEW: Self = Self { share: None, since: 0, read: 0, told: 0, fills: None, low: false };

    /// One frame at the wheel. `fresh`: another vehicle than before.
    fn drives(&mut self, at: u64, fresh: bool, read: impl FnOnce() -> Option<[f32; 2]>) {
        if fresh {
            *self = Self { since: at, ..Self::NEW };
        }
        (self.told, self.fills) = (at, None);
        if fresh || at.saturating_sub(self.read) >= EVERY {
            self.read = at;
            self.share = read().and_then(share_of);
        }
    }

    /// One frame at the pump, with the nozzle in the player's hand. `level`: capacity and content by the title; `flows`: the fuel
    /// flows; `full`: the tank is full.
    fn pumps(&mut self, at: u64, level: Option<[f32; 2]>, flows: bool, full: bool) {
        let passed = at.saturating_sub(std::mem::replace(&mut self.told, at));
        let from = self.fills.or_else(|| level.and_then(share_of)).or(self.share);
        let more = if flows && passed <= PAUSE { passed as f32 / FILLS } else { 0.0 };
        self.fills = from.map(|share| if full { 1.0 } else { (share + more).min(1.0) });
    }

    /// The level that the lights show at `at`, in thousandths, and whether the tank is being filled. `low`: only for a while after
    /// getting in and with a low level.
    fn shown(&mut self, at: u64, driving: Option<settings::Fuel>, filling: bool) -> Option<Fuel> {
        if at.saturating_sub(self.told) >= STALE {
            return None;
        }
        let thousandths = |share: f32| (1000.0 * share).round() as u16;
        if let Some(share) = self.fills {
            return filling.then(|| Fuel { share: thousandths(share), fills: true });
        }
        let share = thousandths(self.share?);
        self.low = share < LOW[usize::from(self.low)];
        let shown = match driving? {
            settings::Fuel::Always => true,
            settings::Fuel::Low => self.low || at.saturating_sub(self.since) < SHOWN,
        };
        shown.then_some(Fuel { share, fills: false })
    }
}

static TANK: Mutex<Tank> = Mutex::new(Tank::NEW);

fn ticks() -> u64 {
    // SAFETY: only reads the clock.
    unsafe { GetTickCount64() }
}

/// What the player lights show of the tank; None: nothing, or the option is off.
pub(crate) fn shown() -> Option<Fuel> {
    let (driving, filling) = (settings::fuel_lights(), settings::refuel_lights());
    if driving.is_none() && !filling {
        return None;
    }
    TANK.lock().unwrap_or_else(|e| e.into_inner()).shown(ticks(), driving, filling)
}

/// The content of the tank of the vehicle that the player drives, in thousandths, whatever the lights show: for the gauge check as
/// the engine starts.
pub(crate) fn level() -> Option<Fuel> {
    TANK.lock().unwrap_or_else(|e| e.into_inner()).shown(ticks(), Some(settings::Fuel::Always), false)
}

/// Capacity and content of the tank of a vehicle (litres), by the title.
pub(crate) fn tank(api: &Api, vehicle: [u64; 2]) -> Option<[f32; 2]> {
    let (mut capacity, mut level) = (0f32, 0f32);
    api.has(PETROL).then(|| api.ask(PETROL, &[vehicle[0], vehicle[1], &raw mut capacity as u64, &raw mut level as u64]))?;
    // SAFETY: two values of this function, just above; written by the title.
    Some(unsafe { [(&raw const capacity).read_volatile(), (&raw const level).read_volatile()] })
}

/// Called by the script in every frame in which the player drives. `electric`: for the log.
pub(crate) fn drives(api: &Api, vehicle: [u64; 2], fresh: bool, electric: bool) {
    if settings::fuel_lights().is_none() && !settings::refuel_lights() {
        return;
    }
    let mut tank = TANK.lock().unwrap_or_else(|e| e.into_inner());
    let mut said = None;
    tank.drives(ticks(), fresh, || self::tank(api, vehicle).inspect(|litres| said = Some(*litres)));
    static LINES: AtomicU32 = AtomicU32::new(0);
    if let Some([capacity, level]) = said.filter(|_| fresh && LINES.fetch_add(1, Relaxed) < 100) {
        tracing::info!("fuel: {level:.1} of {capacity:.1} litres{}", if electric { ", an electric motor" } else { "" });
    }
}

/// Called by the script in every frame at the pump.
pub(crate) fn pumps(level: Option<[f32; 2]>, flows: bool, full: bool) {
    let mut tank = TANK.lock().unwrap_or_else(|e| e.into_inner());
    tank.pumps(ticks(), level, flows, full);
    let lit = tank.fills.map_or(0, |share| Fuel { share: (1000.0 * share) as u16, fills: true }.lit());
    drop(tank);
    crate::haptics::fuel::fifths(lit);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Fuel::{Always, Low};

    fn drives(tank: &mut Tank, at: u64, fresh: bool, level: f32) {
        tank.drives(at, fresh, || Some([60.0, level]));
    }

    #[test]
    fn a_fifth_of_the_tank_per_light() {
        let lit = |level: f32| {
            let mut tank = Tank::NEW;
            drives(&mut tank, 1000, true, level);
            tank.shown(1000, Some(Always), false).unwrap().lit()
        };
        assert_eq!([60.0, 48.1, 48.0, 36.0, 12.1, 12.0, 0.6, 0.0].map(lit), [5, 5, 4, 3, 2, 1, 1, 0]);
        // No tank, and values that are none.
        for wrong in [[0.0, 0.0], [f32::NAN, 1.0], [60.0, f32::NAN]] {
            let mut tank = Tank::NEW;
            tank.drives(1000, true, || Some(wrong));
            assert_eq!(tank.shown(1000, Some(Always), true), None, "{wrong:?}");
        }
    }

    #[test]
    fn it_is_shown_as_configured() {
        let mut tank = Tank::NEW;
        drives(&mut tank, 10_000, true, 30.0);
        assert!(tank.shown(10_000, None, true).is_none() && tank.shown(10_000, Some(Always), false).is_some());
        assert!(tank.shown(10_500, Some(Low), false).is_some(), "just got in");
        (10_016..17_000).step_by(16).for_each(|at| drives(&mut tank, at, false, 30.0));
        assert!(tank.shown(17_000, Some(Low), false).is_none() && tank.shown(17_000, Some(Always), false).is_some());
        // Below a fifth it is on, and does not flicker at that level.
        for (at, level, on) in [(18_000, 11.9, true), (19_000, 12.5, true), (20_000, 13.5, false), (21_000, 12.5, false)] {
            drives(&mut tank, at, false, level);
            assert_eq!(tank.shown(at, Some(Low), false).is_some(), on, "{level}");
        }
        assert!(tank.shown(22_100, Some(Always), false).is_none(), "the script has stopped");
    }

    #[test]
    fn it_rises_while_the_fuel_flows() {
        let mut tank = Tank::NEW;
        drives(&mut tank, 1000, true, 15.0);
        let mut at = 5000;
        let mut pump = |tank: &mut Tank, ms: u64, flows: bool, full: bool| {
            for _ in 0..ms / 10 {
                at += 10;
                tank.pumps(at, Some([60.0, 15.0]), flows, full);
            }
            tank.shown(at, Some(Always), true).map(|fuel| (fuel.share, fuel.fills))
        };
        // The nozzle in the hand, but no fuel yet; then half of the tank within five seconds, a pause, and the rest.
        assert_eq!(pump(&mut tank, 2000, false, false), Some((250, true)));
        assert!(pump(&mut tank, 5000, true, false).is_some_and(|(share, _)| share.abs_diff(750) <= 2));
        assert!(pump(&mut tank, 3000, false, false).is_some_and(|(share, _)| share.abs_diff(750) <= 2));
        assert_eq!(pump(&mut tank, 9000, true, false), Some((1000, true)));
        // The title's valve closes earlier than that: full at once.
        let mut tank = Tank::NEW;
        drives(&mut tank, 1000, true, 15.0);
        assert_eq!(pump(&mut tank, 20, true, true), Some((1000, true)));
        // Back in the car, the level is that of the title again.
        drives(&mut tank, 60_000, false, 58.0);
        assert_eq!(tank.shown(60_000, Some(Always), true).map(|fuel| (fuel.lit(), fuel.fills)), Some((5, false)));
        assert_eq!(tank.shown(60_000, None, true), None);
    }

    #[test]
    fn a_pause_at_the_pump_fills_nothing() {
        let mut tank = Tank::NEW;
        tank.pumps(1000, Some([60.0, 30.0]), true, false);
        tank.pumps(9000, Some([60.0, 30.0]), true, false);
        assert_eq!(tank.fills, Some(0.5));
        // Off: nothing is shown.
        assert_eq!(tank.shown(9000, Some(Always), false), None);
    }
}
