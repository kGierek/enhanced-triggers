//! What the player rides, by the title's natives: a motorcycle, a bicycle or
//! something else, and whether it rolls forward.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ammo::PLAYER_PED_ID;
use crate::models::{BICYCLES, BOATS, DRONES, HELICOPTERS, MOTORCYCLES, PLANES, SWITCHED, VEHICLES};
use crate::vh::Api;

const VEHICLE_USING: u64 = 0xE5D1_5782_9F6B_52FE;
const ENTITY_MODEL: u64 = 0x6DEF_2C9A_2589_560C;
const ON_BIKE: u64 = 0x94C7_4948_338D_2A83;
const SPEED: u64 = 0x5ACC_207E_0494_5AEF;
const SPEED_VECTOR: u64 = 0x95BE_623A_0D24_F67E;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    #[default]
    Other,
    Motorcycle,
    Bicycle,
    Boat,
    Plane,
    Helicopter,
}

/// 0: not known; else a [`Kind`] and one.
static KIND: AtomicU8 = AtomicU8::new(0);
static ROLLS: AtomicU8 = AtomicU8::new(0);

/// `None` where the natives do not tell.
pub(crate) fn kind() -> Option<Kind> {
    const KINDS: [Option<Kind>; 8] = [
        None, Some(Kind::Other), Some(Kind::Motorcycle), Some(Kind::Bicycle), Some(Kind::Boat), Some(Kind::Plane), Some(Kind::Helicopter), None,
    ];
    KINDS[usize::from(KIND.load(Relaxed)).min(7)]
}

/// Which way it rolls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Rolls {
    #[default]
    Unknown,
    Forward,
    /// Or stands.
    Back,
}

pub(crate) fn rolls() -> Rolls {
    [Rolls::Unknown, Rolls::Forward, Rolls::Back][usize::from(ROLLS.load(Relaxed)).min(2)]
}

/// How fast it goes, as bits (m/s; not a number: not known).
static SPEED_NOW: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());

/// A car pulling away at full gas.
struct Launch {
    hard: bool,
    fast: bool,
}

impl Launch {
    /// Each with a gap, so that it does not flicker: the gas from 80% of the
    /// pull, until about 35 km/h; again once it is under 15.
    /// A plane until it can fly, about 110 km/h.
    /// Returns whether it is slow, and whether it is at full gas too.
    fn step(&mut self, pull: u8, speed: f32, plane: bool) -> (bool, bool) {
        self.hard = pull >= if self.hard { 180 } else { 205 };
        let (again, until) = if plane { (15.0, 30.0) } else { (4.0, 10.0) };
        self.fast = speed > if self.fast { again } else { until };
        let slow = !self.fast && speed.is_finite();
        (slow, slow && self.hard)
    }
}

/// Whether the vehicle is slow, and pulls away hard with R2 pressed this far.
pub(crate) fn launch(pull: u8) -> (bool, bool) {
    static NOW: Mutex<Launch> = Mutex::new(Launch { hard: false, fast: false });
    NOW.lock().unwrap_or_else(|e| e.into_inner()).step(pull, f32::from_bits(SPEED_NOW.load(Relaxed)), kind() == Some(Kind::Plane))
}

/// A plane or a helicopter just got into: the first pull of R2 starts it. The title tells
/// nothing of that, as it does in a car.
struct AirStart {
    waits: bool,
    /// R2 at its end since (ms).
    pulled: Option<u64>,
}

impl AirStart {
    /// Whether it is still to start, with R2 pressed this far.
    fn step(&mut self, at: u64, pull: u8, speed: f32) -> bool {
        if self.waits && pull >= 230 {
            self.pulled.get_or_insert(at);
        }
        // Over with the pull, or held for long; or it moves: it runs already.
        let over = self.pulled.is_some_and(|from| pull < 40 || at.wrapping_sub(from) >= 1500);
        self.waits &= !over && !(speed > 3.0);
        self.waits
    }
}

/// A switch starts it, and not a lever.
static SWITCH: AtomicBool = AtomicBool::new(false);

pub(crate) fn switch() -> bool {
    SWITCH.load(Relaxed)
}

static AIR_START: Mutex<AirStart> = Mutex::new(AirStart { waits: false, pulled: None });

pub(crate) fn air_start(pull: u8) -> bool {
    let at = unsafe { GetTickCount64() };
    AIR_START.lock().unwrap_or_else(|e| e.into_inner()).step(at, pull, f32::from_bits(SPEED_NOW.load(Relaxed)))
}

fn has_start(kind: Option<Kind>, model: u64) -> bool {
    matches!(kind, Some(Kind::Plane | Kind::Helicopter)) && !DRONES.contains(&model)
}

/// By the model's id. An id the list does not have proves nothing.
fn of_model(id: u64) -> Option<Kind> {
    let has = |list: &[u64]| list.binary_search(&id).is_ok();
    if has(&MOTORCYCLES) {
        Some(Kind::Motorcycle)
    } else if has(&BICYCLES) {
        Some(Kind::Bicycle)
    } else if has(&BOATS) {
        Some(Kind::Boat)
    } else if has(&PLANES) {
        Some(Kind::Plane)
    } else if has(&HELICOPTERS) {
        Some(Kind::Helicopter)
    } else {
        has(&VEHICLES).then_some(Kind::Other)
    }
}

/// The speed along the vehicle, as long as it makes sense as that.
struct Along {
    /// It went forward once; it said what cannot be.
    works: bool,
    wrong: bool,
}

impl Along {
    /// `speed` is how fast it goes, `y` how fast forward (m/s).
    fn step(&mut self, speed: f32, y: f32) -> Rolls {
        if !self.wrong && speed > 8.0 && y.is_finite() && y < -0.5 * speed {
            // Nothing is ridden backwards like that: it is not along the vehicle.
            self.wrong = true;
            tracing::info!("vehicle: its direction cannot be read here");
        }
        self.works |= y > 2.0 && y > 0.7 * speed;
        match self.works && !self.wrong {
            false => Rolls::Unknown,
            true if y < 0.4 => Rolls::Back,
            true => Rolls::Forward,
        }
    }
}

struct Last {
    vehicle: [u64; 2],
    along: Along,
    rolls: Rolls,
    lines: u32,
}

/// From the script, each frame.
pub(crate) fn poll(api: &Api, driving: bool) {
    static LAST: Mutex<Last> =
        Mutex::new(Last { vehicle: [0; 2], along: Along { works: false, wrong: false }, rolls: Rolls::Unknown, lines: 0 });
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let there = || [PLAYER_PED_ID, VEHICLE_USING, ENTITY_MODEL, ON_BIKE, SPEED, SPEED_VECTOR].iter().all(|&id| api.has(id));
    let vehicle = if driving && there() {
        match api.ask(PLAYER_PED_ID, &[]) {
            [0, 0] => [0; 2],
            [a, b] => api.ask(VEHICLE_USING, &[a, b, 0]),
        }
    } else {
        [0; 2]
    };
    if vehicle == [0; 2] {
        last.vehicle = vehicle;
        KIND.store(0, Relaxed);
        ROLLS.store(0, Relaxed);
        SPEED_NOW.store(f32::NAN.to_bits(), Relaxed);
        return;
    }
    let [a, b] = vehicle;
    if vehicle != last.vehicle {
        last.vehicle = vehicle;
        let model = api.ask(ENTITY_MODEL, &[a, b])[0];
        let [p, q] = api.ask(PLAYER_PED_ID, &[]);
        let on_bike = api.ask(ON_BIKE, &[p, q])[0] & 0xFF != 0;
        // The list's groups are not all of one kind: the title's class knows what flies.
        let kind = match (of_model(model), crate::title::class()) {
            (None | Some(Kind::Other), 1) => Some(Kind::Plane),
            (None | Some(Kind::Other), 5) => Some(Kind::Helicopter),
            (kind, _) => kind,
        };
        // "On a bike" may take bicycles too: only where the model is not known.
        let kind = kind.or(on_bike.then_some(Kind::Motorcycle));
        KIND.store(kind.map_or(0, |k| k as u8 + 1), Relaxed);
        SWITCH.store(kind == Some(Kind::Helicopter) || SWITCHED.contains(&model), Relaxed);
        // Not the last one's speed.
        SPEED_NOW.store(f32::NAN.to_bits(), Relaxed);
        *AIR_START.lock().unwrap_or_else(|e| e.into_inner()) =
            AirStart { waits: has_start(kind, model), pulled: None };
        tracing::info!("vehicle: model {model:#018x} is {kind:?}; on a bike by the game: {on_bike}");
    }
    let speed = f32::from_bits(api.ask(SPEED, &[a, b])[0] as u32);
    SPEED_NOW.store(speed.to_bits(), Relaxed);
    // x and y share the first cell.
    let y = f32::from_bits((api.ask(SPEED_VECTOR, &[a, b, 1])[0] >> 32) as u32);
    let rolls = last.along.step(speed, y);
    ROLLS.store(rolls as u8, Relaxed);
    if rolls != last.rolls {
        last.rolls = rolls;
        last.lines += 1;
        if last.lines < 200 {
            tracing::info!("vehicle: {rolls:?} (speed {speed:.1}, forward {y:.1})");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_are_known_by_their_id() {
        for list in [&MOTORCYCLES[..], &BICYCLES[..], &BOATS[..], &PLANES[..], &HELICOPTERS[..], &VEHICLES[..]] {
            assert!(list.is_sorted());
        }
        assert!(MOTORCYCLES.iter().chain(&BICYCLES).chain(&BOATS).chain(&PLANES).chain(&HELICOPTERS).all(|id| VEHICLES.contains(id)));
        // bmx, ambulance, and no vehicle.
        assert_eq!([0x70D5_4E4D_4361_6BCB, 0x3B06_70BE_A710_2573, 1].map(of_model), [Some(Kind::Bicycle), Some(Kind::Other), None]);
        assert_eq!(of_model(MOTORCYCLES[0]), Some(Kind::Motorcycle));
        assert_eq!(of_model(BOATS[0]), Some(Kind::Boat));
        // The Dodo (from an in-game log) and a Maverick.
        assert_eq!([0xAFBE_2516_20DA_F34D, 0x7261_F9EA_A39B_720E].map(of_model), [Some(Kind::Plane), Some(Kind::Helicopter)]);
        // The Lazer and the Cargobob are with the tanks.
        assert_eq!([0x6C00_88BE_0B14_40A1, 0x2716_9B29_EB40_B641].map(of_model), [Some(Kind::Plane), Some(Kind::Helicopter)]);
        assert!(DRONES.iter().all(|id| PLANES.contains(id) && !has_start(of_model(*id), *id)));
        assert!([SWITCHED[0], HELICOPTERS[0], 0xAFBE_2516_20DA_F34D].iter().all(|&id| has_start(of_model(id), id)) && !has_start(of_model(BOATS[0]), BOATS[0]));
        for kind in [Kind::Other, Kind::Boat, Kind::Plane, Kind::Helicopter] {
            KIND.store(kind as u8 + 1, Relaxed);
            assert_eq!(super::kind(), Some(kind));
        }
        KIND.store(0, Relaxed);
        assert_eq!(super::kind(), None);
    }

    #[test]
    fn the_first_pull_starts_a_plane() {
        let run = |steps: &[(u64, u8, f32)]| {
            let mut a = AirStart { waits: true, pulled: None };
            steps.iter().map(|&(at, pull, speed)| a.step(at, pull, speed)).collect::<Vec<_>>()
        };
        assert_eq!(run(&[(0, 0, 0.0), (900, 120, 0.0), (1000, 20, 0.0), (2000, 255, 0.0), (2400, 200, 0.0), (2500, 10, 0.0), (3000, 255, 0.0)]), [true, true, true, true, true, false, false]);
        assert_eq!(run(&[(0, 255, f32::NAN), (1400, 255, 0.5), (1500, 255, 0.5)]), [true, true, false], "held");
        assert_eq!(run(&[(0, 0, 20.0), (10, 0, 0.0)]), [false; 2], "in the air");
    }

    #[test]
    fn only_a_hard_start_is_a_launch() {
        let mut l = Launch { hard: false, fast: false };
        let steps = [(100, 0.0), (210, 0.0), (190, 5.0), (255, 9.0), (255, 11.0), (255, 6.0), (255, 3.0), (170, 3.0), (255, f32::NAN)];
        assert_eq!(steps.map(|(p, s)| l.step(p, s, false).1), [false, true, true, true, false, false, true, false, false]);
        assert_eq!([(0, 0.0), (0, 20.0), (0, f32::NAN)].map(|(p, s)| l.step(p, s, false).0), [true, false, false]);
        let mut l = Launch { hard: false, fast: false };
        assert_eq!([0.0, 12.0, 29.0, 31.0, 20.0].map(|s| l.step(255, s, true).1), [true, true, true, false, false], "a take-off");
    }

    #[test]
    fn backwards_is_believed_only_after_forwards() {
        let mut a = Along { works: false, wrong: false };
        assert_eq!([a.step(0.0, 0.0), a.step(1.0, -1.0)], [Rolls::Unknown; 2], "the native may not answer");
        assert_eq!([a.step(9.0, 8.8), a.step(0.1, 0.1), a.step(1.5, -1.4), a.step(1.0, 0.9)], [Rolls::Forward, Rolls::Back, Rolls::Back, Rolls::Forward]);
        assert_eq!([a.step(12.0, -11.0), a.step(1.0, -1.0)], [Rolls::Unknown; 2], "not along the vehicle");
    }
}
