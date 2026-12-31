//! The canopy of a parachute as it catches the air, detected by src/chute.rs from the deceleration of the player. The
//! title has only the fluttering of the cloth for it.
//!
//! The lines tighten one after the other (three clicks), and the harness stops the fall: pushes of the shell towards the
//! player (push.rs) that become weaker for as long as the deceleration lasts, about a third of a second. At the end the
//! body swings back.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use super::grain::{Grains, HIGHEST, bends};
use super::rain::RATE;
use super::push::{Push, Pushes};
use super::LOUDER;

/// The lines: delay (s), frequency (Hz) and level of each click.
const LINES: [(f32, f32, f32); 3] = [(0.0, 214.0, 0.62), (0.013, 192.0, 0.50), (0.028, 172.0, 0.42)];
/// The harness: peak of each push after the first click (s), and its level (negative: forwards).
const PULLS: [(f32, Push, f32); 7] = [
    (0.034, Push::Heavy, 1.0), (0.095, Push::Heavy, 0.88), (0.158, Push::Sharp, 0.86), (0.224, Push::Sharp, 0.66), (0.294, Push::Sharp, 0.48), (0.368, Push::Sharp, 0.32),
    (0.490, Push::Sharp, -0.30),
];
/// Another canopy cannot fill within this time (s).
const ONCE: f32 = 2.0;

/// Set by the script when the canopy fills.
static FILLS: AtomicBool = AtomicBool::new(false);

pub(crate) fn fills() {
    FILLS.store(true, Relaxed);
}

/// Used on the audio thread.
pub(super) struct Canopy {
    pushes: Pushes,
    grains: Grains,
    /// Time since the last one (s).
    since: f32,
    came: u32,
}

impl Canopy {
    pub(super) fn new(seed: u64) -> Self {
        FILLS.store(false, Relaxed);
        Self { pushes: Pushes::new(), grains: Grains::new(seed), since: ONCE, came: 0 }
    }

    /// Called before each block of `frames` samples. `share`: strength as configured, 0: off.
    pub(super) fn turn(&mut self, frames: usize, share: f32) {
        self.since += frames as f32 / RATE;
        if !FILLS.swap(false, Relaxed) || share <= 0.0 || self.since < ONCE {
            return;
        }
        (self.since, self.came) = (0.0, self.came + 1);
        for (after, hz, loud) in LINES {
            let hz = hz * self.grains.unlike(0.05);
            self.grains.click(after, hz, loud * share, 0.0, true);
        }
        PULLS.iter().for_each(|&(peak, push, loud)| self.pushes.put(push, (peak * RATE) as i32, [loud * share; 2]));
    }

    /// Adds the effect to a part of the block. Returns its level in the near future (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        blend(&mut self.pushes, &mut self.grains, to)
    }

    /// Summary for the log since the last call.
    pub(super) fn told(&mut self) -> Option<String> {
        let came = std::mem::take(&mut self.came);
        (came > 0).then(|| format!("parachute: the canopy filled {came}x"))
    }
}

/// Adds pushes and grains, which form one effect, to a part of a block at the level of the title's mix. Their sum stays
/// within the range of the actuators. Returns its level in the near future (order.rs).
pub(super) fn blend(pushes: &mut Pushes, grains: &mut Grains, to: &mut [[f32; 2]]) -> f32 {
    const PART: usize = 128;
    let loud = pushes.loudest().max(grains.soon(super::order::AHEAD));
    for piece in to.chunks_mut(PART) {
        let mut own = [[0.0f32; 2]; PART];
        pushes.add(&mut own[..piece.len()], 1.0);
        grains.add(&mut own[..piece.len()], 1.0);
        piece.iter_mut().zip(own).for_each(|(to, x)| *to = [0, 1].map(|hand| to[hand] + bends(x[hand]) / LOUDER));
    }
    loud.min(HIGHEST) / LOUDER
}

#[cfg(test)]
mod tests {
    use super::super::push::tests::{played, side, ways};
    use super::*;

    #[test]
    fn the_harness_pulls_and_lets_go() {
        let _one = super::super::tests::one();
        let mut canopy = Canopy::new(3);
        let mut fill = |share: f32| {
            let mut all = vec![[0.0f32; 2]; 48_000];
            fills();
            for block in all.chunks_mut(480) {
                canopy.turn(block.len(), share);
                canopy.add(block);
            }
            let all: Vec<[f32; 2]> = all.into_iter().map(|x| x.map(|x| x * LOUDER)).collect();
            assert!(all.iter().flatten().all(|x| x.abs() < 1.0));
            played(&side(&all, 0))
        };
        let is = fill(1.0);
        let top = |from: usize, to: usize| ways(&is[48 * from..48 * to]);
        println!("{:.1?} m/s², then {:.1?}, {:.1?}, and back {:.1?}", top(0, 60), top(140, 200), top(270, 400), top(470, 540));
        assert!(top(0, 60)[0] > 7.0 && (4.5..8.0).contains(&top(140, 200)[0]) && (1.8..5.0).contains(&top(270, 400)[0]));
        assert!(top(470, 540)[1] > 1.5 && top(620, 1000)[0] < 0.3);
        // Not twice within two seconds, and nothing if it is switched off.
        assert_eq!(ways(&fill(1.0)), [0.0; 2]);
        assert_eq!([ways(&fill(0.0)), ways(&fill(0.0))], [[0.0; 2]; 2]);
    }
}
