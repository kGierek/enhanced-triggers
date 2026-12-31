//! Whether the camera is right behind the exhaust of the player's vehicle while this stands: then its engine is felt at idle as well
//! (haptics/revving.rs).
//!
//! The title gives the position of the camera, any position relative to the vehicle, and the box of its model, whose lowest corner is at the
//! rear. The exhaust is assumed at the lower edge of the rear, over its whole width. The usual place of the camera is 3 m behind a car and
//! 1.5 m above its centre, so that it does not count: the player has to turn the camera to the ground. A camera inside the vehicle, beside it or in front of it does not count: there is nothing in the views from the driver's seat and
//! from the bonnet, while the player looks back, and in other cameras than the player's own.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use crate::haptics::measure;
use crate::ride::Kind;
use crate::vh::Api;

/// GET_FINAL_RENDERED_CAM_COORD () -> position (tattoo.rs); IS_GAMEPLAY_CAM_RENDERING () -> bool (focus.rs).
const CAMERA: u64 = 0x13D4_BE90_ACAD_1FDA;
const OWN_CAMERA: u64 = 0xB7CB_1BED_799F_158E;
/// GET_OFFSET_FROM_ENTITY_GIVEN_WORLD_COORDS (entity, position) -> offset to the right, forward and up (m) (doors.rs).
const SEEN_FROM: u64 = 0xD365_1963_B683_94E5;
/// GET_ENTITY_MODEL (entity) -> model; GET_MODEL_DIMENSIONS (model, lowest corner, highest corner) (fists.rs).
const MODEL: u64 = 0x6DEF_2C9A_2589_560C;
const DIMENSIONS: u64 = 0x2FAB_5818_2347_222A;

/// Distance between the camera and the exhaust (m) up to which the engine is fully felt, and from which on it is not. Height of the exhaust
/// above the lowest corner of the box (m).
const NEAR: [f32; 2] = [1.2, 2.0];
const PIPE: f32 = 0.25;
/// How far ahead of the rear the camera may be (m), as beside a corner. The head of a scooter's rider is further ahead.
const AHEAD: f32 = 0.4;
/// Speed below which the vehicle stands (m/s).
const STANDS: f32 = 0.5;
/// Largest plausible extent of a vehicle in any direction from its centre (m).
const LARGEST: f32 = 40.0;

type Place = [f32; 3];

/// How close the camera is (0 to 1).
static CLOSE: AtomicU32 = AtomicU32::new(0);

pub(crate) fn close() -> f32 {
    f32::from_bits(CLOSE.load(Relaxed))
}

/// The distance of this position, relative to the vehicle, from its exhaust (m). None: it is not behind it.
fn away([right, forward, up]: Place, [low, high]: [Place; 2]) -> Option<f32> {
    let behind = low[1] - forward;
    let beside = (low[0] - right).max(right - high[0]).max(0.0);
    (behind >= -AHEAD).then(|| behind.max(0.0).hypot(beside).hypot(up - low[2] - PIPE))
}

fn share(away: f32) -> f32 {
    ((NEAR[1] - away) / (NEAR[1] - NEAR[0])).clamp(0.0, 1.0)
}

/// A vector is returned in two cells: x and y in the first, z in the second.
fn place([xy, z]: [u64; 2]) -> Place {
    [xy as u32, (xy >> 32) as u32, z as u32].map(f32::from_bits)
}

/// The box of a vehicle. None: its size is not available.
fn corners(api: &Api, vehicle: [u64; 2]) -> Option<[Place; 2]> {
    /// The title writes a corner with an aligned 16-byte move.
    #[repr(C, align(16))]
    #[derive(Default)]
    struct Corner([f32; 4]);
    let mut both: [Corner; 2] = Default::default();
    let [low, high] = both.each_mut().map(|c| c.0.as_mut_ptr() as u64);
    api.ask(DIMENSIONS, &[api.ask(MODEL, &vehicle)[0], low, high]);
    // SAFETY: both are local; the title has written to them, which the compiler does not know.
    let both = [0, 1].map(|i| unsafe { std::ptr::read_volatile(&both[i].0) }).map(|[x, y, z, _]| [x, y, z]);
    (0..3).all(|i| (-LARGEST..0.0).contains(&both[0][i]) && both[1][i] > both[0][i] && both[1][i] < LARGEST).then_some(both)
}

struct Looks {
    vehicle: [u64; 2],
    corners: Option<[Place; 2]>,
    /// For the log: whether the camera was close, its smallest distance from the exhaust while the vehicle stood (m), and the number of lines.
    was: bool,
    least: f32,
    lines: u32,
}
/// Maximum number of log lines.
const LINES: u32 = 60;

impl Looks {
    const NEW: Self = Self { vehicle: [0; 2], corners: None, was: false, least: f32::MAX, lines: 0 };

    /// How close the camera is to the exhaust of this vehicle (0 to 1).
    fn step(&mut self, api: &Api, vehicle: [u64; 2]) -> f32 {
        if ![CAMERA, SEEN_FROM, MODEL, DIMENSIONS].iter().all(|&id| api.has(id)) {
            return 0.0;
        }
        if vehicle != self.vehicle {
            (self.vehicle, self.corners) = (vehicle, corners(api, vehicle));
        }
        let Some(corners) = self.corners.filter(|_| !api.has(OWN_CAMERA) || api.ask(OWN_CAMERA, &[])[0] & 0xFF != 0) else { return 0.0 };
        let camera = api.ask(CAMERA, &[]);
        let camera = place(api.ask(SEEN_FROM, &[vehicle[0], vehicle[1], camera[0], camera[1]]));
        let away = if camera.iter().all(|x| x.is_finite()) { away(camera, corners) } else { None };
        let close = away.map_or(0.0, share);
        self.least = away.map_or(self.least, |away| self.least.min(away));
        if measure::ON && self.was != (close > 0.0) && self.lines < LINES {
            (self.was, self.lines) = (close > 0.0, self.lines + 1);
            tracing::info!("behind: the camera is {}, {camera:.2?} from the vehicle, whose rear is at {:.2} m", away.map_or("not behind it".into(), |away| format!("{away:.2} m from the exhaust")), corners[0][1]);
        }
        close
    }

    /// The vehicle no longer stands, or the player has left it.
    fn goes(&mut self) {
        let least = std::mem::replace(&mut self.least, f32::MAX);
        if least < f32::MAX && self.lines < LINES {
            self.lines += 1;
            tracing::info!("behind: while the vehicle stood, the camera came as close as {least:.2} m to its exhaust");
        }
    }
}

/// Called by ride.rs in each frame of the script. `vehicle`: the player's, all zero: none. `speed`: that of the vehicle (m/s).
pub(crate) fn poll(api: &Api, vehicle: [u64; 2], speed: f32) {
    static LOOKS: Mutex<Looks> = Mutex::new(Looks::NEW);
    let wanted = crate::haptics::plays() && crate::haptics::is_new() && crate::settings::haptics_engine_close() > 0.0;
    let on_wheels = !matches!(crate::ride::kind(), Some(Kind::Bicycle | Kind::Boat | Kind::Plane | Kind::Helicopter));
    let stands = wanted && vehicle != [0; 2] && on_wheels && speed.abs() < STANDS;
    let looks = || LOOKS.lock().unwrap_or_else(|e| e.into_inner());
    if measure::ON && !stands {
        looks().goes();
    }
    CLOSE.store(if stands { looks().step(api, vehicle) } else { 0.0 }.to_bits(), Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vh::fake::{game, lacks};

    /// The box of a car.
    const CAR: [Place; 2] = [[-0.95, -2.3, -0.6], [0.95, 2.4, 0.85]];
    /// That of a scooter.
    const SCOOTER: [Place; 2] = [[-0.35, -0.85, -0.5], [0.35, 0.85, 0.6]];

    #[test]
    fn only_a_camera_behind_the_vehicle_is_close() {
        let of = |at: Place, corners: [Place; 2]| away(at, corners).map_or(0.0, share);
        assert_eq!([0.8, 1.2, 1.6, 2.0, 6.0].map(|far| (100.0 * of([0.0, -2.3 - far, -0.35], CAR)).round()), [100.0, 100.0, 50.0, 0.0, 0.0]);
        // The usual camera, one at the height of the boot, and one beside a corner of the rear.
        assert_eq!([[0.0, -5.2, 1.6], [0.5, -4.3, 0.6]].map(|at| of(at, CAR)), [0.0; 2]);
        assert!(of([1.8, -2.4, -0.3], CAR) == 1.0);
        // The driver's head, the bonnet, in front of the vehicle, beside its doors, and the head of a scooter's rider.
        assert_eq!([[-0.4, 0.1, 0.5], [0.0, 1.2, 0.9], [0.0, 4.5, 0.6], [-2.0, 0.0, 0.5]].map(|at| of(at, CAR)), [0.0; 4]);
        assert_eq!(of([0.0, -0.25, 1.0], SCOOTER), 0.0);
    }

    #[test]
    fn the_title_gives_the_place_of_the_camera_and_the_size_of_the_vehicle() {
        // The vehicle is at (100, 200, 10) and looks north.
        let seen = |camera: Place, own: u64, low: f32| {
            let api = game(Box::new(move |id, asked| match (id, asked) {
                (CAMERA, []) => Some([u64::from(camera[0].to_bits()) | u64::from(camera[1].to_bits()) << 32, camera[2].to_bits().into()]),
                (OWN_CAMERA, []) => Some([own, 0]),
                (MODEL, [9, 1]) => Some([77, 0]),
                (DIMENSIONS, [77, to_low, to_high]) => {
                    let of = |[x, y, z]: Place| [x, y, z, 0.0];
                    // SAFETY: the addresses of two corners.
                    unsafe { ((*to_low as *mut [f32; 4]).write(of([CAR[0][0], low, CAR[0][2]])), (*to_high as *mut [f32; 4]).write(of(CAR[1]))) };
                    Some([0; 2])
                }
                (SEEN_FROM, [9, 1, xy, z]) => {
                    let at = place([*xy, *z]);
                    Some([u64::from((at[0] - 100.0).to_bits()) | u64::from((at[1] - 200.0).to_bits()) << 32, (at[2] - 10.0).to_bits().into()])
                }
                _ => panic!("{id:x} {asked:?}"),
            }));
            let mut looks = Looks::NEW;
            looks.step(&api, [9, 1])
        };
        let near = [100.0, 200.0 - 3.9, 9.65];
        assert!((seen(near, 1, -2.3) - 0.5).abs() < 0.01 && seen([100.0, 194.8, 11.6], 1, -2.3) == 0.0);
        // Another camera than the player's, an invalid size, and natives that are missing.
        assert_eq!([seen(near, 0, -2.3), seen(near, 1, f32::NAN), seen(near, 1, 3.0)], [0.0; 3]);
        let mut looks = Looks::NEW;
        assert_eq!(looks.step(&lacks(game(Box::new(|_, _| None)), &[CAMERA]), [9, 1]), 0.0);
        lacks(game(Box::new(|_, _| None)), &[]);
    }
}
