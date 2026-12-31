//! A swipe on the touchpad (swipe.rs), as soon as it is recognized: a short rustle that runs in the direction of the finger, from one
//! hand to the other, and a click in the hand where it ends. Up and down it is in both hands, and its pitch rises or falls. A swipe that
//! was too short is not felt, so the hands tell whether it counted.

use std::sync::atomic::{AtomicU32, Ordering::*};

use super::LOUDER;
use super::grain::{Grains, Shape::Crisp};
use super::hiss::{Hiss, Swell};
use crate::swipe::Dir;

/// Number of swipes so far, and the direction of the last one in the lowest two bits. Written by the thread that reads the controller.
static SWIPES: AtomicU32 = AtomicU32::new(0);

/// A swipe that presses something has been recognized.
pub(crate) fn swiped(dir: Dir) {
    let n = (SWIPES.load(Relaxed) >> 2).wrapping_add(1);
    SWIPES.store(n << 2 | dir as u32, Release);
}

/// Duration of a rustle, start of the second one, and of the click (s).
const LONG: f32 = 0.062;
const SECOND: f32 = 0.034;
const CLICK: f32 = 0.082;
/// Frequencies of the rustle where it begins and where it ends (Hz): to a side, and up; down it is the other way round.
const ASIDE: [f32; 2] = [185.0, 225.0];
const UP: [f32; 2] = [140.0, 250.0];
/// Levels of the two rustles and the click, as shares of the actuators' range; and the level in the other hand.
const LEVELS: [f32; 3] = [0.21, 0.42, 0.62];
const OTHER: f32 = 0.12;
/// Frequencies of the click: its edge and its body (Hz), the level of the body, and its delay (s).
const EDGE: [f32; 2] = [190.0, 118.0];
const BODY: (f32, f32) = (0.42, 0.003);

pub(super) struct Swiped {
    hiss: Hiss,
    grains: Grains,
    read: u32,
}

impl Swiped {
    pub(super) fn new(seed: u64) -> Self {
        Self { hiss: Hiss::new(seed, 0.75), grains: Grains::new(seed ^ 0x51DE), read: SWIPES.load(Acquire) }
    }

    /// Called before each block. `share`: strength as configured; 0: not felt.
    pub(super) fn turn(&mut self, share: f32) {
        let now = SWIPES.load(Acquire);
        if std::mem::replace(&mut self.read, now) == now || !(share > 0.0) {
            return;
        }
        let dir = Dir::ALL[(now & 3) as usize];
        // The level in both hands for the beginning and for the end.
        let (from, to, hz) = match dir {
            Dir::Left => ([OTHER, 1.0], [1.0, OTHER], ASIDE),
            Dir::Right => ([1.0, OTHER], [OTHER, 1.0], ASIDE),
            Dir::Up => ([0.8; 2], [0.8; 2], UP),
            Dir::Down => ([0.8; 2], [0.8; 2], [UP[1], UP[0]]),
        };
        let middle = (hz[0] * hz[1]).sqrt();
        let [first, second, click] = LEVELS.map(|l| l * share);
        self.hiss.swell(Swell { after: 0.0, long: LONG, rises: 0.4, hz: [hz[0], middle], loud: from.map(|h| h * first) });
        self.hiss.swell(Swell { after: SECOND, long: LONG, rises: 0.6, hz: [middle, hz[1]], loud: to.map(|h| h * second) });
        let (side, click) = match dir {
            Dir::Left => (-1.0, click),
            Dir::Right => (1.0, click),
            _ => (0.0, 0.8 * click),
        };
        // The click has the pitch of the end.
        let pitch = if hz == ASIDE { 1.0 } else { hz[1] / middle };
        self.grains.strike(CLICK, (EDGE[0] * pitch, Crisp, click), (EDGE[1] * pitch, Crisp, click * BODY.0), BODY.1, side);
    }

    /// Adds it to a block; returns its level in the near future (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.hiss.add(to, 1.0 / LOUDER);
        self.grains.add(to, 1.0 / LOUDER);
        self.hiss.soon(super::order::AHEAD).max(self.grains.soon(super::order::AHEAD)) / LOUDER
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt;
    use super::*;

    /// The signal of each hand for a swipe.
    fn out(dir: Dir, share: f32) -> [Vec<f32>; 2] {
        let mut s = Swiped::new(9);
        swiped(dir);
        let mut all: [Vec<f32>; 2] = Default::default();
        for _ in 0..60 {
            s.turn(share);
            let mut block = [[0.0; 2]; 256];
            s.add(&mut block);
            all.iter_mut().enumerate().for_each(|(hand, all)| all.extend(block.iter().map(|x| x[hand] * LOUDER)));
        }
        all
    }

    /// Time (ms) of the centre of the energy above a level, in one hand.
    fn middle(of: &[f32], from: usize, to: usize) -> f32 {
        let part = &of[from * 48..to * 48];
        let all: f32 = part.iter().map(|x| x * x).sum();
        part.iter().enumerate().map(|(i, x)| i as f32 / 48.0 * x * x).sum::<f32>() / all + from as f32
    }

    #[test]
    fn it_runs_from_hand_to_hand_and_ends_with_a_click() {
        for (dir, first, last) in [(Dir::Right, 0, 1), (Dir::Left, 1, 0)] {
            let all = out(dir, 1.0);
            let felt: [Vec<f32>; 2] = std::array::from_fn(|h| felt::levels(&all[h], 10));
            let best = |of: &[f32], from: usize, to: usize| of[from..to].iter().copied().fold(f32::MIN, f32::max);
            let (rustle, arrives, click) = (best(&felt[first], 0, 60), best(&felt[last], 40, 80), felt::over(&all[last]));
            println!("{dir:?}: {rustle:.1} dB, then {arrives:.1} dB, and a click of {click:.1} dB; the hand where it begins has {:.1} dB then", best(&felt[first], 90, 130));
            assert!((21.0..29.0).contains(&rustle) && (22.0..31.0).contains(&arrives) && (33.0..38.0).contains(&click));
            // It is felt later in the hand towards which the finger moves, and the click is only there.
            assert!(middle(&all[last], 0, 75) > middle(&all[first], 0, 75) + 15.0);
            assert!(best(&felt[first], 95, 130) < click - 10.0);
            // It is over soon.
            assert!(all.iter().all(|of| of[180 * 48..].iter().all(|x| x.abs() < 0.003)));
        }
    }

    #[test]
    fn up_and_down_are_in_both_hands_with_another_pitch_at_the_end() {
        let turns = |of: &[f32], from: usize, to: usize| of[from * 48..to * 48].windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
        let (up, down) = (out(Dir::Up, 1.0), out(Dir::Down, 1.0));
        for all in [&up, &down] {
            let [left, right] = [0, 1].map(|h| felt::over(&all[h]));
            assert!((left - right).abs() < 2.0 && (31.0..38.0).contains(&left), "{left} {right}");
        }
        assert!(turns(&up[0], 85, 97) > turns(&down[0], 85, 97), "{} {}", turns(&up[0], 85, 97), turns(&down[0], 85, 97));
    }

    #[test]
    fn it_is_felt_once_and_not_at_all_without_strength() {
        assert!(out(Dir::Up, 0.0).iter().flatten().all(|x| *x == 0.0));
        let mut s = Swiped::new(3);
        let mut block = [[0.0; 2]; 256];
        s.turn(1.0);
        s.add(&mut block);
        assert!(block.iter().all(|x| *x == [0.0; 2]), "an earlier swipe does not count");
    }
}
