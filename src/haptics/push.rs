//! A push of the shell of the controller against the hands, which is perceived as a movement and not as a vibration. "Backwards" means
//! towards the person holding the controller, "forwards" away from them. The design is based on measurements with the controller's
//! accelerometer and on published research:
//!
//! - After two or three cycles at 57 Hz, the resonance frequency of the shell, it rings on. Here each push is designed to leave no
//!   vibration 25 ms later.
//! - A push is one-sided: up to 10 m/s² backwards, and 40 to 60% of that forwards. A positive drive moves the shell backwards, on both
//!   sides (measured with the accelerometer).
//! - Both actuators have to act at the same moment to move the whole shell. If one of them is 5 ms late, the shell only twists, with half
//!   the force. The two hands therefore differ in level, never in timing.

use std::f32::consts::{PI, TAU};
use std::sync::LazyLock;

use super::grain::Shape;
use super::rain::RATE;

/// Waveform of a push.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(super) enum Push {
    /// The most one-sided waveform: 8.6 m/s² backwards in a pulse of 5 ms, 3.4 m/s² forwards.
    Sharp,
    /// More force: 9.8 m/s² backwards, 5.9 m/s² forwards. The shell reaches 1.5 times the velocity of [`Push::Sharp`].
    Heavy,
    /// The strongest waveform that peaks as early as [`Push::Sharp`]. 8.6 m/s² backwards, 5.1 m/s² forwards.
    First,
    /// Like [`Push::First`], but without the part that stops the vibration, because a body follows.
    Open,
    /// The body: a 57 Hz oscillation that decays quickly. At this frequency the actuators are strongest.
    Short,
    /// A snap: one and a quarter oscillations.
    Crack,
}

/// Drive levels at support points that are `STEP` audio frames (2.5 ms) apart, with cosine interpolation in between.
/// The signal therefore contains nothing above 200 Hz, which would only be audible. The levels are optimized for the
/// response of the shell in the hands, measured with the controller's accelerometer: the strongest drive that leaves no
/// vibration behind and moves the shell forwards by at most 0.4 of the backward peak (0.6 for `HEAVY` and `FIRST`), and
/// the simplest one among those of nearly equal strength. As a further condition, little vibration remains in
/// controllers that resonate 3 Hz lower or higher, or ring longer.
const STEP: usize = 120;
const SHARP: [f32; 14] = [0.53, 0.77, 0.77, 0.77, -0.19, -1.0, 1.0, -0.26, -0.26, -0.26, -0.02, 0.04, 0.04, 0.04];
const HEAVY: [f32; 17] = [-0.11, -0.11, -0.11, 1.0, 1.0, 1.0, 0.67, -0.18, -1.0, 1.0, 0.35, 0.35, 0.35, 0.42, 0.58, 0.58, 0.58];
const FIRST: [f32; 14] = [0.69, 0.69, 0.69, 0.67, -0.38, -1.0, 1.0, 0.34, 0.34, 0.34, 0.34, 0.50, 0.50, 0.50];
/// Resonance frequency of the shell (Hz); decay time constant of the body, its length and its attack time (s); and the frequency of the
/// snap (Hz).
const RINGS: f32 = 57.0;
const DIES: f32 = 0.03;
const LASTS: f32 = 0.25;
const COMES: f32 = 0.004;
const CRACKS: f32 = 150.0;
/// Number of waveforms.
const KINDS: usize = 6;
/// Audio frames from the start of each waveform to its peak, in the order of [`Push`]; a body and a snap start at the moment for which they
/// are scheduled.
const TOPS: [i32; KINDS] = [7 * STEP as i32, 10 * STEP as i32, 7 * STEP as i32, 7 * STEP as i32, 0, 0];

impl Push {
    /// Lead time of this push.
    pub(super) const fn lead(self) -> i32 {
        TOPS[self as usize]
    }
}

/// The waveforms, frame by frame, in the order of [`Push`].
static DRIVES: LazyLock<[Vec<f32>; KINDS]> = LazyLock::new(|| {
    let round = |places: &[f32]| {
        let place = |i: usize| if i == 0 { 0.0 } else { places.get(i - 1).copied().unwrap_or(0.0) };
        (0..(places.len() + 1) * STEP).map(|i| place(i / STEP) + (place(i / STEP + 1) - place(i / STEP)) * (0.5 - 0.5 * (PI * (i % STEP) as f32 / STEP as f32).cos())).collect()
    };
    let hull = |t: f32| (-t / DIES).exp() * (t / COMES).min(1.0) * ((LASTS - t) / 0.02).clamp(0.0, 1.0);
    let body = (0..(LASTS * RATE) as usize).map(|i| (TAU * RINGS * i as f32 / RATE).sin() * hull(i as f32 / RATE)).collect();
    [round(&SHARP), round(&HEAVY), round(&FIRST), round(&FIRST[..7]), body, Shape::Crisp.wave(CRACKS)]
});

/// A push that is active or scheduled.
#[derive(Clone, Copy)]
struct One {
    push: Push,
    /// Next frame of the waveform; negative: frames until it starts.
    at: i32,
    /// Level in the left and in the right hand; negative: forwards.
    loud: [f32; 2],
}

/// Maximum number of simultaneous pushes.
const MOST: usize = 24;

pub(super) struct Pushes {
    all: [One; MOST],
    n: usize,
}

impl Pushes {
    pub(super) const fn new() -> Self {
        Self { all: [One { push: Push::Sharp, at: 0, loud: [0.0; 2] }; MOST], n: 0 }
    }

    /// Schedules a push that peaks `after` frames after the start of the next block.
    pub(super) fn put(&mut self, push: Push, after: i32, loud: [f32; 2]) {
        if self.n < MOST {
            self.all[self.n] = One { push, at: push.lead() - after, loud };
            self.n += 1;
        }
    }

    /// Removes the pushes that have not started yet; active ones are completed.
    pub(super) fn call_off(&mut self) {
        let mut left = 0;
        for i in 0..self.n {
            if self.all[i].at > 0 {
                self.all[left] = self.all[i];
                left += 1;
            }
        }
        self.n = left;
    }

    /// Whether no push is active or scheduled.
    pub(super) fn rests(&self) -> bool {
        self.n == 0
    }

    /// Level of the strongest push.
    pub(super) fn loudest(&self) -> f32 {
        self.all[..self.n].iter().fold(0.0, |top, one| top.max(one.loud[0].abs()).max(one.loud[1].abs()))
    }

    /// Adds the pushes to `block`, multiplied by `strong`.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], strong: f32) {
        let mut left = 0;
        for i in 0..self.n {
            let mut one = self.all[i];
            let drive = &DRIVES[one.push as usize];
            let (from, waits) = (usize::try_from(one.at).unwrap_or(0), usize::try_from(-one.at).unwrap_or(0));
            for (to, x) in block.iter_mut().skip(waits).zip(drive.iter().skip(from)) {
                *to = [to[0] + x * one.loud[0] * strong, to[1] + x * one.loud[1] * strong];
            }
            one.at += block.len() as i32;
            if one.at < drive.len() as i32 {
                self.all[left] = one;
                left += 1;
            }
        }
        self.n = left;
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Response of the shell in the hands (m/s², positive: backwards), fitted to measurements with the controller's
    /// accelerometer: two resonances with frequency (Hz) and Q factor, and the coefficients of the numerator.
    pub(crate) fn shell(of: &[f32]) -> Vec<f64> {
        moves(of, [[56.57, 2.722], [44.63, 1.361]], [3.178, 1.454, 0.2269])
    }

    /// The same for a firm grip, as during play, fitted to the measured response to 86 single rounds and 60 bursts: 2
    /// dB less below 50 Hz.
    pub(crate) fn played(of: &[f32]) -> Vec<f64> {
        moves(of, [[65.0, 1.1472], [53.8181, 3.3256]], [2.236, 2.4114, -0.2999])
    }

    fn moves(of: &[f32], modes: [[f64; 2]; 2], above: [f64; 3]) -> Vec<f64> {
        let of_first = std::f64::consts::TAU * modes[0][0];
        let above = [[1.0, 0.0, 0.0], [above[0], above[1] * of_first, above[2] * of_first * of_first]];
        let mut x: Vec<f64> = of.iter().map(|x| f64::from(*x)).chain([0.0; 4800]).collect();
        for ([hz, sharp], [a, b, c]) in modes.into_iter().zip(above) {
            let (k, w) = (2.0 * f64::from(RATE), std::f64::consts::TAU * hz);
            // Both polynomials are transformed from s to z (bilinear).
            let z = |a: f64, b: f64, c: f64| [a * k * k + b * k + c, 2.0 * c - 2.0 * a * k * k, a * k * k - b * k + c];
            let (over, under) = (z(a, b, c), z(1.0, w / sharp, w * w));
            let mut kept = [0.0; 2];
            for x in &mut x {
                let y = (over[0] * *x) / under[0] + kept[0];
                kept = [(over[1] * *x - under[1] * y) / under[0] + kept[1], (over[2] * *x - under[2] * y) / under[0]];
                *x = y;
            }
        }
        x
    }

    /// Highest acceleration backwards, and highest acceleration forwards.
    pub(crate) fn ways(of: &[f64]) -> [f64; 2] {
        [of.iter().fold(0.0, |a: f64, x| a.max(*x)), of.iter().fold(0.0, |a: f64, x| a.max(-x))]
    }

    /// RMS of a 5 ms window, once per millisecond.
    pub(crate) fn loud(of: &[f64]) -> Vec<f64> {
        of.windows(240).step_by(48).map(|w| (w.iter().map(|x| x * x).sum::<f64>() / 240.0).sqrt()).collect()
    }

    pub(crate) fn side(of: &[[f32; 2]], side: usize) -> Vec<f32> {
        of.iter().map(|x| x[side]).collect()
    }

    /// The time of the peak (frames).
    const AT: i32 = Push::Heavy.lead() + 5;

    fn one(push: Push, loud: f32) -> Vec<f32> {
        let (mut pushes, mut all) = (Pushes::new(), vec![[0.0; 2]; 4800]);
        pushes.put(push, AT, [loud; 2]);
        all.chunks_mut(441).for_each(|block| pushes.add(block, 1.0));
        assert!(pushes.rests());
        assert!(all.iter().all(|x| x[0] == x[1] && x[0].abs() <= 1.0001));
        all.iter().map(|x| x[0]).collect()
    }

    #[test]
    fn a_push_goes_one_way_and_leaves_nothing() {
        for (push, towards_player, away_from_player) in [(Push::Sharp, 8.0..9.2, 3.0..3.8), (Push::Heavy, 9.2..10.4, 5.3..6.5), (Push::First, 8.0..9.2, 4.6..5.6)] {
            let is = shell(&one(push, 1.0));
            let [to, from] = ways(&is);
            assert!(towards_player.contains(&to) && away_from_player.contains(&from), "{push:?}: {to} and {from} m/s2");
            // The peak is at the moment for which it was scheduled.
            let top = is.iter().position(|x| *x == to).unwrap() as f32 / 48.0;
            assert!((top - AT as f32 / 48.0).abs() < 1.0, "{push:?}: at {top} ms");
            let (loud, at) = (loud(&is), top as usize);
            assert!(loud[at + 32..].iter().all(|l| *l < 0.08 * loud[at - 2]), "{push:?}: {:?}", &loud[at..at + 60]);
            // With inverted sign, the movement is the same in the opposite direction.
            assert!((ways(&shell(&one(push, -1.0)))[1] - to).abs() < 1e-6);
        }
        // Two plain cycles at the resonance: nearly as strong forwards as backwards, and the shell rings on.
        let long = (2.0 / RINGS * RATE) as usize;
        let plain: Vec<f32> = (0..4800).map(|i| if i < long { 0.5 * (TAU * RINGS * i as f32 / RATE).sin() * (PI * i as f32 / long as f32).sin().max(0.0).sqrt() } else { 0.0 }).collect();
        let is = shell(&plain);
        let ([to, from], loud) = (ways(&is), loud(&is));
        assert!(from > 0.8 * to && loud[60] > 0.08 * loud.iter().fold(0.0, |a: f64, l| a.max(*l)), "{to} {from}");
    }

    /// A push that has not started yet can be called off, one that plays is completed. The size of the blocks makes no difference.
    #[test]
    fn a_push_is_completed_or_called_off() {
        let all = |blocks: usize, off: usize| {
            let (mut pushes, mut all) = (Pushes::new(), vec![[0.0; 2]; 9600]);
            pushes.put(Push::Sharp, 1000, [0.5, 1.0]);
            pushes.put(Push::Crack, 3000, [1.0, 0.5]);
            let mut from = 0;
            for block in all.chunks_mut(blocks) {
                if from <= off && off < from + block.len() {
                    pushes.call_off();
                }
                from += block.len();
                pushes.add(block, 1.0);
            }
            assert!(pushes.rests() && pushes.loudest() == 0.0);
            all
        };
        let (whole, called) = (all(480, 9_999), all(480, 1500));
        assert_eq!(whole, all(77, 9_999));
        assert!(whole[3000..].iter().any(|x| x[0] > 0.5) && called[..2900] == whole[..2900] && called[3000..].iter().all(|x| *x == [0.0; 2]));
        assert_eq!(all(480, 0), vec![[0.0; 2]; 9600]);
    }
}
