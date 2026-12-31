//! Hot brakes. Hard braking from speed heats the brakes of a car or a motorcycle, and they cool while L2 is released. The
//! hotter they are, the longer is the free travel of L2 and the lighter its resistance.
//!
//! The title has no such state. The heat is derived from the speed: it is the kinetic energy that hard braking has taken
//! from the vehicle, per mass. The effect on L2 only changes while L2 is released.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering::Relaxed};

// The clock runs with the game's time, so that a collision in slow motion is not taken for braking.
use crate::pace::event_ms;
use crate::ride::Kind;
use crate::trigger::Style;

/// Loss of the squared speed (m²/s²) that heats the brakes by 1: that of a stop from 255 km/h, or of three from 147 km/h.
/// The highest heat, and how much of it is lost per second while L2 is released: nothing is left after 48 s.
const HEATS: f32 = 5000.0;
const MOST: f32 = 1.2;
const COOLS: f32 = 0.025;
/// Hard braking: the position of L2 (of 255) and the speed (m/s, 30 km/h) from which on it heats the brakes.
const HARD: (u8, f32) = (200, 8.33);
/// Position below which L2 counts as released.
const LET_GO: u8 = 10;
/// The loss of speed is evaluated at this interval (ms), as the clock has steps of 16 ms. A greater deceleration (m/s²) is a
/// collision (as in abs.rs).
const LOOK: u64 = 50;
const CRASH: f32 = 25.0;
/// A longer time without a look (ms) is the pause menu, in which nothing cools.
const GAP: u64 = 400;

/// What the heat changes on L2: by how many zones its free travel is longer, and by how many steps of the controller its
/// resistance is lighter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Hot {
    pub longer: u8,
    pub lighter: u8,
}

const LONGER: Hot = Hot { longer: 1, lighter: 0 };
/// The levels of the option (light, normal, strong): the heat at which each of the two stages begins, and its effect on L2.
/// Light: at one and a half times the heat of normal, and the second stage changes nothing. Strong: both stages at about
/// two thirds of the heat of normal, and the second one is lighter still.
const LEVELS: [([f32; 2], [Hot; 2]); 3] = [
    ([0.75, 1.1], [LONGER, LONGER]),
    ([0.5, 1.0], [LONGER, Hot { longer: 2, lighter: 1 }]),
    ([0.35, 0.7], [LONGER, Hot { longer: 2, lighter: 2 }]),
];
/// A stage ends at a heat that is lower by this much than the one at which it begins.
const BACK: f32 = 0.1;

/// One sample of the vehicle's state.
#[derive(Clone, Copy, Debug)]
struct Look {
    ms: u64,
    car: [u64; 2],
    l2: u8,
    /// Speed (m/s, absolute), and whether the vehicle moves forward: in reverse L2 is the throttle.
    speed: f32,
    forward: bool,
}

/// The brakes of a vehicle.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Heat {
    car: [u64; 2],
    heat: f32,
    /// How many of the two stages have begun.
    stage: usize,
    /// Time of the last look.
    ms: u64,
    /// During hard braking: the time and the speed from which on the loss of speed has not been added yet; and the speed and
    /// the heat at the beginning, for the log.
    from: Option<(u64, f32)>,
    began: (f32, f32),
}

impl Heat {
    const NEW: Self = Self { car: [0; 2], heat: 0.0, stage: 0, ms: 0, from: None, began: (0.0, 0.0) };

    fn cools(&mut self, ms: u64) {
        let passed = ms.saturating_sub(self.ms);
        if passed <= GAP {
            self.heat = (self.heat - COOLS * passed as f32 / 1000.0).max(0.0);
        }
        (self.ms, self.from) = (ms, None);
    }

    /// Processes one sample. `level`: that of the option, from 1 on.
    fn step(&mut self, look: &Look, level: usize) {
        let Look { ms, car, l2, speed, forward } = *look;
        if car != self.car {
            *self = Self { car, ms, ..Self::NEW };
        }
        let hard = l2 >= HARD.0 && speed > HARD.1 && forward;
        match self.from {
            Some((since, was)) if hard => {
                let passed = ms.saturating_sub(since);
                if passed >= LOOK {
                    let lost = was - speed;
                    if lost > 0.0 && lost * 1000.0 <= CRASH * passed as f32 {
                        self.heat = (self.heat + (was * was - speed * speed) / HEATS).min(MOST);
                    }
                    self.from = Some((ms, speed));
                }
            }
            Some(_) => {
                self.from = None;
                let (began, heat) = self.began;
                say(self.heat - heat >= 0.02, || format!("braked hard from {:.0} to {:.0} km/h: {heat:.2} to {:.2}", began * 3.6, speed * 3.6, self.heat));
            }
            None if hard => (self.from, self.began) = (Some((ms, speed)), (speed, self.heat)),
            None => {}
        }
        if l2 < LET_GO {
            self.cools(ms);
        }
        self.ms = ms;
        let begins = LEVELS[level.clamp(1, 3) - 1].0;
        let stage = (0..2).filter(|&i| self.heat >= if self.stage > i { begins[i] - BACK } else { begins[i] }).count();
        if stage != self.stage {
            say(true, || format!("stage {} to {stage} at {:.2}", self.stage, self.heat));
            self.stage = stage;
        }
    }

    fn hot(&self, level: usize) -> Hot {
        self.stage.checked_sub(1).map_or(Hot::default(), |i| LEVELS[level.clamp(1, 3) - 1].1[i])
    }
}

/// Diagnostic builds: a line for the log.
fn say(worth: bool, what: impl FnOnce() -> String) {
    static LINES: AtomicU32 = AtomicU32::new(0);
    if crate::haptics::measure::ON && worth && LINES.fetch_add(1, Relaxed) < 200 {
        tracing::info!("hot brakes: {}", what());
    }
}

static HEAT: Mutex<Heat> = Mutex::new(Heat::NEW);
/// The state of the vehicle that is being driven ([`Hot`], as `longer + 16 * lighter`), and the one that L2 has at present.
static NOW: AtomicU8 = AtomicU8::new(0);
static SHOWN: AtomicU8 = AtomicU8::new(0);

fn tells(is: Hot) {
    NOW.store(is.longer + 16 * is.lighter, Relaxed);
}

/// Called by the script every frame in a vehicle. `speed`: m/s; `forward`: false in reverse and at a standstill.
pub(crate) fn poll(vehicle: [u64; 2], speed: f32, forward: bool) {
    let (level, o) = (usize::from(crate::settings::brake_fade()), crate::settings::options());
    let mut heat = HEAT.lock().unwrap_or_else(|e| e.into_inner());
    let own = match crate::ride::kind() {
        None | Some(Kind::Other) => o.vehicles[0],
        Some(Kind::Motorcycle) if !crate::ride::jetski() => o.vehicles[1],
        _ => 0,
    };
    // Only where L2 has the brake of the mod.
    if level == 0 || own < 2 || crate::settings::style() != Style::Enhanced {
        *heat = Heat::NEW;
        tells(Hot::default());
        return;
    }
    if !speed.is_finite() {
        return;
    }
    heat.step(&Look { ms: event_ms(), car: vehicle, l2: crate::pad::for_triggers().1[0], speed, forward }, level);
    tells(heat.hot(level));
}

/// Called by the script every frame on foot. The brakes of the vehicle that was left continue to cool, in case the player
/// returns to it.
pub(crate) fn on_foot() {
    HEAT.lock().unwrap_or_else(|e| e.into_inner()).cools(event_ms());
    tells(Hot::default());
}

/// What the heat changes on L2 now. Called for every report, with the position of L2: a new state applies from the moment on
/// at which L2 is released, or is not the brake of a vehicle (`drives`).
pub(crate) fn shown(drives: bool, l2: u8) -> Hot {
    if !drives || l2 < LET_GO {
        SHOWN.store(if crate::settings::brake_fade() == 0 { 0 } else { NOW.load(Relaxed) }, Relaxed);
    }
    let is = SHOWN.load(Relaxed);
    Hot { longer: is % 16, lighter: is / 16 }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAR: [u64; 2] = [7, 0];
    const NORMAL: usize = 2;

    /// A vehicle in the frames of a game at `fps`, with a clock in steps of 15.6 ms.
    struct Drive {
        heat: Heat,
        level: usize,
        fps: f32,
        frame: u32,
    }

    impl Drive {
        fn new(level: usize, fps: f32) -> Self {
            Self { heat: Heat { car: CAR, ..Heat::NEW }, level, fps, frame: 1000 }
        }

        fn ms(&self) -> u64 {
            ((self.frame as f32 / self.fps * 64.0).floor() * 15.625) as u64
        }

        fn look(&mut self, l2: u8, speed: f32, forward: bool) {
            self.frame += 1;
            self.heat.step(&Look { ms: self.ms(), car: CAR, l2, speed, forward }, self.level);
        }

        /// L2 is held at `l2` for so many seconds while the speed changes evenly. Returns by how much the heat has changed.
        fn goes(&mut self, l2: u8, [from, to]: [f32; 2], seconds: f32) -> f32 {
            let (before, n) = (self.heat.heat, (seconds * self.fps) as u32);
            (0..=n).for_each(|i| self.look(l2, from + (to - from) * i as f32 / n as f32, true));
            self.heat.heat - before
        }

        fn stops(&mut self, l2: u8, from: f32) -> f32 {
            self.goes(l2, [from, 0.0], from / 11.0)
        }
    }

    #[test]
    fn hard_braking_from_speed_heats_the_brakes() {
        for fps in [30.0, 60.0, 144.0] {
            for speed in [15.0, 27.8, 41.7, 80.0] {
                let mut drive = Drive::new(NORMAL, fps);
                let (is, expected) = (drive.stops(255, speed), ((speed * speed - 70.0) / HEATS).min(MOST));
                assert!((is - expected).abs() < 0.04 * expected + 0.003, "{fps} frames, {speed} m/s: {is}, not {expected}");
                // Neither a light stop nor a slow one, not without a loss of speed, and not in reverse.
                assert_eq!([drive.stops(190, speed), drive.stops(255, 8.0), drive.goes(255, [speed; 2], 2.0)], [0.0; 3]);
                let before = drive.heat.heat;
                (0..60).for_each(|i| drive.look(255, 20.0 - 0.1 * i as f32, false));
                assert_eq!(drive.heat.heat, before);
            }
        }
        // However often it stops, the heat is limited.
        let mut drive = Drive::new(NORMAL, 60.0);
        (0..12).for_each(|_| _ = drive.stops(255, 60.0));
        assert_eq!(drive.heat.heat, MOST);
    }

    #[test]
    fn a_collision_does_not() {
        for fps in [30.0, 60.0, 144.0] {
            let mut drive = Drive::new(NORMAL, fps);
            let braked = drive.goes(255, [40.0, 35.0], 0.5);
            assert!((braked - 0.075).abs() < 0.012, "{fps}: {braked}");
            // From 35 to 20 m/s at once, and on with the brake.
            let after = drive.goes(255, [20.0, 15.0], 0.5);
            assert!((after - 0.035).abs() < 0.008, "{fps}: {after}");
        }
    }

    #[test]
    fn they_cool_only_while_l2_is_released() {
        let mut drive = Drive::new(NORMAL, 60.0);
        while drive.heat.heat < 0.9 {
            drive.stops(255, 40.0);
        }
        assert_eq!([drive.goes(LET_GO, [20.0; 2], 5.0), drive.goes(150, [20.0; 2], 5.0)], [0.0; 2]);
        let cooled = drive.goes(0, [20.0; 2], 10.0);
        assert!((cooled + 0.25).abs() < 0.005, "{cooled}");
        // The pause menu, in which no frame is processed, is no time.
        drive.frame += 60 * 60;
        assert!(drive.goes(0, [20.0; 2], 0.1) > -0.01);
        // The same vehicle after 10 s on foot, and after a minute.
        let (before, ms) = (drive.heat, drive.ms());
        let walks = |seconds: u64| {
            let mut heat = before;
            (0..seconds * 50).for_each(|i| heat.cools(ms + 20 * i));
            heat.heat
        };
        assert!((before.heat - walks(10) - 0.25).abs() < 0.005 && walks(60) == 0.0);
        // Another vehicle has cold brakes.
        drive.heat.step(&Look { ms, car: [8, 0], l2: 0, speed: 20.0, forward: true }, NORMAL);
        assert_eq!((drive.heat.heat, drive.heat.stage), (0.0, 0));
    }

    /// The heat at which each stage begins and ends, with nothing in between that would change it back and forth.
    #[test]
    fn each_stage_ends_later_than_it_began() {
        let normal = [(0.49, 0), (0.5, 1), (0.41, 1), (0.39, 0), (0.45, 0), (0.99, 1), (1.0, 2), (0.91, 2), (0.89, 1), (0.99, 1), (1.2, 2), (0.3, 0)];
        let light = [(0.74, 0), (0.75, 1), (0.66, 1), (0.64, 0), (1.09, 1), (1.1, 2), (1.01, 2), (0.99, 1), (0.0, 0)];
        let strong = [(0.34, 0), (0.35, 1), (0.26, 1), (0.24, 0), (0.69, 1), (0.7, 2), (0.61, 2), (0.59, 1), (0.0, 0)];
        for (level, all) in [(1, &light[..]), (2, &normal[..]), (3, &strong[..])] {
            let mut drive = Drive::new(level, 60.0);
            for &(heat, stage) in all {
                drive.heat.heat = heat;
                drive.look(100, 20.0, true);
                assert_eq!(drive.heat.stage, stage, "level {level} at {heat}");
                assert_eq!(drive.heat.hot(level), [Hot::default(), LEVELS[level - 1].1[0], LEVELS[level - 1].1[1]][stage]);
            }
        }
        assert!(LEVELS.iter().all(|(begins, _)| begins[0] - BACK > 0.0 && begins[1] - BACK > begins[0] && begins[1] < MOST));
    }

    #[test]
    fn l2_changes_only_while_it_is_released() {
        let set = |lines: &str| crate::settings::read_for_tests(lines);
        let (cold, warm, hot) = (Hot::default(), LONGER, Hot { longer: 2, lighter: 1 });
        set("brake_fade = normal\r\n");
        tells(cold);
        assert_eq!(shown(true, 0), cold);
        tells(warm);
        assert_eq!([255, 60, LET_GO].map(|l2| shown(true, l2)), [cold; 3]);
        assert_eq!([LET_GO - 1, 200].map(|l2| shown(true, l2)), [warm; 2]);
        tells(hot);
        assert_eq!([200, 0, 200].map(|l2| shown(true, l2)), [warm, hot, hot]);
        // The option is switched off during a pull.
        set("brake_fade = off\r\n");
        assert_eq!([200, 0, 200].map(|l2| shown(true, l2)), [hot, cold, cold]);
        set("brake_fade = normal\r\n");
        assert_eq!(shown(true, 0), hot);
        // The vehicle is left and another one is entered while L2 is held.
        tells(cold);
        assert_eq!((shown(false, 200), shown(true, 200)), (cold, cold));
    }
}
