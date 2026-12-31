//! Getting a tattoo: determines once per frame whether the tattoo machine is running, and which arm it works on (haptics/tattoo.rs).
//!
//! Both follow from the sounds that the title's scripts play (phone.rs): one named "tattoo" during the whole visit, and the sound of the
//! machine when a tattoo has been bought. The camera shows the part of the body that is worked on. If one hand is clearly closer to it
//! than the other, it is that arm.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use crate::haptics::tattoo::{Arm, starts, stops, visits};
use crate::vh::Api;

/// GET_FINAL_RENDERED_CAM_COORD () -> vector; GET_PED_BONE_COORDS (ped, bone, x, y, z) -> vector; the left and the right wrist.
const CAMERA: u64 = 0x13D4_BE90_ACAD_1FDA;
const BONE_COORDS: u64 = 0xBF17_94B1_E83F_8039;
const WRISTS: [u64; 2] = [34_606, 22_798];

/// Minimum difference of the distances (m), and the largest distance at which they are used (m).
const CLOSER: f32 = 0.15;
const NEAR: f32 = 6.0;

fn closer([left, right]: [f32; 2]) -> Arm {
    if !(left < NEAR && right < NEAR) || (left - right).abs() < CLOSER {
        Arm::Neither
    } else if left < right {
        Arm::Left
    } else {
        Arm::Right
    }
}

fn arm(api: &Api, ped: [u64; 2]) -> Arm {
    if !api.has(CAMERA) || !api.has(BONE_COORDS) {
        return Arm::Neither;
    }
    // A vector is returned in two cells: x and y in the first, z in the second.
    let place = |[xy, z]: [u64; 2]| [xy as u32, (xy >> 32) as u32, z as u32].map(f32::from_bits);
    let camera = place(api.ask(CAMERA, &[]));
    closer(WRISTS.map(|bone| {
        let wrist = place(api.ask(BONE_COORDS, &[ped[0], ped[1], bone, 0, 0]));
        (0..3).map(|i| (wrist[i] - camera[i]).powi(2)).sum::<f32>().sqrt()
    }))
}

/// Called from src/phone.rs every frame: whether a visit is in progress, and whether the machine is running.
pub(crate) fn frame(api: &Api, ped: [u64; 2], visit: bool, machine: bool) {
    static RUNS: AtomicBool = AtomicBool::new(false);
    visits(visit);
    if RUNS.swap(machine, Relaxed) == machine {
        return;
    }
    if machine {
        starts(arm(api, ped));
    } else {
        stops();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arm_is_the_one_closer_to_the_camera() {
        assert_eq!([[0.7, 1.2], [1.2, 0.7], [1.0, 1.1], [7.0, 6.5], [f32::NAN, 1.0]].map(closer), [Arm::Left, Arm::Right, Arm::Neither, Arm::Neither, Arm::Neither]);
    }
}
