//! A misfire of a damaged engine (src/ride.rs), in time with its pulse on R2. For a moment the engine does not drive the
//! vehicle, which jerks the shell forwards; then it catches again, a jolt backwards with a crack of the exhaust. The more
//! damaged the engine, the stronger, and the more often it takes two attempts.
//!
//! All of it consists of one-sided pushes (push.rs) in both hands. The two jerks of a misfire are opposite, and far enough
//! apart to be felt as two ([`APART`]).

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use super::rain::{Dice, RATE, mix};
use super::push::{Push, Pushes};
use super::LOUDER;

/// Levels as a share of the range of the actuators at 100%, with the least and with the most damage: the jerk forwards (29
/// and 32 dB above the perception threshold); the jolt backwards, and the crack in it (together 31 and 34.5 dB).
const CUTS: [f32; 2] = [0.125, 0.170];
const CATCHES: [f32; 2] = [0.155, 0.220];
const CRACKS: [f32; 2] = [0.050, 0.110];
/// Time between the two (s), and its random variation.
const APART: (f32, f32) = (0.092, 0.22);
/// Probability of a second attempt with the least and with the most damage; the time after which it follows the first one
/// (s), its random variation; and its level.
const AGAIN: ([f32; 2], f32, f32, f32) = ([0.15, 0.65], 0.150, 0.20, 0.62);
/// Random variation of all levels.
const UNEVEN: f32 = 0.08;

/// The latest misfire: a counter, and in the low byte the damage (0 to 255).
static BEGUN: AtomicU32 = AtomicU32::new(0);

pub(crate) fn wanted() -> bool {
    super::plays() && super::is_new() && crate::settings::haptics_cough() > 0.0
}

/// Called at the moment of a misfire. `worse`: the damage of the engine, from 0 (it only just misfires) to 1. Returns after how
/// much time (ms) the pulse on R2 has to begin, so that both are felt at the same moment; 0 if there is nothing in the
/// grips.
pub(crate) fn begins(worse: f32) -> u64 {
    if !wanted() {
        return 0;
    }
    let damage = (255.0 * worse.clamp(0.0, 1.0)) as u32;
    BEGUN.store((BEGUN.load(Relaxed) & !0xFF).wrapping_add(0x100) | damage, Relaxed);
    let peaks = super::latency::output_ms() + 1000.0 * Push::Sharp.lead() as f32 / RATE;
    (peaks - crate::paddle::TRIGGER_MS).max(0.0) as u64
}

pub(super) struct Cough {
    pushes: Pushes,
    dice: Dice,
    last: u32,
    /// Number of misfires, for the log.
    told: u32,
}

impl Cough {
    pub(super) fn new(seed: u64) -> Self {
        Self { pushes: Pushes::new(), dice: Dice(seed | 1), last: BEGUN.load(Relaxed), told: 0 }
    }

    /// Called before each block. `strong`: strength as configured, 1 at 100%; 0: nothing begins.
    pub(super) fn turn(&mut self, strong: f32) {
        let begun = BEGUN.load(Relaxed);
        if begun == self.last {
            return;
        }
        self.last = begun;
        if strong > 0.0 {
            self.jerks((begun & 0xFF) as f32 / 255.0, strong);
        }
    }

    fn jerks(&mut self, worse: f32, strong: f32) {
        let dice = &mut self.dice;
        let mut unlike = |by: f32| 1.0 + by * (2.0 * dice.roll() - 1.0);
        let mut after = Push::Sharp.lead();
        let frames = |seconds: f32| (seconds * RATE) as i32;
        let twice = unlike(1.0) < 2.0 * mix(AGAIN.0, worse);
        for share in [1.0, AGAIN.3].into_iter().take(1 + usize::from(twice)) {
            let [cut, catches, crack] = [CUTS, CATCHES, CRACKS].map(|of| mix(of, worse) * share * strong * unlike(UNEVEN));
            self.pushes.put(Push::Sharp, after, [-cut; 2]);
            let then = after + frames(APART.0 * unlike(APART.1));
            self.pushes.put(Push::First, then, [catches; 2]);
            self.pushes.put(Push::Crack, then, [crack; 2]);
            after = then + frames(AGAIN.1 * unlike(AGAIN.2));
        }
        self.told += 1;
    }

    /// Expected level, in the title's mix.
    pub(super) fn soon(&self) -> f32 {
        self.pushes.loudest() / LOUDER
    }

    /// Adds the pushes to `block`, at the level of the title's mix.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]]) {
        self.pushes.add(block, 1.0 / LOUDER);
    }

    /// Summary for the log since the last call; None: no events.
    pub(super) fn told(&mut self) -> Option<String> {
        Some(std::mem::take(&mut self.told)).filter(|n| *n > 0).map(|n| format!("{n} misfires"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt::over;
    use super::*;

    /// One misfire, with half a second after it.
    fn one(seed: u64, worse: f32, strong: f32) -> Vec<f32> {
        let mut cough = Cough::new(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        cough.jerks(worse, strong);
        let mut all = Vec::new();
        for _ in 0..60 {
            let mut block = [[0.0; 2]; 480];
            cough.add(&mut block);
            assert!(block.iter().all(|x| x[0] == x[1]), "both hands");
            all.extend(block.map(|x| x[0] * LOUDER));
        }
        assert!(cough.pushes.rests());
        all
    }

    /// The largest value in each direction within `ms`.
    fn peaks(of: &[f32], ms: std::ops::Range<usize>) -> [f32; 2] {
        of[ms.start * 48..ms.end * 48].iter().fold([0.0f32; 2], |[f, b], x| [f.min(*x), b.max(*x)])
    }

    #[test]
    fn forwards_then_backwards() {
        for seed in 1..40 {
            let all = one(seed, 0.5, 1.0);
            // The first jerk: `Sharp` turned round, whose strongest part points forwards. It is over before the engine catches.
            let first = &all[..60 * 48];
            let at = first.iter().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).unwrap().0 / 48;
            assert!((5..35).contains(&at), "{seed}: {at}");
            let [cut, caught] = [over(first), over(&all[70 * 48..190 * 48])];
            assert!((29.0..32.5).contains(&cut) && (31.0..35.0).contains(&caught) && caught > cut + 0.5, "{seed}: {cut} {caught}");
        }
    }

    #[test]
    fn the_worse_the_engine_the_stronger_and_the_more_attempts() {
        let twice = |worse: f32| (1..400).filter(|&seed| peaks(&one(seed, worse, 1.0), 230..500)[1] > 0.03).count();
        let [best, worst] = [twice(0.0), twice(1.0)];
        assert!((35..90).contains(&best) && (220..300).contains(&worst), "{best} {worst}");
        let level = |worse: f32| (1..40).map(|seed| over(&one(seed, worse, 1.0)[..200 * 48])).sum::<f32>() / 39.0;
        assert!(level(1.0) > level(0.0) + 2.0);
        assert!(one(3, 1.0, 0.0).iter().all(|x| *x == 0.0));
        // At 300%, within the range of the actuators.
        assert!((1..100).all(|seed| one(seed, 1.0, 3.0).iter().all(|x| x.abs() < 1.0)));
    }

    #[test]
    fn a_misfire_is_rendered_once() {
        let _one = super::super::tests::one();
        let mut cough = Cough::new(5);
        cough.turn(1.0);
        assert!(cough.told().is_none(), "none has been reported");
        BEGUN.store((cough.last & !0xFF).wrapping_add(0x180), Relaxed);
        cough.turn(1.0);
        cough.turn(1.0);
        assert_eq!(cough.told().as_deref(), Some("1 misfires"));
        // Switched off: it is not made up for later.
        BEGUN.store((cough.last & !0xFF).wrapping_add(0x100), Relaxed);
        cough.turn(0.0);
        cough.turn(1.0);
        assert!(cough.told().is_none());
    }
}
