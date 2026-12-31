//! Drivers who flash their headlights at the player, for the light bar.
//!
//! To flash, a driver switches the headlights on, or from dipped to full beam, and back again within a second. The vehicles
//! that come towards the player's own, or that face the player on foot, are taken from the title's list of those nearby
//! (passing.rs). For the nearest of them, the title's record of the lights that are on is read in each script frame
//! (fittings.rs).
//!
//! - If the driver has switched the headlights, the light bar flashes at the same moment. The title switches headlights as
//!   well, for example at dusk; these have to go off again first, and the light bar flashes then.
//! - Headlights that are on all the time, or stay on, have no effect.
//! - The nearer the vehicle, the brighter the flash.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use crate::fittings::{Headlights, Shining, headlights, lights_of, listed, shining};
use crate::passing::{Boxes, facing};
use crate::vh::Api;

/// Interval at which the vehicles are looked for, and the number of those whose lights are read (ms).
const LOOKS: u64 = 250;
const MOST: usize = 4;
/// Longest flash; and for how long after a flash another one of the same driver counts at once (ms).
const FLASH: u64 = 1000;
const AGAIN: u64 = 4000;
/// Minimum time between two flashes of the light bar (ms): at most three per second.
const APART: u64 = 340;
/// Distances (m) up to which a flash has its full brightness, and at which it has the lowest one (percent).
const NEAR: f32 = 30.0;
const FAR: f32 = 75.0;
const DIMMEST: f32 = 55.0;

/// The latest flash of the light bar: its time (ms) above 16 bits, its number and its brightness (percent). 0: none yet.
static LATEST: AtomicU64 = AtomicU64::new(0);

/// The flash that the light bar shows at the time `at` (ms): its number, the time since it began (ms), and its brightness
/// (percent).
fn latest(at: u64) -> Option<(u8, u64, u8)> {
    let is = LATEST.load(Relaxed);
    let since = at.saturating_sub(is >> 16);
    (is != 0 && since < crate::light::FLARES).then_some(((is >> 8) as u8, since, is as u8))
}

pub(crate) fn now() -> Option<(u8, u64, u8)> {
    latest(crate::pedals::ticks())
}

/// Brightness of a flash (percent) for a vehicle at this distance (m).
fn bright(far: f32) -> u8 {
    let part = ((far - NEAR) / (FAR - NEAR)).clamp(0.0, 1.0);
    (100.0 - (100.0 - DIMMEST) * part).round() as u8
}

/// A vehicle that comes towards the player or faces the player.
struct One {
    of: u32,
    /// Address of the component with its lights, and the vehicle to which that belongs according to the title.
    lights: usize,
    whose: usize,
    far: f32,
    /// Its headlights: 0 off, 1 dipped, 2 full beam. And the bits of all its lights that are on, for the log.
    is: u8,
    on: u64,
    /// The headlights have become brighter: when (ms), what they were before, and whether that was a flash at once.
    rose: Option<(u64, u8, bool)>,
    /// When its last flash ended (ms), and the number of its flashes so far.
    flashed: Option<u64>,
    times: u32,
}

impl One {
    /// Evaluates one frame at the time `at` (ms). `is`: its headlights; `driver`: whether the driver has switched them, asked
    /// only when they have become brighter. Returns whether the light bar flashes now.
    fn step(&mut self, at: u64, is: u8, driver: impl FnOnce() -> bool) -> bool {
        let was = std::mem::replace(&mut self.is, is);
        if is > was {
            let at_once = self.flashed.is_some_and(|last| at.saturating_sub(last) < AGAIN) || driver();
            self.rose = Some((at, was, at_once));
            return at_once;
        }
        let Some((since, before, shown)) = self.rose else { return false };
        if at.saturating_sub(since) > FLASH {
            // They stay on.
            self.rose = None;
        } else if is <= before {
            (self.rose, self.flashed) = (None, Some(at));
            self.times += 1;
            return !shown;
        }
        false
    }
}

struct Watch {
    boxes: Boxes,
    ones: Vec<One>,
    /// When the vehicles are looked for again (ms), and the bits of the headlights in the title's record.
    due: u64,
    bits: Option<Headlights>,
}

impl Watch {
    /// The vehicles that come towards the player or face the player, the nearest first. Those that were known before keep their state.
    fn looks(&mut self, base: usize) {
        let near = facing(base, &mut self.boxes).unwrap_or_default();
        let mut were = std::mem::take(&mut self.ones);
        for (of, far) in near.into_iter().take(MOST) {
            let Some(lights) = lights_of(base, of) else { continue };
            let Some(Shining { whose, on, .. }) = shining(lights) else { continue };
            if self.bits.is_none() {
                self.bits = headlights(lights);
                if self.bits.is_some() {
                    tell(0, format_args!("the lights of a vehicle and their bits: {:X?}", listed(lights).map(|(name, bit, _)| (name, bit)).collect::<Vec<_>>()));
                }
            }
            let Some(bits) = self.bits else { continue };
            let known = were.iter().position(|one| (one.of, one.lights, one.whose) == (of, lights, whose)).map(|i| were.swap_remove(i));
            self.ones.push(One { far, ..known.unwrap_or(One { of, lights, whose, far, is: bits.of(on), on, rose: None, flashed: None, times: 0 }) });
        }
    }

    fn poll(&mut self, base: usize, at: u64) {
        if at >= self.due {
            self.due = at + LOOKS;
            self.looks(base);
        }
        let Some(bits) = self.bits else { return };
        for one in &mut self.ones {
            let Some(now) = shining(one.lights).filter(|now| now.whose == one.whose) else { continue };
            let (lights, is, was, rose) = (one.lights, bits.of(now.on), one.is, one.rose);
            let shows = one.step(at, is, || bits.by(lights, is).is_some_and(|by| by != Headlights::BY_ITSELF));
            let flashes = shows && flash(at, bright(one.far));
            let others = std::mem::replace(&mut one.on, now.on) ^ now.on;
            if is == was && others != 0 {
                tell(1, format_args!("{:.0} m away, other lights: bits {others:x} of {:x}", one.far, now.on));
            }
            if crate::haptics::measure::ON && is != was {
                tell(0, format_args!(
                    "{:.0} m away, {was} to {is}, switched by {:?}, {:?} ms after they became brighter, {} flashes so far; it counts now: {shows}, shown: {flashes}; on {:x}, held {:x}, switch {}",
                    one.far, bits.by(lights, is.max(was)), rose.map(|r| at.saturating_sub(r.0)), one.times, now.on, now.held, now.knob
                ));
            }
        }
    }
}

/// The light bar flashes, unless the last flash is too recent. Returns whether it does.
fn flash(at: u64, bright: u8) -> bool {
    let last = LATEST.load(Relaxed);
    if at.saturating_sub(last >> 16) < APART {
        return false;
    }
    LATEST.store(at << 16 | u64::from(((last >> 8) as u8).wrapping_add(1)) << 8 | u64::from(bright), Relaxed);
    true
}

/// Diagnostic builds: one line for each change of the headlights of an oncoming vehicle (`sort` 0), and some for those of its
/// other lights (1).
fn tell(sort: usize, what: std::fmt::Arguments) {
    static LINES: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
    if crate::haptics::measure::ON && LINES[sort].fetch_add(1, Relaxed) < [300, 80][sort] {
        tracing::info!("TEST headlights: {what}");
    }
}

/// Called by the script each frame.
pub(crate) fn poll(api: &Api) {
    static WATCH: Mutex<Watch> = Mutex::new(Watch { boxes: Boxes::NEW, ones: Vec::new(), due: 0, bits: None });
    let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    let base = crate::title::base();
    if base == 0 || !crate::settings::flashed_now(crate::title::driving()) || crate::watch::loading(api) {
        (watch.ones, watch.due) = (Vec::new(), 0);
        return;
    }
    watch.poll(base, crate::pedals::ticks());
}

#[cfg(test)]
mod tests {
    use super::*;

    const DARK: One = One { of: 1, lights: 0, whose: 0, far: 40.0, is: 0, on: 0, rose: None, flashed: None, times: 0 };

    /// The headlights over time (ms), at 30 frames per second, switched by the driver or by the title. Returns when the light
    /// bar flashes, without the minimum time between two flashes.
    fn flashes(mut one: One, driver: bool, lasts: u64, is: impl Fn(u64) -> u8) -> Vec<u64> {
        (0..lasts / 33).map(|i| 33 * i).filter(|&ms| one.step(5000 + ms, is(ms), || driver)).collect()
    }

    /// Whether `ms` is within one of these periods.
    fn within(ms: u64, all: &[(u64, u64)]) -> bool {
        all.iter().any(|&(from, to)| (from..to).contains(&ms))
    }

    #[test]
    fn a_flash_is_shown_with_the_headlights() {
        // Twice for 200 ms, by the driver: at both beginnings, by day (0 to 2) and by night (1 to 2).
        let twice = |low: u8| move |ms: u64| if within(ms, &[(1000, 1200), (1500, 1700)]) { 2 } else { low };
        for low in [0, 1] {
            assert_eq!(flashes(One { is: low, ..DARK }, true, 4000, twice(low)), [1023, 1518]);
            // Not known to be the driver's: the first one counts when it is over, the second one at once.
            assert_eq!(flashes(One { is: low, ..DARK }, false, 4000, twice(low)), [1221, 1518]);
        }
        // Dipped lights only, by day.
        assert_eq!(flashes(DARK, false, 3000, |ms| u8::from(within(ms, &[(1000, 1300)]))), [1320]);
    }

    #[test]
    fn headlights_that_stay_on_are_no_flash() {
        // On all the time; switched on by the title at dusk, and then to full beam; dipped again after a while; switched off.
        assert!(flashes(One { is: 2, ..DARK }, false, 5000, |_| 2).is_empty());
        assert!(flashes(DARK, false, 9000, |ms| if ms < 1000 { 0 } else if ms < 3000 { 1 } else if ms < 6000 { 2 } else { 1 }).is_empty());
        assert!(flashes(One { is: 1, ..DARK }, true, 3000, |ms| u8::from(ms < 1000)).is_empty());
        // Two flashes far apart: the second one has to be over first as well.
        assert_eq!(flashes(DARK, false, 9000, |ms| if within(ms, &[(1000, 1200), (6000, 6200)]) { 2 } else { 0 }), [1221, 6204]);
    }

    #[test]
    fn the_nearer_the_brighter_and_three_per_second_at_most() {
        assert_eq!([5.0, 30.0, 52.5, 75.0, 90.0].map(bright), [100, 100, 78, 55, 55]);
        LATEST.store(0, Relaxed);
        assert_eq!(latest(10_000), None);
        let shown: Vec<u64> = (0..40).map(|i| 10_000 + 50 * i).filter(|&at| flash(at, 80)).collect();
        assert_eq!(shown, [10_000, 10_350, 10_700, 11_050, 11_400, 11_750]);
        assert_eq!((latest(11_750), latest(11_900), latest(11_950)), (Some((6, 0, 80)), Some((6, 150, 80)), None));
        LATEST.store(0, Relaxed);
    }
}
