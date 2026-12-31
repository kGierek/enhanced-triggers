//! Bangs of the vehicle's exhaust, when the accelerator is released at high revs or the gear changes: the title's own sounds
//! (exhaust.rs). Where these cannot be analysed, a bang is one short, dry click with a weak low-frequency pulse, centred
//! between the hands. The first one in a row is the strongest, and some are followed by weak afterburning. The time and
//! the intensity of each are taken from the title's sounds for the controller (heard.rs).

use super::LOUDER;
use super::exhaust::{self, Exhaust};
use super::grain::{Grains, Shape::*};
use super::heard::Begun;
use super::rain::{RATE, mix};

/// The title's sound bank for the exhaust. Most of its sounds are not bangs but the hiss of loose ground, far below the
/// first of these levels; the second is their maximum (measured).
pub(super) const BANGS: u32 = 31;
const LOUD: [f32; 2] = [0.10, 0.95];
/// Some sounds start silently: frames within which a sound has to reach the level of a bang to count as one.
const COMES: usize = 6240;
/// Time (s) for which the sound of a bang is waited for before it is generated instead.
const WAITS: f32 = 0.10;
/// Levels of the click and of the low-frequency pulse, for a faint bang and for the hardest (1 = full scale). A gunshot
/// is stronger.
const CRACKS: [f32; 2] = [0.45, 1.00];
const WEIGHS: [f32; 2] = [0.17, 0.62];
/// Time after a bang within which further sounds belong to it (s); and the time within which the next bang counts as
/// one in a row (s).
const ONE: f32 = 0.032;
const ROW: f32 = 0.6;

/// Strength of the bangs as configured, 1 at 100%.
#[derive(Clone, Copy, Debug)]
pub(super) struct Strong {
    pub bangs: f32,
    /// The same bangs as they sound.
    pub exhaust: f32,
}

pub(super) struct Engine {
    exhaust: Exhaust,
    grains: Grains,
    /// The latest sounds that may be a bang, each with the number of frames left to become one.
    heard: [Option<(Begun, usize)>; 8],
    /// Time since the last bang (s), and its intensity (0 to 1).
    ago: f32,
    hard: f32,
    /// For the log, since the last summary: number of bangs, and level of the strongest.
    told: (u32, f32),
}

impl Engine {
    pub(super) fn new(seed: u64) -> Self {
        Self { exhaust: Exhaust::new(seed.rotate_left(17)), grains: Grains::new(seed), heard: [None; 8], ago: 9.0, hard: 0.0, told: (0, 0.0) }
    }

    /// A sound of [`BANGS`] has begun.
    pub(super) fn hears(&mut self, sound: Begun) {
        self.heard.rotate_right(1);
        self.heard[0] = Some((sound, COMES));
    }

    /// Called before each block of `frames`, before [`Engine::turn`]: renders the sounds of the exhaust. `from`: its first frame in the title's
    /// mix; `strong`: configured strength.
    pub(super) fn listens(&mut self, from: u64, frames: usize, strong: f32) {
        self.exhaust.hears(from, frames, strong);
    }

    /// Called before each block of `frames`.
    pub(super) fn turn(&mut self, frames: usize, strong: Strong) {
        let mut top = 0.0f32;
        for slot in &mut self.heard {
            if let Some((sound, left)) = *slot {
                if self.exhaust.has(&sound) {
                    *slot = None;
                    continue;
                }
                let [l, r] = sound.loud();
                let bang = l.max(r) >= LOUD[0];
                if bang && exhaust::listens() && sound.ago() < WAITS {
                    continue;
                }
                top = if bang { top.max(l).max(r) } else { top };
                *slot = (!bang && left > frames).then(|| (sound, left - frames));
            }
        }
        if top > 0.0 {
            let hard = ((top - LOUD[0]) / (LOUD[1] - LOUD[0])).clamp(0.0, 1.0).powf(0.6);
            // Further sounds belong to the same bang, unless one is much louder than the bang rendered.
            if self.ago > ONE || hard > self.hard + 0.35 {
                self.bangs(hard, strong.bangs);
            }
        }
        self.ago += frames as f32 / RATE;
    }

    fn bangs(&mut self, hard: f32, strong: f32) {
        let g = &mut self.grains;
        // Bangs within a tenth of a second add up: without this reduction, a row at the rev limiter is stronger than a
        // light crash.
        let part = if self.ago < ROW { mix([0.42, 0.72], g.dice.roll()) } else { 1.0 };
        let all = part * g.unlike(0.10) * strong;
        let [loud, heavy] = [CRACKS, WEIGHS].map(|of| mix(of, hard) * all);
        (self.ago, self.hard) = (0.0, hard);
        if !(loud > 0.0) {
            return;
        }
        (self.told.0, self.told.1) = (self.told.0 + 1, self.told.1.max(loud));
        // The exhaust is behind the player: roughly centred, with a random offset.
        let side = 0.6 * (g.dice.roll() - 0.5);
        let [a, b, c, d] = [0.17, 0.12, 0.25, 0.30].map(|by| g.unlike(by));
        g.strike(0.0, (190.0 * a, Crisp, loud.min(1.0)), (mix([76.0, 63.0], hard) * b, Thud, c * heavy), 0.0035 * d, side);
        // Some bangs are double, and occasionally the second one is almost as strong.
        if g.dice.roll() < 0.30 + 0.45 * hard {
            let (after, by) = (mix([0.020, 0.044], g.dice.roll()), mix([0.30, 0.85], g.dice.roll().powi(2)));
            let [hz, low] = [204.0, 74.0].map(|hz| hz * g.unlike(0.14));
            g.strike(after, (hz, Crisp, by * loud.min(1.0)), (low, Thud, 0.7 * by * heavy), 0.003, -side);
        }
        // Afterburning in the exhaust pipe.
        for _ in 0..(3.2 * g.dice.roll()) as usize {
            let (after, hz, by) = (mix([0.050, 0.110], g.dice.roll()), mix([128.0, 196.0], g.dice.roll()), mix([0.22, 0.50], g.dice.roll()));
            let aside = 2.0 * g.dice.roll() - 1.0;
            g.touch(after, hz, Crisp, by * loud.min(1.0), aside);
        }
    }

    /// Resets the state when the player is no longer in a vehicle. Pulses that are already scheduled play to their end.
    pub(super) fn rests(&mut self) {
        (self.heard, self.ago) = ([None; 8], 9.0);
    }

    /// Adds the effect to `block`, at the level of the title's mix (see grain.rs).
    pub(super) fn add(&mut self, block: &mut [[f32; 2]]) {
        self.grains.blend(block);
        self.exhaust.add(block);
    }

    /// Expected level within the next `frames`, at the actuators.
    pub(super) fn soon(&self, frames: i32) -> f32 {
        self.grains.soon(frames).max(self.exhaust.level() * LOUDER).min(1.0)
    }

    /// Summary for the log since the last call; None: no events.
    pub(super) fn told(&mut self) -> Option<String> {
        let ((bangs, most), heard) = (std::mem::take(&mut self.told), self.exhaust.told());
        (bangs + heard > 0).then(|| format!("generated {bangs} bangs of the exhaust, {most:.2} at most, and {heard} as they sound"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::grain::{HIGHEST, tests::{between, force}};
    use super::super::heard::{self, Reader, What};
    use super::super::kinds::Kind;
    use super::*;

    const ALL: Strong = Strong { bangs: 1.0, exhaust: 0.0 };

    /// `seconds` of output at the actuators. `sounds`: source, time (s) and level of the title's sounds; further
    /// entries of the same source continue its sound.
    fn made(engine: &mut Engine, seconds: f32, sounds: &[(u16, f32, f32)]) -> Vec<[f32; 2]> {
        static AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(9_000_000);
        let (mut reader, begins) = (Reader::new(), AT.fetch_add(10_000_000, std::sync::atomic::Ordering::Relaxed));
        let mut all = vec![[0.0; 2]; (seconds * RATE) as usize];
        for (i, block) in all.chunks_mut(480).enumerate() {
            for &(id, _, loud) in sounds.iter().filter(|s| ((s.1 * 100.0).round() as usize) == i) {
                // The first entry is frame 0 of the sound in the title's mixer, a further one is frame 1.
                let first = sounds.iter().find(|s| s.0 == id).unwrap().1;
                let frame = if i == (first * 100.0).round() as usize { 0 } else { 1 };
                heard::plays(2000 + id, What::Bank(BANGS), 7, [loud; 2], begins + u64::from(id) * 1_000_000 + 256 * frame, || (Kind::Road, 180.0));
            }
            reader.by_ref().for_each(|sound| engine.hears(sound));
            engine.turn(block.len(), ALL);
            engine.add(block);
        }
        all.iter().map(|x| x.map(|x| x * LOUDER)).collect()
    }

    fn top(of: &[[f32; 2]]) -> f32 {
        of.iter().flatten().fold(0.0, |t, x| t.max(x.abs()))
    }

    #[test]
    fn a_bang_is_one_short_crack_and_a_hiss_is_nothing() {
        let _one = super::super::tests::one();
        for seed in 0..12 {
            let all = made(&mut Engine::new(2 * seed + 1), 0.5, &[(1, 0.1, 0.9)]);
            let hull: Vec<f32> = all.chunks(48).map(top).collect();
            // At least about the force of a pistol shot of the title, but never that of a crash.
            assert!((0.8..2.4).contains(&force(&all, 0).max(force(&all, 1))), "{}", force(&all, 0));
            // Starts at once and ends within 85 ms, apart from the afterburning.
            assert!(hull[..100].iter().all(|x| *x == 0.0) && hull[100..106].iter().any(|x| *x > 0.6) && hull[186..].iter().all(|x| *x < 0.55) && hull[240..].iter().all(|x| *x == 0.0), "{hull:?}");
        }
        assert_eq!(top(&made(&mut Engine::new(1), 0.6, &[(1, 0.1, 0.003), (1, 0.2, 0.043)])), 0.0);
        let faint = force(&made(&mut Engine::new(1), 0.4, &[(1, 0.1, 0.11)]), 0);
        assert!((0.25..0.70).contains(&faint), "{faint}");
    }

    /// A measured sequence: twelve sounds within 0.6 s.
    #[test]
    fn a_row_of_them_is_as_the_title_has_it() {
        let _one = super::super::tests::one();
        let row = [(1, 0.10, 0.81), (2, 0.10, 0.34), (3, 0.15, 0.44), (4, 0.23, 0.13), (5, 0.24, 0.26), (6, 0.24, 0.54), (7, 0.48, 0.37), (8, 0.48, 0.22), (9, 0.48, 0.63), (10, 0.59, 0.55), (11, 0.59, 0.35), (12, 0.67, 0.13)];
        for seed in 0..12 {
            let mut engine = Engine::new(2 * seed + 1);
            let all = made(&mut engine, 1.0, &row);
            let of = |from: usize, to: usize| top(&all[from * 48..to * 48]);
            let each = [of(100, 140), of(150, 190), of(230, 290), of(480, 540), of(590, 640), of(670, 720)];
            assert!(each.iter().all(|x| (0.20..=HIGHEST).contains(x)) && each[1..].iter().all(|x| *x < 1.15 * each[0]), "{each:?}");
            // Six groups, and an additional bang where a loud sound follows a faint one after 10 ms.
            assert!(engine.told().is_some_and(|t| t.contains(" 7 bangs")) && engine.told().is_none());
        }
    }

    #[test]
    fn one_that_begins_with_nothing_comes_as_it_is_loud() {
        let _one = super::super::tests::one();
        let when = |sounds: &[(u16, f32, f32)]| made(&mut Engine::new(5), 0.6, sounds).chunks(48).position(|c| top(c) > 0.05);
        assert!(when(&[(1, 0.10, 0.001), (1, 0.18, 0.37)]).is_some_and(|ms| (180..184).contains(&ms)));
        assert_eq!(when(&[(1, 0.10, 0.001), (1, 0.30, 0.37)]), None, "that late it is something else");
    }

    #[test]
    fn the_energy_lies_in_the_effective_range_and_no_two_bangs_are_alike() {
        let _one = super::super::tests::one();
        let all: Vec<_> = (0..24).map(|s| made(&mut Engine::new(2 * s + 1), 0.3, &[(1, 0.1, 0.9)])).collect();
        let one: Vec<f32> = all.iter().flatten().map(|x| x[0]).collect();
        let [low, high] = [between(&one, 5, 60), between(&one, 320, 800)];
        assert!(low < 0.32 && high < 0.06, "{low} under 60 Hz, {high} over 320");
        let strong = |of: &[[f32; 2]]| of.iter().flatten().map(|x| x * x).sum::<f32>().sqrt();
        let like = |a: &[[f32; 2]], b: &[[f32; 2]]| (a.iter().zip(b).map(|(a, b)| a[0] * b[0] + a[1] * b[1]).sum::<f32>() / strong(a) / strong(b)).abs();
        let alike: Vec<f32> = all.windows(2).map(|w| like(&w[0], &w[1])).collect();
        assert!(alike.iter().sum::<f32>() < 0.90 * alike.len() as f32, "{alike:?}");
        // Strength 0, and three times the strength at 100%.
        let mut engine = Engine::new(3);
        engine.bangs(1.0, 0.0);
        assert!(engine.grains.rests() && engine.told().is_none() && engine.soon(4800) == 0.0);
        engine.rests();
        engine.bangs(1.0, 3.0);
        assert!((0.9..=1.0).contains(&engine.soon(4800)));
    }
}
