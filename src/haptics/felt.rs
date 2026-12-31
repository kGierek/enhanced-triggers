//! For the unit tests: strength at which a hand feels the signal of an actuator, in dB above the perception threshold.
//! The level of the signal alone does not show this, as both the response of the controller and the sensitivity of the
//! hand depend on the frequency.
//!
//! The response is that measured with the controller's accelerometer: a resonance, and the same acceleration at all
//! frequencies above it. The threshold is that of a hand that holds a grip (Morioka and Griffin, 2006).
//!
//! During play a single event is noticed from about 25 dB on, and a repeated one from about 21 dB on.

use super::rain::RATE;
use std::f64::consts::{PI, TAU};

/// Resonance of the shell: frequency (Hz) and Q factor; and its acceleration above the resonance at the actuators' full
/// scale (m/s²).
const RINGS: [f64; 2] = [57.0, 2.6];
const SHAKES: f64 = 4.9;
/// Inverse of the perception threshold (s²/m) as a filter, accurate to 1 dB from 40 to 500 Hz: a first-order high-pass
/// (Hz), two second-order low-passes (Hz, Q factor), and the overall gain.
const FROM: f64 = 300.0;
const TO: [[f64; 2]; 2] = [[213.5, 0.826], [195.0, 0.553]];
const MUCH: f64 = 125.3;

/// Applies a second-order filter with this frequency (Hz) and Q factor. `b`: the numerator's coefficients, as a
/// function of the prewarped frequency.
fn two(of: &mut [f64], [hz, sharp]: [f64; 2], b: impl Fn(f64) -> [f64; 3]) {
    let k = (PI * hz / f64::from(RATE)).tan();
    let all = 1.0 / (1.0 + k / sharp + k * k);
    let (b, a) = (b(k).map(|b| b * all), [2.0 * (k * k - 1.0) * all, (1.0 - k / sharp + k * k) * all]);
    let mut kept = [0.0; 2];
    for x in of {
        let y = b[0] * *x + kept[0];
        kept = [b[1] * *x - a[0] * y + kept[1], b[2] * *x - a[1] * y];
        *x = y;
    }
}

/// Strength in one hand for the signal of its actuator, for each millisecond: the average over `ms` around it, in dB
/// above the perception threshold.
pub(super) fn levels(of: &[f32], ms: usize) -> Vec<f32> {
    levels_in(of, ms, RINGS[1])
}

/// The same in a grip in which the resonance has this Q factor: up to 4 in a light one.
pub(super) fn levels_in(of: &[f32], ms: usize, sharp: f64) -> Vec<f32> {
    // The shell continues to vibrate after the end of the signal.
    let mut x: Vec<f64> = of.iter().map(|x| f64::from(*x) * SHAKES * MUCH).chain([0.0; 4800]).collect();
    two(&mut x, [RINGS[0], sharp], |_| [1.0, -2.0, 1.0]);
    TO.into_iter().for_each(|to| two(&mut x, to, |k| [k * k, 2.0 * k * k, k * k]));
    let (part, mut low) = (1.0 - (-TAU * FROM / f64::from(RATE)).exp(), 0.0);
    let mut sums = vec![0.0];
    for x in x {
        low += part * (x - low);
        sums.push(sums[sums.len() - 1] + (x - low) * (x - low));
    }
    let half = 24 * ms;
    (0..sums.len()).step_by(48).map(|i| (10.0 * ((sums[(i + half).min(sums.len() - 1)] - sums[i.saturating_sub(half)]) / (2 * half) as f64).max(1e-9).log10()) as f32).collect()
}

/// The same for the part of the signal above about 110 Hz: the edges and clicks, without the slow pulses.
pub(super) fn crisp(of: &[f32], ms: usize) -> Vec<f32> {
    let mut x: Vec<f64> = of.iter().map(|x| f64::from(*x)).collect();
    (0..2).for_each(|_| two(&mut x, [110.0, 0.707], |_| [1.0, -2.0, 1.0]));
    levels(&x.iter().map(|x| *x as f32).collect::<Vec<_>>(), ms)
}

/// Highest strength over 3 ms (dB), and for how long it stays within 10 dB of it (ms). Below 25 to 30 ms a signal of any frequency is
/// perceived as an impact, above as a vibration (Remache-Vinueza et al., Scientific Reports 15, 5057, 2025).
#[cfg(test)]
pub(super) fn lasts(of: &[f32]) -> (f32, f32) {
    let db = levels(of, 3);
    let top = db.iter().copied().fold(f32::MIN, f32::max);
    (top, db.iter().filter(|d| **d > top - 10.0).count() as f32)
}

/// Highest strength over 3 ms (dB). For comparison, a footstep on stone has 19 dB when walking, 22 dB when jogging and
/// 24 dB when sprinting (tread.rs).
pub(super) fn over(of: &[f32]) -> f32 {
    levels(of, 3).into_iter().fold(f32::MIN, f32::max)
}

/// The highest of these levels.
#[cfg(test)]
pub(super) fn highest(of: &[f32]) -> f32 {
    of.iter().copied().fold(f32::MIN, f32::max)
}

/// The same for the hand in which it is higher.
pub(super) fn best(of: &[[f32; 2]]) -> f32 {
    [0, 1].map(|hand| over(&of.iter().map(|x| x[hand]).collect::<Vec<_>>())).into_iter().fold(f32::MIN, f32::max)
}

#[test]
fn it_is_the_pad_as_it_was_measured() {
    let wave = |hz: f32| -> Vec<f32> { (0..48_000).map(|i| 0.1 * (std::f32::consts::TAU * hz * i as f32 / RATE).sin()).collect() };
    // A tenth of full scale: a peak of 0.49 m/s², 0.35 m/s² RMS, and 2.6 times that at 57 Hz. The threshold is 0.046
    // m/s² at 57 Hz, 0.027 at 160 Hz, 0.043 at 250 Hz and 0.18 at 400 Hz.
    for (hz, is) in [(57.0, 25.8), (160.0, 22.6), (250.0, 18.3), (400.0, 5.6)] {
        let now = levels(&wave(hz), 100)[500];
        assert!((now - is).abs() < 1.0, "{hz}: {now}");
    }
    assert!(over(&[0.0; 4800]) < -80.0);
}
