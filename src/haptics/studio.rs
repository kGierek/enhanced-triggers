//! Short sounds that are made as a whole before they play, for effects that are known in advance. Nothing is limited while they play, so
//! that they have no distortion, and each of them has exactly the level that it is given.
//!
//! - [`struck`]: the contact of two things as it is felt. Each part of the contact strikes their resonances, which die away within a few
//!   periods. Their frequency tells how hard the things are: a body has 60 to 110 Hz, wood 120 to 180 Hz, metal 200 to 300 Hz. When the
//!   parts follow each other, and how strong each of them is, comes from the title's own sound, whose level is known before it is heard
//!   (ahead.rs): a magazine that slides in and catches has another rhythm than a bolt that is let go.
//! - [`dense`]: a sound as loud as the range of the actuators allows. Its peaks are taken off, and what that adds outside the range that the
//!   hands feel is filtered out again, which leaves lower peaks each time. Saturation alone would add a buzz there, which is only heard.

use std::f32::consts::{PI, SQRT_2, TAU};
use std::sync::Arc;

use super::rain::RATE;

/// Rate of the samples (Hz): one for this number of frames.
pub(super) const COARSE: usize = 4;
pub(super) const FINE: f32 = RATE / COARSE as f32;

/// The range that the hands feel (Hz). What is below it is left to pulses made for the purpose, what is above it is only heard.
const RANGE: (f32, f32) = (90.0, 420.0);

/// Filters a whole sound, forwards and backwards, so that nothing in it is delayed. `high`: what is above `hz` remains.
pub(super) fn keeps(x: &mut [f32], hz: f32, high: bool) {
    let k = (PI * hz / FINE).tan();
    let all = 1.0 + SQRT_2 * k + k * k;
    let (b, mid) = if high { (1.0 / all, -2.0) } else { (k * k / all, 2.0) };
    let [a1, a2] = [2.0 * (k * k - 1.0) / all, (1.0 - SQRT_2 * k + k * k) / all];
    let mut pass = |back: bool| {
        let mut low = [0.0f32; 2];
        for i in 0..x.len() {
            let x = &mut x[if back { x.len() - 1 - i } else { i }];
            let is = b * *x + low[0];
            low = [b * mid * *x - a1 * is + low[1], b * *x - a2 * is];
            *x = is;
        }
    };
    pass(false);
    pass(true);
}

/// Time on either side of a sample in which the highest level determines its gain (s); the share of the differences in level that remains;
/// and the lowest level that is raised, as a share of the highest one.
const NEAR: f32 = 0.0025;
const DIFFERS: f32 = 0.25;
const FAINT: f32 = 0.03;

/// Divides a sound by its level around each sample, so that its loud beginning leaves the rest of it perceptible. `differs`: the share of
/// the differences in level that remains. The gain is smooth and never too high, as the highest level is searched on both sides and averaged
/// over a part of that time.
pub(super) fn even(x: &mut [f32], differs: f32) {
    let near = (NEAR * FINE) as usize;
    let size: Vec<f32> = x.iter().map(|x| x.abs()).collect();
    let top = size.iter().copied().fold(f32::MIN_POSITIVE, f32::max);
    let around = |i: usize, by: usize| i.saturating_sub(by)..(i + by + 1).min(size.len());
    let highest: Vec<f32> = (0..size.len()).map(|i| size[around(i, 2 * near)].iter().copied().fold(0.0, f32::max)).collect();
    for (i, x) in x.iter_mut().enumerate() {
        let part = &highest[around(i, near)];
        let level = part.iter().sum::<f32>() / part.len() as f32;
        *x /= (level.powf(1.0 - differs) * top.powf(differs)).max(FAINT * top);
    }
}

/// How often the peaks are taken off ([`step`]), and how often the level is made even after that; and the gains before the first time and
/// before the others.
const ROUNDS: usize = 16;
const EVENS: usize = 2;
pub(super) const STEPS: usize = 1 + ROUNDS + EVENS;
const DRIVES: [f32; 2] = [1.7, 1.12];

/// One of the [`STEPS`] that make a sound dense. The last one leaves a highest level of 1.
pub(super) fn step(x: &mut [f32], n: usize) {
    step_in(x, n, RANGE);
}

/// The same with another range (Hz). As each step filters the sound once more, what is left of it in the end is narrower than this range.
fn step_in(x: &mut [f32], n: usize, range: (f32, f32)) {
    if (1..=ROUNDS).contains(&n) {
        let by = DRIVES[usize::from(n > 1)];
        x.iter_mut().for_each(|x| *x = (*x * by).clamp(-1.0, 1.0));
    }
    keeps(x, range.0, true);
    keeps(x, range.1, false);
    if n == 0 {
        even(x, DIFFERS);
    } else if n > ROUNDS {
        even(x, 0.0);
    }
}

/// All steps at once.
pub(super) fn dense(x: &mut [f32]) {
    dense_in(x, RANGE);
}

pub(super) fn dense_in(x: &mut [f32], range: (f32, f32)) {
    (0..STEPS).for_each(|n| step_in(x, n, range));
}

/// What is struck: resonances with their frequency (Hz), sharpness and level; and for how long the two things press against each other (s),
/// which is longer the softer they are.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Thing {
    pub(super) modes: [[f32; 3]; 2],
    pub(super) soft: f32,
}

/// A part of a contact begins where the level rises above that of the parts before it, which fall with this time constant (s); it counts from
/// this share of the highest level on.
const FALLS: f32 = 0.005;
const COUNTS: f32 = 0.10;
/// Time after the last part in which the resonances die away (s).
const REST: f32 = 0.060;

/// A contact with this course of its level, one value for each `step` seconds. Its highest peak is 1.
pub(super) fn struck(levels: &[f32], step: f32, of: &Thing) -> Vec<f32> {
    let top = levels.iter().copied().fold(0.0f32, f32::max);
    if !(top > 0.0) || !(step > 0.0) {
        return Vec::new();
    }
    let n = ((levels.len() as f32 * step + of.soft + REST) * FINE) as usize;
    let (mut blows, mut before) = (vec![0.0f32; n], 0.0f32);
    for (k, &level) in levels.iter().enumerate() {
        before *= (-step / FALLS).exp();
        if level - before > COUNTS * top {
            blows[(k as f32 * step * FINE) as usize] += (level - before) / top;
        }
        before = before.max(level);
    }
    let mut all = rings(&blows, of);
    // What a blow has far below its resonances would make the shell of the controller swing, which feels like rubber.
    keeps(&mut all, 0.45 * of.modes[0][0].min(of.modes[1][0]), true);
    let top = all.iter().fold(f32::MIN_POSITIVE, |top, x| top.max(x.abs()));
    // The end of the last period goes out.
    let goes = (0.010 * FINE) as usize;
    let last = n - n.min(goes);
    for (i, x) in all.iter_mut().enumerate() {
        *x *= (1.0 - (i.saturating_sub(last)) as f32 / goes as f32) / top;
    }
    all
}

/// The resonances of a thing after these blows, one value for each sample.
pub(super) fn rings(blows: &[f32], of: &Thing) -> Vec<f32> {
    let n = blows.len();
    // The pressure rises and falls as a half wave.
    let long = ((of.soft * FINE) as usize).max(1);
    let press: Vec<f32> = (0..long).map(|i| (PI * (i as f32 + 0.5) / long as f32).sin() * PI / (2.0 * long as f32)).collect();
    let mut force = vec![0.0f32; n];
    for (i, blow) in blows.iter().enumerate().filter(|(_, blow)| **blow > 0.0) {
        for (to, press) in force[i..].iter_mut().zip(&press) {
            *to += blow * press;
        }
    }
    let mut all = vec![0.0f32; n];
    for [hz, sharp, loud] in of.modes {
        let (w, r) = (TAU * hz / FINE, (-PI * hz / (sharp * FINE)).exp());
        let mut was = [0.0f32; 2];
        for (to, force) in all.iter_mut().zip(&force) {
            let is = r * w.sin() * force + 2.0 * r * w.cos() * was[0] - r * r * was[1];
            was = [is, was[0]];
            *to += loud * is;
        }
    }
    all
}

/// A sound that plays, or is to come.
struct One {
    x: Arc<[f32]>,
    /// Next frame of it; negative: frames until it begins. Level in each hand.
    at: i32,
    loud: [f32; 2],
}

impl One {
    fn at(&self, frame: i32) -> f32 {
        let (i, part) = (frame as usize / COARSE, (frame as usize % COARSE) as f32 / COARSE as f32);
        let of = |i: usize| self.x.get(i).copied().unwrap_or(0.0);
        of(i) + (of(i + 1) - of(i)) * part
    }
}

/// Plays such sounds, at most `N` at once. Used on the audio thread.
pub(super) struct Player<const N: usize> {
    all: [Option<One>; N],
}

impl<const N: usize> Player<N> {
    pub(super) const fn new() -> Self {
        Self { all: [const { None }; N] }
    }

    /// Schedules a sound that begins `after` frames after the start of the next block; `loud`: its highest peak in each hand, as a share of
    /// the range of the actuators. False: there is no room for it.
    pub(super) fn plays(&mut self, x: Arc<[f32]>, after: i32, loud: [f32; 2]) -> bool {
        let free = self.all.iter_mut().find(|one| one.is_none());
        free.map(|to| *to = Some(One { x, at: -after, loud })).is_some()
    }

    /// Highest level within the next `frames`.
    pub(super) fn soon(&self, frames: i32) -> f32 {
        let of = |one: &One| {
            let [from, to] = [one.at, one.at + frames].map(|at| (at.max(0) as usize / COARSE).min(one.x.len()));
            one.x[from..to].iter().fold(0.0f32, |top, x| top.max(x.abs())) * one.loud[0].max(one.loud[1])
        };
        self.all.iter().flatten().map(of).fold(0.0, f32::max)
    }

    /// Adds them to `block`, multiplied by `by`.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], by: f32) {
        for slot in &mut self.all {
            let Some(one) = slot else { continue };
            for (to, at) in block.iter_mut().zip(one.at..).filter(|(_, at)| *at >= 0) {
                let x = by * one.at(at);
                *to = [to[0] + x * one.loud[0], to[1] + x * one.loud[1]];
            }
            one.at += block.len() as i32;
            if one.at > (one.x.len() * COARSE) as i32 {
                *slot = None;
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::felt;
    use super::*;

    pub(crate) fn top(of: &[f32]) -> f32 {
        of.iter().copied().fold(f32::MIN, f32::max)
    }

    /// The signal of a sound at this level, after 50 ms of silence.
    pub(crate) fn played(x: Vec<f32>, loud: f32) -> Vec<f32> {
        let mut player = Player::<2>::new();
        assert!(player.plays(x.into(), 2400, [loud; 2]) && player.soon(2400) == 0.0 && player.soon(4800) > 0.0);
        let mut all = vec![[0.0; 2]; 14_400];
        all.chunks_mut(240).for_each(|block| player.add(block, 1.0));
        assert!(player.soon(4800) == 0.0 && all.iter().all(|x| x[0] == x[1]));
        all.iter().map(|x| x[0]).collect()
    }

    const METAL: Thing = Thing { modes: [[205.0, 4.0, 1.0], [285.0, 6.0, 0.8]], soft: 0.0004 };
    const BODY: Thing = Thing { modes: [[72.0, 1.2, 1.0], [118.0, 1.5, 0.5]], soft: 0.011 };

    /// Each part of a contact is felt as one, at its own strength, and there is silence after the last one.
    #[test]
    fn a_contact_has_the_rhythm_of_its_sound() {
        let mut levels = [0.02f32; 80];
        // 1.33 ms each: a weak part, and a strong one 40 ms later.
        for (i, level) in levels.iter_mut().enumerate() {
            let after = |at: usize| if i < at { 0.0 } else { (-((i - at) as f32) * 1.333 / 8.0).exp() };
            *level += 0.4 * after(10) + after(40);
        }
        let db = felt::levels(&played(struck(&levels, 0.001_333, &METAL), 0.5), 3);
        let [first, between, second, later] = [(60, 72), (92, 100), (102, 114), (150, 250)].map(|(a, b)| top(&db[a..b]));
        println!("{first:.1} dB, {between:.1}, {second:.1}, {later:.1}");
        assert!(second > 31.0 && (4.0..12.0).contains(&(second - first)) && between < first - 10.0 && later < 5.0);
        assert!(struck(&[0.0; 20], 0.001_333, &METAL).is_empty());
    }

    /// A body is felt as a low, round pulse, metal as a crisp one.
    #[test]
    fn what_is_struck_is_soft_or_hard() {
        let of = |thing: &Thing| {
            let x = played(struck(&[0.0, 1.0, 0.4, 0.1], 0.001_333, thing), 0.5);
            let (all, crisp) = (felt::levels(&x, 3), felt::crisp(&x, 3));
            [top(&all), top(&crisp), all.iter().filter(|db| **db > 25.0).count() as f32]
        };
        let [metal, body] = [of(&METAL), of(&BODY)];
        println!("metal {metal:?}, body {body:?}");
        assert!(metal[1] > metal[0] - 2.5 && body[1] < body[0] - 5.0 && metal[2] < 30.0 && body[2] < 60.0);
    }

    /// The share of a signal above the range that the hands feel (450 Hz).
    pub(crate) fn heard_only(x: &[f32]) -> f32 {
        let mut high = x.to_vec();
        let share = 1.0 - (-TAU * 450.0 / RATE).exp();
        for _ in 0..4 {
            let mut low = 0.0;
            high.iter_mut().for_each(|x| { low += (*x - low) * share; *x -= low; });
        }
        high.iter().map(|x| x * x).sum::<f32>() / x.iter().map(|x| x * x).sum::<f32>()
    }

    /// Three tones at once become nearly as strong as one tone that fills the range, without a buzz.
    #[test]
    fn a_dense_sound_is_strong_and_clean() {
        let tones = |t: f32| [131.0f32, 187.0, 263.0].iter().map(|hz| (TAU * hz * t).sin()).sum::<f32>() * (-t / 0.05).exp();
        let mut x: Vec<f32> = (0..2048).map(|i| tones(i as f32 / FINE)).collect();
        dense(&mut x);
        let rms = (x[60..1900].iter().map(|x| x * x).sum::<f32>() / 1840.0).sqrt();
        println!("rms {rms:.3}, {:.3} % above 450 Hz", 100.0 * heard_only(&x));
        assert!(rms > 0.56 && x.iter().all(|x| x.abs() <= 1.0001));
        assert!(heard_only(&played(x, 0.95)) < 0.005);
    }
}
