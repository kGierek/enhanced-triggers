//! What comes back of a shot from the surroundings: a deep and uneven rumble at the resonance of the shell, which dies away within a third of a
//! second. It follows a single shot, or the last round of a burst.

use std::f32::consts::{PI, TAU};

use super::rain::{Dice, RATE};

/// The rumble: a noise through a resonance (Hz, sharpness).
const HZ: f32 = 55.0;
const SHARP: f32 = 1.6;
/// Time in which it sets in, and the time constant with which it dies away (s). Below the last value it is over.
const COMES: f32 = 0.030;
const DIES: f32 = 0.095;
const OVER: f32 = 0.02;
/// Its highest level (a share of the range of the actuators), as root mean square.
const LOUD: f32 = 0.22;

/// Used on the audio thread.
pub(super) struct Echo {
    dice: Dice,
    /// The resonance: gain, and the shares of the last two values.
    filter: [f32; 3],
    kept: [f32; 2],
    /// Next frame of it (negative: frames until it begins; None: there is none), and its level in each hand.
    at: Option<i32>,
    loud: [f32; 2],
}

impl Echo {
    pub(super) fn new(seed: u64) -> Self {
        let (w, r) = (TAU * HZ / RATE, (-PI * HZ / (SHARP * RATE)).exp());
        // The gain with which a noise from -1 to 1 leaves the resonance with this root mean square.
        let power = (1.0 + r * r) / (3.0 * (1.0 - r * r) * ((1.0 - r * r).powi(2) + (2.0 * r * w.sin()).powi(2)));
        Self { dice: Dice(seed | 1), filter: [LOUD / power.sqrt(), 2.0 * r * w.cos(), -r * r], kept: [0.0; 2], at: None, loud: [0.0; 2] }
    }

    /// Schedules it `after` frames after the start of the next block, in place of the one before.
    pub(super) fn begins(&mut self, after: i32, loud: [f32; 2]) {
        (self.at, self.loud) = (Some(-after), loud);
    }

    pub(super) fn plays(&self) -> bool {
        self.at.is_some()
    }

    fn level(at: i32) -> f32 {
        let t = at.max(0) as f32 / RATE;
        (t / COMES).min(1.0) * (-(t - COMES).max(0.0) / DIES).exp()
    }

    /// Its level now, or if it begins within `frames`.
    pub(super) fn soon(&self, frames: i32) -> f32 {
        self.at.filter(|at| *at > -frames).map_or(0.0, |at| 2.0 * LOUD * self.loud[0].max(self.loud[1]) * Self::level(at.max((COMES * RATE) as i32)))
    }

    /// Adds it to `block`, multiplied by `by`, in the range that everything else in it leaves free.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], by: f32) {
        let Some(mut at) = self.at else { return };
        let [gain, one, two] = self.filter;
        for to in block {
            if at >= 0 {
                let is = gain * (2.0 * self.dice.roll() - 1.0) + one * self.kept[0] + two * self.kept[1];
                self.kept = [is, self.kept[0]];
                let x = is * Self::level(at);
                for (to, loud) in to.iter_mut().zip(self.loud) {
                    let room = (1.0 - (*to / by).abs()).clamp(0.0, 1.0);
                    *to += by * (x * loud).clamp(-room, room);
                }
            }
            at += 1;
        }
        self.at = Some(at).filter(|at| *at < (COMES * RATE) as i32 || Self::level(*at) > OVER);
        if self.at.is_none() {
            self.kept = [0.0; 2];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_rises_and_dies_away() {
        let mut all = vec![[0.0f32; 2]; 48_000];
        let mut echo = Echo::new(5);
        echo.begins(4800, [1.0; 2]);
        all.chunks_mut(240).for_each(|block| echo.add(block, 1.0));
        let level = |from: usize, to: usize| (all[from * 48..to * 48].iter().map(|x| x[1] * x[1]).sum::<f32>() / ((to - from) * 48) as f32).sqrt();
        let [first, then, last] = [(120, 180), (180, 280), (280, 400)].map(|(from, to)| level(from, to));
        println!("{first:.3} {then:.3} {last:.3}");
        assert!((0.5 * LOUD..1.3 * LOUD).contains(&first) && then < first && last < 0.6 * then && last > 0.0);
        assert!(!echo.plays() && level(0, 99) == 0.0 && level(600, 1000) == 0.0);
    }
}
