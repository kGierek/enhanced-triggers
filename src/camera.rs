//! Direction of the gameplay camera.

use crate::vh::Api;

/// GET_GAMEPLAY_CAM_ROT (order of the axes) -> rotation around the three axes, x and y in the first cell, z in the second.
/// The title returns all angles in radians. With the order 2, x is the pitch and z the heading.
pub(crate) const TURNED: u64 = 0xA7D6_A859_FDAD_2D4A;
const ORDER: u64 = 2;

/// Pitch (degrees above the horizon) and heading (degrees from north, counterclockwise) of the gameplay camera. None:
/// the title does not provide them.
pub(crate) fn turned(api: &Api) -> Option<[f32; 2]> {
    if !api.has(TURNED) {
        return None;
    }
    let turned = api.ask(TURNED, &[ORDER]).map(|cell| f32::from_bits(cell as u32).to_degrees());
    turned.iter().all(|angle| angle.is_finite()).then_some(turned)
}

/// The heading only; NaN if the title does not provide it.
pub(crate) fn heading(api: &Api) -> f32 {
    turned(api).map_or(f32::NAN, |[_, heading]| heading)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The title's answer for a camera with this pitch and heading (degrees), rolled by one degree.
    pub(crate) fn says([pitch, heading]: [f32; 2]) -> [u64; 2] {
        let [x, y, z] = [pitch, 1.0, heading].map(|angle| u64::from(angle.to_radians().to_bits()));
        [x | y << 32, z]
    }

    /// The angles are in radians: a camera that looks 20 degrees up, to the west.
    #[test]
    fn pitch_and_heading_are_read_in_degrees() {
        let game = |says: [u64; 2]| {
            crate::vh::fake::game(Box::new(move |id, cells| (id == TURNED).then(|| {
                assert_eq!(cells, [2]);
                says
            })))
        };
        let [pitch, heading] = turned(&game([u64::from(0.349_066f32.to_bits()), u64::from(std::f32::consts::FRAC_PI_2.to_bits())])).unwrap();
        assert!((pitch - 20.0).abs() < 0.01 && (heading - 90.0).abs() < 0.01, "{pitch} {heading}");
        let [pitch, heading] = turned(&game(says([-7.0, 170.0]))).unwrap();
        assert!((pitch + 7.0).abs() < 0.01 && (heading - 170.0).abs() < 0.01, "{pitch} {heading}");
        assert_eq!(turned(&game([f32::NAN.to_bits().into(), 0])), None);
        assert!(super::heading(&game([0, f32::NAN.to_bits().into()])).is_nan());
    }
}
