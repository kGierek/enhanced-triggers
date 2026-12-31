//! Haptics for tall grass, reeds and bushes brushing against the player; the title has none for the controller. The
//! script (../grass.rs) reports what each hand and each leg moves through, and how fast. Here this becomes a rustle: noise
//! (hiss.rs) of which the level follows the movement. A limb swinging forward sweeps through many leaves, one swinging back
//! through almost none, so the rustle swells and falls, and alternates between left and right. A single grain for each leaf
//! would be felt as a rattle.
//!
//! All levels are shares of the actuators' range at a strength of 100%: 1 is the maximum.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use super::hiss::Hiss;
use super::rain::{RATE, mix};

/// Type of the plants the player moves through.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub(crate) enum Of {
    /// Grass, flowers, weeds.
    #[default]
    Blades,
    /// Reeds, corn, cane: as tall as the player, or taller.
    Stalks,
    /// Bushes.
    Twigs,
}
use Of::*;

/// What one hand or one leg of the player currently moves through.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(crate) struct Brush {
    pub of: Of,
    /// Density of the plants: 0 none, 1 completely surrounded by them.
    pub thick: f32,
    /// Speed at which the limb sweeps through them (m/s).
    pub fast: f32,
    /// How far up the player they reach: 0 to the knees, 1 to the hands.
    pub high: f32,
    /// How far they conceal the player while sneaking: 0 not at all, 1 up to the head.
    pub hides: f32,
    /// Wetness, 0 to 1.
    pub wet: f32,
}

/// Number of limbs: left hand, right hand, left leg, right leg.
pub(crate) const LIMBS: usize = 4;

/// Haptic parameters of the rustle.
#[derive(Clone, Copy)]
struct Feel {
    /// Centre frequency (Hz): the heavier the leaves, the lower.
    hz: f32,
    /// Level for a limb surrounded by the plants, at a sweep speed of [`SWEEPS`].
    loud: f32,
}

const fn feel(of: Of) -> Feel {
    match of {
        Blades => Feel { hz: 230.0, loud: 0.126 },
        Stalks => Feel { hz: 180.0, loud: 0.095 },
        Twigs => Feel { hz: 205.0, loud: 0.115 },
    }
}

/// Sweep speed at which the levels in [`Feel`] apply (m/s): that of a limb that swings forward while the player hurries in a crouch;
/// the exponent by which the level grows with the speed; and the highest factor.
const SWEEPS: (f32, f32, f32) = (2.2, 0.7, 1.4);
/// Factor for plants that reach no higher than the knees.
const LOW: f32 = 0.6;
/// Factor for the legs: they are farther from the hands than the arms.
const LEGS: f32 = 0.7;
/// Factors for wet plants: level (a third lower) and frequency.
const WET: [f32; 2] = [0.67, 0.88];
/// Lowest factor by which the level varies irregularly (hiss.rs): leaves come in tufts.
const TUFTS: f32 = 0.5;

impl Brush {
    /// Level and frequency (Hz) of the rustle that this contact makes.
    fn felt(&self) -> (f32, f32) {
        let (Feel { hz, loud }, (fast, more, most)) = (feel(self.of), SWEEPS);
        if !(self.thick > 0.0 && self.fast > 0.0) {
            return (0.0, hz);
        }
        let (high, wet) = (self.high.clamp(0.0, 1.0), self.wet.clamp(0.0, 1.0));
        let loud = loud * self.thick.min(1.0).sqrt() * (self.fast / fast).powf(more).min(most) * mix([LOW, 1.0], high) * mix([1.0, WET[0]], wet);
        (if loud.is_finite() { loud } else { 0.0 }, hz * mix([1.0, WET[1]], if wet.is_finite() { wet } else { 0.0 }))
    }

    /// The contact as one number, together with the time `at` (ms, of which only the lowest [`TIME`] bits are kept). 0:
    /// no contact.
    fn packed(&self, at: u32) -> u64 {
        if !(self.thick > 0.0 && self.fast > 0.0) {
            return 0;
        }
        let part = |x: f32| u64::from((x * 255.0) as u8);
        let parts = [part(self.thick).max(1), u64::from((self.fast * 16.0) as u8).max(1), part(self.high), part(self.hides), part(self.wet)];
        parts.iter().fold(self.of as u64, |all, part| all << 8 | part) << TIME | u64::from(at) & ((1 << TIME) - 1)
    }

    /// The reverse of `packed`. None: no contact, or it was reported too long before `now` ([`HOLDS`]).
    fn unpacked(is: u64, now: u32) -> Option<Self> {
        let ago = u64::from(now).wrapping_sub(is) & ((1 << TIME) - 1);
        if is == 0 || ago > HOLDS {
            return None;
        }
        let byte = |i: u32| (is >> (TIME + 8 * i) & 255) as f32;
        let of = [Blades, Stalks, Twigs][(is >> (TIME + 40)) as usize % 3];
        Some(Self { of, thick: byte(4) / 255.0, fast: byte(3) / 16.0, high: byte(2) / 255.0, hides: byte(1) / 255.0, wet: byte(0) / 255.0 })
    }
}

/// From the script to the audio thread. Each limb is one number, so a partly updated value is never read.
static NOW: [AtomicU64; LIMBS] = [const { AtomicU64::new(0) }; LIMBS];
/// Number of bits used for the time; and how long a reported value stays valid (ms): the script updates it every frame,
/// but is suspended in the pause menu.
const TIME: u32 = 20;
const HOLDS: u64 = 150;
/// For the log: number of frames in which there was a rustle on each side.
static MADE: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

fn clock() -> u32 {
    // SAFETY: only reads the clock.
    unsafe { GetTickCount64() as u32 }
}

/// Called by the script each frame.
pub(crate) fn tell(limbs: &[Brush; LIMBS]) {
    let at = clock();
    for (to, brush) in NOW.iter().zip(limbs) {
        to.store(brush.packed(at), Relaxed);
    }
}

/// For the log: how long there was a rustle on the left and on the right since the last call (ms).
pub(crate) fn made() -> [u32; 2] {
    [0, 1].map(|i| MADE[i].swap(0, Relaxed) / (RATE as u32 / 1000))
}

/// Generates the rustle. Audio thread only.
pub(super) struct Grass {
    hiss: Hiss,
}

impl Grass {
    pub(super) const fn new(seed: u64) -> Self {
        Self { hiss: Hiss::new(seed, TUFTS) }
    }

    /// Adds the current contacts to `block`. `gain`: strength relative to 100%.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], gain: f32) {
        let mut limbs = [Brush::default(); LIMBS];
        if gain > 0.0 && NOW.iter().any(|n| n.load(Relaxed) != 0) {
            let at = clock();
            limbs = std::array::from_fn(|i| Brush::unpacked(NOW[i].load(Relaxed), at).unwrap_or_default());
        }
        self.meets(&limbs, block, gain);
    }

    fn meets(&mut self, limbs: &[Brush; LIMBS], block: &mut [[f32; 2]], gain: f32) {
        let (mut sums, mut hz) = ([0.0f32; 2], (0.0, 200.0));
        for (limb, brush) in limbs.iter().enumerate() {
            let (loud, of) = brush.felt();
            let loud = loud * if limb < 2 { 1.0 } else { LEGS };
            sums[limb % 2] += loud * loud;
            if loud > hz.0 {
                hz = (loud, of);
            }
        }
        self.hiss.holds(sums.map(f32::sqrt), hz.1);
        for (made, sum) in MADE.iter().zip(sums) {
            if sum > 0.0 {
                made.fetch_add(block.len() as u32, Relaxed);
            }
        }
        self.hiss.add(block, gain);
    }

    /// Current level of the rustle (order.rs).
    pub(super) fn soon(&self, frames: i32) -> f32 {
        self.hiss.soon(frames)
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt;
    use super::super::grain::tests::between;
    use super::*;
    use std::f32::consts::TAU;

    /// Movement of a ped: speed (m/s), steps per second, maximum speed of the hands relative to the body (m/s).
    #[derive(Clone, Copy)]
    struct Way([f32; 3]);
    /// In a crouch.
    const HURRIES: Way = Way([2.4, 2.4, 0.9]);
    const CREEPS: Way = Way([1.2, 1.6, 0.5]);

    impl Way {
        /// Phase of the left hand's swing at `t` seconds, 0 to 1: it moves forward in the first half.
        fn turn(&self, t: f32) -> f32 {
            (0.5 * self.0[1] * t).fract()
        }

        /// Sweep speed of each limb at that time. The right leg moves with the left hand; a leg moves faster than a hand.
        fn sweeps(&self, t: f32) -> [f32; LIMBS] {
            let [pace, _, swing] = self.0;
            std::array::from_fn(|i| {
                let (off, most) = ([0.0, 0.5, 0.5, 0.0][i], if i < 2 { swing } else { 0.65 * 1.6 * pace });
                crate::grass::sweep(pace, most * (TAU * (self.turn(t) + off)).sin().max(0.0), most)
            })
        }
    }

    /// The signal over `seconds`, with the contacts updated 40 times per second. `limbs`: which share of the density
    /// each limb has.
    fn made(grass: &mut Grass, way: Way, seconds: f32, limbs: [f32; LIMBS], is: Brush) -> Vec<[f32; 2]> {
        let mut all = vec![[0.0; 2]; (seconds * RATE) as usize];
        for (n, block) in all.chunks_mut(1200).enumerate() {
            let fast = way.sweeps(n as f32 / 40.0);
            let now = std::array::from_fn(|i| Brush { thick: is.thick * limbs[i], fast: fast[i], ..is });
            block.chunks_mut(128).for_each(|piece| grass.meets(&now, piece, 1.0));
        }
        all
    }

    const HANDS: [f32; LIMBS] = [1.0, 1.0, 0.0, 0.0];
    const BUSH: Brush = Brush { of: Twigs, thick: 0.9, fast: 0.0, high: 1.0, hides: 1.0, wet: 0.0 };

    /// Level in the left hand (dB, over 3 ms at most and over 100 ms at most) and median frequency (Hz).
    fn told(way: Way, limbs: [f32; LIMBS], is: Brush) -> [f32; 3] {
        let own: Vec<f32> = made(&mut Grass::new(5), way, 20.0, limbs, is).iter().map(|x| x[0]).collect();
        let sorted = |mut of: Vec<f32>| { of.sort_by(f32::total_cmp); of };
        let part = |of: &[f32], part: f32| of[(part * (of.len() - 1) as f32) as usize];
        let turns: Vec<f32> = own.windows(2).enumerate().filter(|(_, w)| w[0] <= 0.0 && w[1] > 0.0).map(|(i, _)| i as f32).collect();
        [part(&sorted(felt::levels(&own, 3)), 0.98), part(&sorted(felt::levels(&own, 100)), 0.95), RATE / part(&sorted(turns.windows(2).map(|w| w[1] - w[0]).collect()), 0.5)]
    }

    #[test]
    fn it_swells_with_each_stride_now_left_and_now_right() {
        let of = made(&mut Grass::new(31), HURRIES, 40.0, HANDS, BUSH);
        let mut sums = [[0.0f32; 2]; 2];
        for (i, x) in of.iter().enumerate() {
            let turn = HURRIES.turn(i as f32 / RATE);
            for (half, middle) in [0.30, 0.80].into_iter().enumerate() {
                if (turn - middle).abs() < 0.12 {
                    sums[half] = [0, 1].map(|hand| sums[half][hand] + x[hand] * x[hand]);
                }
            }
        }
        assert!(sums[0][0] > 3.0 * sums[0][1] && sums[1][1] > 3.0 * sums[1][0], "{sums:?}");
    }

    #[test]
    fn the_faster_and_the_denser_the_stronger() {
        let [whole, thin, creeps, low] = [(HURRIES, BUSH), (HURRIES, Brush { thick: 0.25, ..BUSH }), (CREEPS, BUSH), (HURRIES, Brush { high: 0.0, ..BUSH })].map(|(way, is)| told(way, [1.0; 4], is));
        println!("in a bush {whole:.1?}, thin {thin:.1?}, slower {creeps:.1?}, low {low:.1?}");
        // Noticed, but below a single event.
        assert!((18.0..22.0).contains(&whole[0]) && (14.5..18.5).contains(&whole[1]), "{whole:?}");
        for less in [thin, creeps, low] {
            assert!((1.5..8.0).contains(&(whole[1] - less[1])), "{less:?}");
        }
    }

    #[test]
    fn each_kind_is_another_one() {
        let [blades, stalks, twigs, wet] = [Blades, Stalks, Twigs, Twigs].into_iter().enumerate().map(|(i, of)| told(HURRIES, [1.0; 4], Brush { of, wet: f32::from(i == 3), ..BUSH })).collect::<Vec<_>>().try_into().unwrap();
        println!("blades {blades:.1?}, stalks {stalks:.1?}, twigs {twigs:.1?}, wet {wet:.1?}");
        assert!(stalks[2] < 0.93 * twigs[2] && twigs[2] < 0.96 * blades[2] && wet[2] < 0.95 * twigs[2], "Hz");
        assert!((1.5..5.0).contains(&(twigs[1] - wet[1])) && [blades, stalks].iter().all(|is| (is[1] - twigs[1]).abs() < 2.5), "dB");
    }

    /// One swell for each stride, and not a series of pulses: the level over 20 ms rises from a quarter of its highest value to a half
    /// no more often than that. No rumble and nothing shrill.
    #[test]
    fn it_is_no_rattle() {
        for of in [Blades, Stalks, Twigs] {
            let own: Vec<f32> = made(&mut Grass::new(77), HURRIES, 30.0, [1.0; 4], Brush { of, ..BUSH }).iter().map(|x| x[0]).collect();
            let hull: Vec<f32> = own.chunks(960).map(|c| c.iter().map(|x| x * x).sum::<f32>().sqrt()).collect();
            let mut sorted = hull.clone();
            sorted.sort_by(f32::total_cmp);
            let high = sorted[95 * hull.len() / 100];
            let (mut rises, mut rested) = (0, true);
            for level in hull {
                if level < 0.2 * high {
                    rested = true;
                } else if level > 0.5 * high && rested {
                    (rises, rested) = (rises + 1, false);
                }
            }
            let some = &own[..48_000 * 4];
            let [low, shrill] = [between(some, 5, 80), between(some, 420, 900)];
            println!("{of:?}: {:.2} a second, {low:.3} under 80 Hz, {shrill:.3} over 420", rises as f32 / 30.0);
            assert!(rises as f32 / 30.0 < 1.3 * HURRIES.0[1] && low < 0.05 && shrill < 0.10, "{of:?}: {rises}, {low}, {shrill}");
        }
    }

    #[test]
    fn there_is_no_signal_without_plants_or_movement() {
        let mut grass = Grass::new(3);
        let nothing = [
            Brush { thick: 0.0, fast: 5.0, ..BUSH }, Brush { fast: 0.0, ..BUSH }, Brush { thick: f32::NAN, fast: 5.0, ..BUSH },
            Brush { fast: f32::NAN, ..BUSH }, Brush { fast: -2.0, ..BUSH },
        ];
        for is in nothing {
            let mut block = vec![[0.0; 2]; 48_000];
            block.chunks_mut(480).for_each(|piece| grass.meets(&[is; LIMBS], piece, 1.0));
            assert!(grass.hiss.rests() && block.iter().all(|x| *x == [0.0; 2]) && is.packed(9) == 0, "{is:?}");
        }
        // Invalid values in the other fields do not corrupt the signal.
        let odd = Brush { high: f32::NAN, hides: f32::NAN, wet: f32::NAN, thick: 7.0, fast: 1e9, of: Twigs };
        let mut block = vec![[0.0; 2]; 48_000];
        block.chunks_mut(128).for_each(|piece| grass.meets(&[odd; LIMBS], piece, 1.0));
        assert!(block.iter().all(|x| x[0].is_finite() && x[0].abs() < 0.5), "all there");
    }

    #[test]
    fn a_report_of_the_script_expires_after_150_ms() {
        let is = Brush { of: Twigs, thick: 0.5, fast: 3.25, high: 0.25, hides: 1.0, wet: 0.0 };
        for at in [0u32, 5, (1 << TIME) - 20, u32::MAX - 3] {
            let told = is.packed(at);
            let now = |later: u32| Brush::unpacked(told, at.wrapping_add(later));
            let back = now(0).unwrap();
            assert!((back.of, back.fast, back.hides, back.wet) == (Twigs, 3.25, 1.0, 0.0) && (back.thick - 0.5).abs() < 0.005 && (back.high - 0.25).abs() < 0.005, "{back:?}");
            assert_eq!([100, 150, 151, 5000].map(|later| now(later).is_some()), [true, true, false, false], "{at}");
        }
        assert_eq!(Brush { fast: 99.0, ..is }.packed(7) >> TIME, Brush { fast: 15.94, ..is }.packed(7) >> TIME);
        // Very small values are not rounded to zero; zero remains zero.
        let faint = Brush::unpacked(Brush { thick: 1e-4, fast: 1e-4, ..is }.packed(7), 7).unwrap();
        assert!(faint.thick > 0.0 && faint.fast > 0.0);
        assert_eq!((Brush::default().packed(7), Brush::unpacked(0, 7)), (0, None));
    }

    /// Transfer between the two threads, as in the game.
    #[test]
    fn it_goes_from_the_script_to_the_sound() {
        let mut grass = Grass::new(9);
        let mut said = |fast: f32, gain: f32| {
            let mut all = 0.0f32;
            tell(&[Brush { fast, ..BUSH }; LIMBS]);
            for _ in 0..100 {
                let mut block = [[0.0; 2]; 480];
                grass.add(&mut block, gain);
                all += block.iter().map(|x| x[0] * x[0]).sum::<f32>();
            }
            all
        };
        assert!(said(3.0, 0.1) > 0.0 && super::made()[0] >= 100);
        said(0.0, 0.1);
        assert_eq!(said(0.0, 0.1), 0.0);
        // If the effect is off, there is no rustle.
        assert!(said(3.0, 0.0) == 0.0 && super::made() == [0; 2]);
        tell(&[Brush::default(); LIMBS]);
        assert_eq!(grass.soon(4800), 0.0);
    }
}
