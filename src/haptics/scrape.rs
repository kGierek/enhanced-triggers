//! The side of the vehicle sliding along an object: a wall, a guard rail, another car. A rough, dry grinding in the
//! hand on that side, for as long as the contact lasts and according to the sliding speed. The title plays a hiss for
//! it on the controller, which is not perceptible in the hands.
//!
//! The effect consists of grains (grain.rs) and never of a tone: mostly 5 to 13 ms each, with varying intervals and
//! frequencies. The roughness changes with the distance covered, and every few metres there is a seam, such as the post
//! of a guard rail or the edge of a door; without this structure the effect is perceived as noise and not as a surface.
//! Metal is high and sharp, stone lower and duller, wood hollow. The level always stays below that of an impact
//! (crash.rs), which comes first at every new contact.

use super::LOUDER;
use super::crash::Met;
use super::grain::{Grains, Shape, Shape::*};
use super::rain::{RATE, mix};

/// Properties of a material: frequency range of its grains (Hz), their shape, the level of the strongest one, the share
/// of low, heavy grains (of 1), and the distance between two seams (m, minimum and maximum).
struct Feel {
    hz: [f32; 2],
    shape: Shape,
    loud: f32,
    low: f32,
    seams: [f32; 2],
}
const METAL: Feel = Feel { hz: [186.0, 262.0], shape: Crisp, loud: 0.165, low: 0.05, seams: [1.6, 4.2] };
const STONE: Feel = Feel { hz: [138.0, 192.0], shape: Crisp, loud: 0.130, low: 0.16, seams: [2.2, 7.0] };
const WOOD: Feel = Feel { hz: [124.0, 172.0], shape: Round, loud: 0.115, low: 0.12, seams: [0.7, 1.9] };

/// Grains per second near standstill and at 25 m/s; and the minimum sliding speed for any effect (m/s).
const MANY: [f32; 2] = [20.0, 45.0];
const CREEPS: f32 = 0.35;
/// The game reports the contact every 20 to 45 ms, and occasionally misses it for a frame: the effect continues for
/// this time without a report (s).
const HOLDS: f32 = 0.050;
/// Time constants of onset and release (s).
const COMES: f32 = 0.012;
const GOES: f32 = 0.022;
/// Minimum time between two seams at any speed (s).
const SEAMS: f32 = 0.075;

pub(super) struct Scrape {
    grains: Grains,
    /// Last report: sliding speed (m/s), pressure relative to its average, side, material; and the time since (s).
    along: f32,
    presses: f32,
    side: f32,
    of: Met,
    since: f32,
    /// Envelope (0 to 1), and time until the next grain (s).
    is: f32,
    due: f32,
    /// Roughness at the previous and at the next interpolation point; and the distance between them: share covered, and
    /// total (m).
    rough: [f32; 2],
    way: [f32; 2],
    /// Distance to the next seam (m), and time since the last one (s).
    seam: f32,
    ago: f32,
    /// For the log: contact time per material (s), and total distance (m).
    told: ([f32; 5], f32),
}

impl Scrape {
    pub(super) fn new(seed: u64) -> Self {
        Self { grains: Grains::new(seed), along: 0.0, presses: 1.0, side: 0.0, of: Met::Unknown, since: 9.0, is: 0.0, due: 0.0, rough: [0.7, 0.4], way: [0.0, 0.8], seam: 1.0, ago: 9.0, told: ([0.0; 5], 0.0) }
    }

    /// Called once per game frame while there is contact, with the sliding speed (m/s).
    pub(super) fn tells(&mut self, along: f32, presses: f32, side: f32, of: Met) {
        if !along.is_finite() || !presses.is_finite() || !side.is_finite() || along < CREEPS {
            return;
        }
        (self.along, self.presses, self.side, self.of, self.since) = (along.min(80.0), presses.clamp(0.3, 3.0), side.clamp(-1.0, 1.0), of, 0.0);
    }

    /// Time since the last contact (s).
    pub(super) fn since(&self) -> f32 {
        self.since
    }

    /// Called before each block of `frames`. `strong`: strength as configured, 1 at 100%.
    pub(super) fn turn(&mut self, frames: usize, strong: f32) {
        let dt = frames as f32 / RATE;
        self.since += dt;
        self.ago += dt;
        let there = if self.since < HOLDS && strong > 0.0 { 1.0 } else { 0.0 };
        self.is += (there - self.is) * (dt / if there > self.is { COMES } else { GOES }).min(1.0);
        if self.is < 0.05 {
            (self.is, self.due) = (0.0, 0.0);
            return;
        }
        let far = self.along * dt;
        (self.told.0[self.of as usize], self.told.1) = (self.told.0[self.of as usize] + dt, self.told.1 + far);
        let (feel, g) = (match self.of { Met::Metal | Met::Thing => METAL, Met::Wood => WOOD, _ => STONE }, &mut self.grains);
        // The roughness depends on the distance covered, not on time.
        self.way[0] += far / self.way[1];
        if self.way[0] >= 1.0 {
            (self.rough, self.way) = ([self.rough[1], g.dice.roll()], [0.0, mix([0.25, 1.6], g.dice.roll())]);
        }
        let rough = mix([0.55, 1.0], mix(self.rough, self.way[0]));
        let fast = (self.along / 25.0).min(1.0);
        // The side is applied in full, as the contact spans the whole side of the vehicle. A frontal or unknown contact
        // (side 0) reaches both hands.
        let (aside, hard) = (self.side, self.is * self.presses.powf(0.35) * mix([1.05, 1.15], fast) * strong);
        self.seam -= far;
        if self.seam <= 0.0 && self.ago > SEAMS {
            (self.seam, self.ago) = (mix(feel.seams, g.dice.roll()), 0.0);
            let [a, b, c] = [0.10, 0.10, 0.20].map(|by| g.unlike(by));
            let by = 1.25 * feel.loud * c * hard;
            g.strike(0.0, (feel.hz[1] * 0.92 * a, Crisp, by), (96.0 * b, Round, (0.35 + 5.0 * feel.low) * by), 0.003, aside);
        }
        let gap = 1.0 / mix(MANY, fast);
        while self.due < dt {
            let luck = g.dice.roll();
            let hz = mix(feel.hz, g.dice.roll()) * g.unlike(0.06);
            // Most grains have a random level between 40% and 100%; a share of them (`low`) has a low frequency and
            // full level, which conveys the mass of the two bodies.
            let (hz, shape, by) = if g.dice.roll() < feel.low { (g.unlike(0.12) * 98.0, Round, 1.0) } else { (hz, feel.shape, mix([0.40, 1.0], luck)) };
            g.touch(self.due, hz, shape, by * feel.loud * rough * hard, aside);
            self.due += gap * (0.35 + 0.65 * g.dice.gap().min(3.5));
        }
        self.due -= dt;
    }

    /// Stops the effect when the player is no longer in a vehicle.
    pub(super) fn rests(&mut self) {
        (self.since, self.is) = (9.0, 0.0);
    }

    /// Adds the effect to `block`, at the level of the title's mix.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]]) {
        self.grains.blend(block);
    }

    /// Expected level within the next `frames`, at the level of the title's mix (for order.rs).
    pub(super) fn soon(&self, frames: i32) -> f32 {
        self.grains.soon(frames).min(1.0) / LOUDER
    }

    /// Summary for the log since the last call; None: no contact.
    pub(super) fn told(&mut self) -> Option<String> {
        let (each, far) = std::mem::take(&mut self.told);
        let on = |of: &[Met]| of.iter().map(|m| each[*m as usize]).sum::<f32>();
        let [metal, stone, wood] = [on(&[Met::Metal, Met::Thing]), on(&[Met::Stone, Met::Unknown]), on(&[Met::Wood])];
        (metal + stone + wood > 0.03).then(|| format!("scraped along metal {metal:.1} s, stone {stone:.1} s, wood {wood:.1} s, {far:.0} m in all"))
    }
}

/// Maximum number of twigs per bush, and the distance between two of them (m, minimum and maximum).
const TWIGS: u32 = 5;
const APART: [f32; 2] = [0.18, 0.85];
/// After this time without contact (s), the next contact counts as another bush.
const NEXT: f32 = 0.30;

/// The vehicle drives through a bush: a few dry snaps of twigs along the way, without a continuous rustle. Each snap is
/// about 25 dB above the perception threshold (felt.rs), as a weaker single click is not noticed while driving.
pub(super) struct Twigs {
    grains: Grains,
    /// Speed through the bush (m/s), and time since the last report (s); twigs left for this bush, and distance to the
    /// next one (m).
    fast: f32,
    since: f32,
    left: u32,
    far: f32,
    told: u32,
}

impl Twigs {
    pub(super) fn new(seed: u64) -> Self {
        Self { grains: Grains::new(seed), fast: 0.0, since: 9.0, left: 0, far: 0.0, told: 0 }
    }

    /// Called once per game frame while a bush is in front of the vehicle. `fast`: speed of the vehicle (m/s).
    pub(super) fn tells(&mut self, fast: f32) {
        if self.since > NEXT {
            (self.left, self.far) = (2 + (4.0 * self.grains.dice.roll()) as u32, 0.0);
            self.left = self.left.min(TWIGS);
        }
        (self.fast, self.since) = (if fast.is_finite() { fast.clamp(0.0, 80.0) } else { 0.0 }, 0.0);
    }

    pub(super) fn turn(&mut self, frames: usize, strong: f32) {
        let dt = frames as f32 / RATE;
        self.since += dt;
        if self.since > HOLDS || self.left == 0 || !(strong > 0.0) {
            return;
        }
        self.far -= self.fast * dt;
        if self.far <= 0.0 {
            let g = &mut self.grains;
            (self.left, self.told, self.far) = (self.left - 1, self.told + 1, mix(APART, g.dice.roll()));
            let (hz, by, aside) = (mix([196.0, 272.0], g.dice.roll()), mix([0.195, 0.285], g.dice.roll()) * strong, 2.0 * g.dice.roll() - 1.0);
            let after = dt * g.dice.roll();
            g.hit(after, hz, Crisp, by, aside);
        }
    }

    pub(super) fn add(&mut self, block: &mut [[f32; 2]]) {
        self.grains.blend(block);
    }

    pub(super) fn told(&mut self) -> Option<String> {
        let many = std::mem::take(&mut self.told);
        (many > 0).then(|| format!("{many} twigs"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt::levels;
    use super::super::grain::{HIGHEST, tests::parts};
    use super::*;

    /// `seconds` of the effect at the actuators. `slides`: sliding speed at a time (s); None: no contact.
    fn runs(of: Met, side: f32, seconds: f32, slides: impl Fn(f32) -> Option<f32>) -> Vec<[f32; 2]> {
        let (mut scrape, mut all) = (Scrape::new(7), vec![[0.0f32; 2]; (seconds * RATE) as usize]);
        for (i, block) in all.chunks_mut(480).enumerate() {
            // The contact is reported 27 times per second.
            if i % 11 % 4 == 0 && let Some(along) = slides(i as f32 * 0.01) {
                scrape.tells(along, 1.0, side, of);
            }
            scrape.turn(block.len(), 1.0);
            scrape.add(block);
        }
        all.iter().map(|x| x.map(|x| x * LOUDER)).collect()
    }

    /// Maximum of each 100 ms in one hand, in dB above the perception threshold.
    fn tenths(of: &[[f32; 2]], hand: usize) -> Vec<f32> {
        levels(&of.iter().map(|x| x[hand]).collect::<Vec<_>>(), 3).chunks_exact(100).map(|c| c.iter().copied().fold(f32::MIN, f32::max)).collect()
    }

    fn middle(mut of: Vec<f32>) -> f32 {
        of.sort_by(f32::total_cmp);
        of[of.len() / 2]
    }

    #[test]
    fn scraping_is_on_its_side_and_increases_with_the_speed() {
        let [creeps, slow, fast] = [1.0, 6.0, 30.0].map(|v| runs(Met::Stone, 1.0, 4.0, |_| Some(v)));
        let of = |all: &[[f32; 2]]| [0, 1].map(|hand| middle(tenths(all, hand)));
        let ([left, right], [_, slower], [_, slowest]) = (of(&fast), of(&slow), of(&creeps));
        // Stronger than a footstep while sprinting (22 dB), weaker than the lightest impact (36 dB).
        assert!((27.0..33.0).contains(&right) && right - left > 10.0 && slower < right - 3.0 && slower > 21.0 && slowest > 20.0 && slowest < slower, "{left} {right} {slower} {slowest}");
        let top = fast.iter().flatten().fold(0.0f32, |t, x| t.max(x.abs()));
        assert!(top < 0.45 && top <= HIGHEST, "{top}");
    }

    #[test]
    fn it_is_no_tone_and_metal_is_sharper_than_stone() {
        let of = |of: Met| {
            let one: Vec<f32> = runs(of, -1.0, 4.0, |_| Some(18.0)).iter().map(|x| x[0]).collect();
            parts(&one, [[5, 60], [180, 400]])
        };
        let ([low, high], [_, dull]) = (of(Met::Metal), of(Met::Stone));
        assert!(high > 1.3 * dull && low < 0.15, "{low} {high} {dull}");
        // Irregular intervals between perceptible grains.
        let all = runs(Met::Metal, -1.0, 6.0, |_| Some(18.0));
        let ms: Vec<f32> = all.chunks(48).map(|c| c.iter().fold(0.0f32, |t, x| t.max(x[0].abs()))).collect();
        let at: Vec<usize> = (6..ms.len()).filter(|&i| ms[i] > 0.05 && ms[i - 6..i].iter().all(|x| *x < 0.7 * ms[i])).collect();
        let gaps: Vec<f32> = at.windows(2).map(|w| (w[1] - w[0]) as f32).collect();
        let mean = gaps.iter().sum::<f32>() / gaps.len() as f32;
        let apart = (gaps.iter().map(|g| (g - mean).powi(2)).sum::<f32>() / gaps.len() as f32).sqrt() / mean;
        assert!(gaps.len() > 60 && apart > 0.4, "{} of them, {apart}", gaps.len());
    }

    #[test]
    fn scraping_ends_with_the_contact() {
        let all = runs(Met::Metal, 1.0, 2.0, |t| (t < 1.0).then_some(20.0));
        let of = |from: f32, to: f32| all[(from * RATE) as usize..(to * RATE) as usize].iter().fold(0.0f32, |t, x| t.max(x[1].abs()));
        assert!(of(0.0, 0.05) > 0.05 && of(0.9, 1.0) > 0.05 && of(1.13, 2.0) < 0.01, "{} {}", of(0.9, 1.0), of(1.13, 2.0));
        // Side by side at the same speed, or invalid values: no effect.
        assert!(runs(Met::Metal, 1.0, 1.0, |_| Some(0.1)).iter().chain(&runs(Met::Metal, 1.0, 1.0, |_| Some(f32::NAN))).all(|x| *x == [0.0; 2]));
        let mut scrape = Scrape::new(3);
        scrape.tells(12.0, 1.0, 0.0, Met::Wood);
        (0..12).for_each(|_| scrape.turn(480, 1.0));
        assert!(scrape.told().is_some_and(|t| t.contains("wood 0.1 s")) && scrape.told().is_none());
    }

    /// Several bushes in succession at 15 m/s: two of about 1.5 m, and a hedge of 18 m.
    #[test]
    fn a_bush_is_a_few_dry_twigs_and_no_rustle() {
        let mut twigs = Twigs::new(5);
        let mut all = vec![[0.0f32; 2]; 480 * 400];
        for (i, block) in all.chunks_mut(480).enumerate() {
            if i % 4 == 0 && matches!(i, 20..32 | 100..112 | 200..320) {
                twigs.tells(15.0);
            }
            twigs.turn(block.len(), 1.0);
            twigs.add(block);
        }
        let all: Vec<_> = all.iter().map(|x| x.map(|x| x * LOUDER)).collect();
        let ms: Vec<f32> = all.chunks(48).map(|c| c.iter().flatten().fold(0.0f32, |t, x| t.max(x.abs()))).collect();
        let felt = |from: usize, to: usize| ms[from..to].iter().filter(|x| **x > 0.02).count();
        // Only a few ms per bush in total; a hedge has no more twigs than a single bush.
        for (from, to) in [(200, 380), (1000, 1180), (2000, 3260)] {
            assert!((5..40).contains(&felt(from, to)), "{from}: {} ms", felt(from, to));
        }
        assert!(felt(0, 200) + felt(380, 1000) + felt(1180, 2000) + felt(3260, 4000) == 0);
        let most = [0, 1].map(|hand| levels(&all.iter().map(|x| x[hand]).collect::<Vec<_>>(), 3).into_iter().fold(f32::MIN, f32::max));
        assert!((25.0..30.0).contains(&most[0].max(most[1])), "{most:?}");
        assert!(twigs.told().is_some_and(|t| t.ends_with(" twigs")) && twigs.told().is_none());
    }
}
