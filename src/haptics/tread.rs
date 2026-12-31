//! Footsteps by ground material: short on stone, with a second impact on wood, with a ring on metal, with many small
//! impacts on gravel. The title has sounds for these, but no haptic output.
//!
//! A step is composed of grains (grain.rs): the crack, about one and a half periods (10 ms on stone); the weight, 3 to
//! 7 ms later, at a lower frequency and about half the level; and additional small grains on loose or soft ground. A
//! single long low-frequency wave is not used, as it is perceived as the vibration of a motor. A step into standing water
//! is a slap and the water that splashes to all sides, a short irregular noise, whatever the ground below is. In deeper water
//! each leg pushes the water aside as it moves forward: a swell of noise, bright and light up to the knees, dull and heavy up to
//! the waist.

use super::feet::{Gait::*, Ground, Ground::*, JOG, SNEAK, SPRINT, Stair, Step, USUAL, WALK, Wade};
use super::grain::{self, Grains, Shape, Shape::*};
use super::hiss::{Hiss, Swell};
use super::rain::mix;

/// Composition of a step on one ground. All levels are relative to the strength of the step.
struct Sole {
    /// Initial impact and lower-frequency component: frequency (Hz), shape, level; and the delay of the second one (s).
    crack: (f32, Shape, f32),
    weight: (f32, Shape, f32),
    late: f32,
    /// Grains of loose material.
    loose: Loose,
    /// Later components, such as the second impact of a hollow floor or the suction of mud: delay (s), frequency,
    /// shape, level.
    after: [(f32, f32, Shape, f32); 2],
    /// Number of weak scuffs before the step.
    scuffs: usize,
}

struct Loose {
    many: usize,
    /// Frequency of the weakest and of the strongest grain (Hz).
    hz: [f32; 2],
    shape: Shape,
    /// Maximum level, and an exponent: the higher `few`, the fewer grains are strong.
    loud: f32,
    few: f32,
    /// Period in which they occur, and minimum interval (s).
    long: f32,
    apart: f32,
}

const NONE: (f32, f32, Shape, f32) = (0.0, 100.0, Round, 0.0);
const FIRM: Loose = Loose { many: 0, hz: [180.0, 130.0], shape: Round, loud: 0.0, few: 1.0, long: 0.0, apart: 0.0 };

const fn sole(on: Ground) -> Sole {
    match on {
        Stone => Sole { crack: (158.0, Round, 1.0), weight: (92.0, Round, 0.50), late: 0.004, loose: FIRM, after: [NONE; 2], scuffs: 2 },
        Wood => Sole { crack: (128.0, Round, 0.90), weight: (82.0, Round, 0.55), late: 0.005, loose: FIRM, after: [(0.024, 112.0, Round, 0.25), NONE], scuffs: 1 },
        Metal => Sole { crack: (200.0, Crisp, 1.10), weight: (96.0, Round, 0.55), late: 0.003, loose: FIRM, after: [(0.009, 232.0, Long, 0.45), (0.026, 226.0, Long, 0.22)], scuffs: 0 },
        Grass => Sole {
            crack: (112.0, Round, 0.78), weight: (84.0, Round, 0.35), late: 0.005,
            loose: Loose { many: 8, hz: [178.0, 128.0], shape: Round, loud: 0.45, few: 1.2, long: 0.062, apart: 0.006 }, after: [NONE; 2], scuffs: 0,
        },
        Earth => Sole { crack: (118.0, Round, 0.90), weight: (82.0, Round, 0.50), late: 0.005, loose: Loose { many: 2, hz: [170.0, 130.0], loud: 0.25, long: 0.040, apart: 0.012, ..FIRM }, after: [NONE; 2], scuffs: 0 },
        Sand => Sole {
            crack: (98.0, Round, 0.60), weight: (78.0, Round, 0.0), late: 0.005,
            loose: Loose { many: 13, hz: [192.0, 138.0], shape: Round, loud: 0.44, few: 1.0, long: 0.095, apart: 0.0055 }, after: [NONE; 2], scuffs: 0,
        },
        Gravel => Sole {
            crack: (146.0, Round, 0.66), weight: (94.0, Round, 0.30), late: 0.004,
            loose: Loose { many: 8, hz: [212.0, 142.0], shape: Crisp, loud: 1.0, few: 1.6, long: 0.085, apart: 0.008 }, after: [NONE; 2], scuffs: 0,
        },
        Mud => Sole {
            crack: (96.0, Round, 0.80), weight: (78.0, Round, 0.42), late: 0.007,
            loose: Loose { many: 4, hz: [130.0, 100.0], shape: Round, loud: 0.30, few: 1.0, long: 0.055, apart: 0.010 }, after: [(0.125, 104.0, Long, 0.28), NONE], scuffs: 0,
        },
        Cloth => Sole { crack: (106.0, Round, 0.72), weight: (82.0, Round, 0.30), late: 0.006, loose: FIRM, after: [NONE; 2], scuffs: 0 },
        Ice => Sole { crack: (184.0, Crisp, 1.05), weight: (104.0, Round, 0.40), late: 0.003, loose: Loose { many: 3, hz: [222.0, 188.0], shape: Crisp, loud: 0.25, few: 1.0, long: 0.034, apart: 0.009 }, after: [NONE; 2], scuffs: 0 },
    }
}
/// Snow (its crunching is generated in crunch.rs): no distinct impact, only a weak contact.
const SNOW: Sole = Sole { crack: (108.0, Round, 0.34), weight: (86.0, Round, 0.18), late: 0.006, loose: FIRM, after: [NONE; 2], scuffs: 0 };
/// Factor on the level of a step: it gives the short crack the same perceived strength as a single long low-frequency
/// wave of the nominal level (calculated from the frequency-dependent sensitivity of the hand).
const AS_STRONG: f32 = 1.13;
/// Contact of the ball of the foot after the heel when sneaking and walking: delay (s), level and frequency relative to
/// the heel.
const BALL: [(f32, f32, f32); 2] = [(0.095, 0.60, 0.92), (0.078, 0.30, 0.88)];
/// Random variation of frequency and level per grain.
const UNLIKE: f32 = 0.10;
const LOUDER: f32 = 0.22;
/// Scuffs: start before the contact (s), interval (s), frequency (Hz), minimum and maximum level.
const SCUFFS: (f32, f32, f32, [f32; 2]) = (0.012, 0.0055, 230.0, [0.06, 0.16]);

/// Factor on the strength of a step on level hard ground, by its nominal strength ([`Step::hard`]), linear in between.
/// Steps repeat, and a repeated effect is noticed during play only from about 21 dB above the perception threshold on.
/// Without the factor a step on stone has 14 dB when walking, 18 dB when jogging and 21 dB when sprinting; with it 19,
/// 22 and 24 dB.
const HARD_GROUND: [(f32, f32); 3] = [(WALK, 1.8), (JOG, 1.6), (SPRINT, 1.4)];
/// The corresponding factor on stairs, by gait (sneak, walk, jog, sprint). On stone and wood, from walking to
/// sprinting, this gives 24 to 27 dB upstairs and 26 to 29 dB downstairs, so that stairs remain distinct from level
/// ground.
const STAIRS: [f32; 4] = [2.9, 3.5, 2.55, 1.8];
/// Upstairs: contact of the ball of the foot with the edge of the stair (frequency and level relative to the crack),
/// then the push-off (delay in s, level of its weight). There is no heel contact.
const EDGE: (f32, f32) = (1.28, 1.25);
const PUSH: (f32, f32) = (0.0120, 1.25);
/// Downstairs: a harder heel contact (level of the crack, level and frequency of the weight), then the ball of the foot
/// (delay in s, level).
const HEEL: (f32, f32, f32) = (1.10, 1.55, 0.86);
const TOE: (f32, f32) = (0.060, 0.50);
/// Share of a stair contact that remains under snow.
const THROUGH: f32 = 0.90;

/// [`HARD_GROUND`] for this step. 1 when sneaking, on soft or loose ground, and in snow, trodden or not.
pub(super) fn on_hard_ground(step: &Step, snow: f32) -> f32 {
    if step.gait == Sneak || !matches!(step.on, Stone | Wood | Metal | Ice) {
        return 1.0;
    }
    let between = |w: &[(f32, f32)]| mix([w[0].1, w[1].1], ((step.hard - w[0].0) / (w[1].0 - w[0].0)).max(0.0));
    let factor = HARD_GROUND.windows(2).find(|w| step.hard < w[1].0).map_or(HARD_GROUND[2].1, between);
    mix([factor, 1.0], snow.max((step.deep / USUAL).min(1.0)))
}

/// Level of a step into water, by the nominal strength of the step ([`Step::hard`]), linear in between. With the gain that
/// applies at 100% (settings.rs) the step has 18, 22, 25.5 and 28.5 dB above the perception threshold when sneaking, walking,
/// jogging and sprinting; the other hand has 9 dB less ([`OTHER`]).
const WATER: [(f32, f32); 4] = [(SNEAK, 0.30), (WALK, 0.475), (JOG, 0.71), (SPRINT, 1.0)];
const OTHER: f32 = 0.355;
/// The foot that sinks in: two soft low pulses (Hz), their levels, and the delay of the second one (s). No click: the water
/// takes the hard contact away, and with one a puddle would be felt as a floor of glass.
const SINKS: ([f32; 2], [f32; 2], f32) = ([112.0, 80.0], [0.36, 0.30], 0.006);
/// The water that is pushed away, one noise that swells and falls (hiss.rs): duration by gait (s), the share of it in which
/// it rises, its frequency at the crest and at the end (Hz), its level, and the lowest factor by which this varies
/// irregularly. Above about 180 Hz a noise is felt as a scratching, and separate drops as a ball that bounces.
const SPLASH: ([f32; 4], f32, [f32; 2], f32) = ([0.175, 0.165, 0.145, 0.125], 0.15, [148.0, 98.0], 0.95);
const SPLASHES: f32 = 0.60;

/// Water that a leg pushes aside at a slow walk, up to the knees and up to the waist: one swell of noise (hiss.rs). Separate drops
/// would be felt as a rattle.
struct Water {
    /// Share of the body in the water.
    deep: f32,
    /// Duration (s), and the share of it in which it rises.
    long: f32,
    rises: f32,
    /// Frequency at the crest and at the end (Hz).
    hz: [f32; 2],
    /// Level at the crest. With the gain that applies at 100% (settings.rs), 25 and 27 dB above the perception threshold.
    loud: f32,
}
const WATERS: [Water; 2] = [Water { deep: 0.20, long: 0.32, rises: 0.32, hz: [195.0, 155.0], loud: 0.70 }, Water { deep: 0.65, long: 0.42, rises: 0.36, hz: [155.0, 120.0], loud: 0.74 }];
/// Lowest factor by which the level varies irregularly within a swell (hiss.rs): water flows evenly.
const FLOWS: f32 = 0.8;
/// Speed of that walk (m/s); the exponent by which the level grows with the speed, and the time becomes shorter; and the limits
/// of these two factors.
const SLOW: f32 = 1.1;
const FASTER: f32 = 0.5;
const STRONGER: [f32; 2] = [0.75, 1.40];
const SHORTER: [f32; 2] = [0.60, 1.10];

/// Value for `at` of a function given by its values at several places, linear in between.
fn along(of: &[(f32, f32)], at: f32) -> f32 {
    let next = of.iter().position(|p| at < p.0).unwrap_or(of.len());
    let [a, b] = [next.saturating_sub(1), next.min(of.len() - 1)].map(|i| of[i]);
    if b.0 > a.0 { mix([a.1, b.1], (at - a.0) / (b.0 - a.0)) } else { a.1 }
}

/// Generator for the footsteps, on the audio thread.
pub(super) struct Tread {
    grains: Grains,
    /// The water that the legs push aside, and the one that splashes away under a step.
    hiss: Hiss,
    water: Hiss,
}

impl Tread {
    pub(super) const fn new(seed: u64) -> Self {
        Self { grains: Grains::new(seed), hiss: Hiss::new(seed.rotate_left(29), FLOWS), water: Hiss::new(seed.rotate_left(43), SPLASHES) }
    }

    /// Starts a step with the peak level `loud`. `snow`: coverage of the ground, 0 to 1.
    pub(super) fn begin(&mut self, step: &Step, loud: f32, snow: f32) {
        let snow = if snow > 0.0 { snow.min(1.0) } else { 0.0 };
        if step.stair != Stair::None {
            return self.stair(step, loud * mix([1.0, THROUGH], snow), snow);
        }
        let (side, loud) = (if step.right { 1.0 } else { -1.0 }, loud * AS_STRONG * on_hard_ground(step, snow));
        let (own, white) = (sole(step.on), &SNOW);
        let of = |f: fn(&Sole) -> f32| mix([f(&own), f(white)], snow);
        let heel = loud * self.strong();
        let (crack, weight) = ((of(|s| s.crack.0), of(|s| s.crack.2)), (of(|s| s.weight.0), of(|s| s.weight.2)));
        let shape = if snow < 0.5 { own.crack.1 } else { Round };
        let [high, low] = [UNLIKE, 0.7 * UNLIKE].map(|by| self.grains.unlike(by));
        self.grains.strike(step.after, (crack.0 * high, shape, heel * crack.1), (weight.0 * low, own.weight.1, heel * weight.1), of(|s| s.late), side);
        // Properties of the ground are not perceptible through snow.
        let bare = 1.0 - snow;
        for (after, hz, shape, part) in own.after {
            self.one(step.after + after, hz, shape, heel * part * bare, side);
        }
        // Only if the step was predicted early enough.
        let (early, apart, hz, [least, most]) = SCUFFS;
        if step.after > early && !matches!(step.gait, Sneak) {
            for i in 0..own.scuffs {
                let (part, hz) = (mix([least, most], self.grains.dice.roll()), hz * self.grains.unlike(0.12));
                self.grains.touch(step.after - early + apart * i as f32, hz, Crisp, heel * part * bare, side);
            }
        }
        self.loose(&own.loose, step.after, heel * bare, side);
        if let Some((later, part, lower)) = BALL.get(step.gait as usize) {
            let at = step.after + later * self.grains.unlike(UNLIKE);
            let ball = loud * part * crack.1 * self.strong();
            self.one(at, crack.0 * lower, Round, ball, side);
        }
    }

    /// A step on stairs, with the material's own crack, weight and resonance.
    fn stair(&mut self, step: &Step, loud: f32, snow: f32) {
        // Consecutive steps on stairs vary less than on level ground.
        let loud = loud * AS_STRONG * STAIRS[step.gait as usize] * self.grains.unlike(0.5 * LOUDER);
        let (side, own) = (if step.right { 1.0 } else { -1.0 }, sole(step.on));
        let [high, low] = [0.6, 0.4].map(|part| self.grains.unlike(part * UNLIKE));
        let (crack, weight, bare) = (own.crack, own.weight, 1.0 - 0.6 * snow);
        let at = if step.stair == Stair::Up {
            self.one(step.after, crack.0 * EDGE.0, Crisp, loud * crack.2 * EDGE.1, side);
            let at = step.after + PUSH.0;
            self.grains.strike(at, (crack.0 * high, crack.1, loud * crack.2 * 0.9), (weight.0 * low, weight.1, loud * weight.2 * PUSH.1), own.late, side);
            at
        } else {
            let (harder, heavier, lower) = HEEL;
            self.grains.strike(step.after, (crack.0 * high, crack.1, loud * crack.2 * harder), (weight.0 * low * lower, weight.1, loud * weight.2 * heavier), own.late, side);
            self.one(step.after + TOE.0, crack.0 * 0.9, Round, loud * crack.2 * TOE.1, side);
            step.after
        };
        for (after, hz, shape, part) in own.after {
            self.one(at + after, hz, shape, loud * part * bare, side);
        }
    }

    /// Step into standing water, `strong` times as strong as at 100%: the foot sinks in and pushes the water away. `splashes`: with
    /// that water, or only the foot, as wet.rs has the water.
    pub(super) fn into_water(&mut self, step: &Step, strong: f32, splashes: bool) {
        let side = grain::side(OTHER) * if step.right { 1.0 } else { -1.0 };
        let loud = along(&WATER, step.hard) * strong * self.grains.unlike(UNLIKE);
        let (sole, parts, late) = SINKS;
        let hz = self.grains.unlike(UNLIKE);
        self.grains.strike(step.after, (sole[0] * hz, Round, parts[0] * loud), (sole[1] * hz, Round, parts[1] * loud), late, side);
        if !splashes {
            return;
        }
        let (long, rises, hz, part) = SPLASH;
        let [long, pitch, loud] = [long[step.gait as usize] * self.grains.unlike(2.0 * UNLIKE), self.grains.unlike(UNLIKE), part * loud * self.grains.unlike(2.0 * UNLIKE)];
        let loud = if step.right { [OTHER * loud, loud] } else { [loud, OTHER * loud] };
        self.water.swell(Swell { after: step.after, long, rises, hz: hz.map(|hz| hz * pitch), loud });
    }

    /// A leg moves forward through water, `strong` times as strong as at 100%.
    pub(super) fn wades(&mut self, wade: &Wade, strong: f32) {
        let [shallow, deep] = &WATERS;
        let part = ((wade.deep - shallow.deep) / (deep.deep - shallow.deep)).clamp(0.0, 1.0);
        let of = |value: fn(&Water) -> f32| mix([value(shallow), value(deep)], part);
        let fast = (wade.pace / SLOW).max(0.01).powf(FASTER);
        let long = of(|w| w.long) * (1.0 / fast).clamp(SHORTER[0], SHORTER[1]) * self.grains.unlike(UNLIKE);
        let loud = of(|w| w.loud) * fast.clamp(STRONGER[0], STRONGER[1]) * strong * self.grains.unlike(UNLIKE);
        let loud = if wade.right { [OTHER * loud, loud] } else { [loud, OTHER * loud] };
        self.hiss.swell(Swell { after: wade.after, long, rises: of(|w| w.rises), hz: [of(|w| w.hz[0]), of(|w| w.hz[1])], loud });
    }

    /// Step into slush with the peak level `loud`: impact of the sole, displaced water, a few drops.
    pub(super) fn splash(&mut self, step: &Step, loud: f32) {
        let (side, loud) = (if step.right { 1.0 } else { -1.0 }, loud * AS_STRONG * self.strong());
        let quick = [1.15, 1.0, 0.85, 0.75][step.gait as usize];
        let slap = 142.0 * self.grains.unlike(UNLIKE);
        self.grains.strike(step.after, (slap, Round, 0.80 * loud), (90.0, Round, 0.45 * loud), 0.005, side);
        let mut at = 0.016;
        for i in 0..7 {
            // The level rises and falls again.
            let part = [0.24, 0.42, 0.50, 0.42, 0.32, 0.22, 0.15][i] * (0.7 + 0.5 * self.grains.dice.roll());
            let hz = mix([176.0, 116.0], i as f32 / 6.0);
            self.one(step.after + at * quick, hz, Round, part * loud, side);
            at += 0.0085 + 0.0065 * self.grains.dice.roll();
        }
        at += 0.030;
        for part in [0.20, 0.14, 0.10] {
            let hz = mix([168.0, 214.0], self.grains.dice.roll());
            self.one(step.after + at * quick, hz, Crisp, part * loud, side);
            at += 0.022 + 0.045 * self.grains.dice.roll();
        }
    }

    /// Grains of loose material for a contact in `after` seconds, most of them while the weight shifts onto the foot.
    fn loose(&mut self, of: &Loose, after: f32, loud: f32, side: f32) {
        let mut at = 0.0;
        // Random but in order: each grain takes a share of the remaining time.
        for left in (1..=of.many).rev() {
            let long = of.long - at;
            at += (long * (1.0 - self.grains.dice.roll().powf(1.0 / left as f32))).max(of.apart);
            if at > of.long {
                return;
            }
            let luck = 0.15 + 0.85 * self.grains.dice.roll().powf(of.few);
            let swell = 0.45 + 0.55 * (std::f32::consts::PI * at / of.long).sin();
            let hz = mix(of.hz, luck.sqrt()) * self.grains.unlike(UNLIKE);
            self.grains.touch(after + at, hz, of.shape, loud * of.loud * luck * swell, side);
        }
    }

    fn one(&mut self, after: f32, hz: f32, shape: Shape, loud: f32, side: f32) {
        let hz = hz * self.grains.unlike(UNLIKE);
        self.grains.hit(after, hz, shape, loud, side);
    }

    /// Random factor around 1.
    fn strong(&mut self) -> f32 {
        self.grains.unlike(LOUDER)
    }

    pub(super) fn soon(&self, frames: i32) -> f32 {
        self.grains.soon(frames).max(self.hiss.soon(frames)).max(self.water.soon(frames))
    }

    pub(super) fn add(&mut self, block: &mut [[f32; 2]], gain: f32) {
        self.grains.add(block, gain);
        self.hiss.add(block, gain);
        self.water.add(block, gain);
    }
}

#[cfg(test)]
mod tests {
    use super::super::feet::{Gait, JOG, SPRINT, WALK};
    use super::super::rain::RATE;
    use super::*;

    const ALL: [Ground; 10] = [Stone, Wood, Metal, Grass, Earth, Sand, Gravel, Mud, Cloth, Ice];

    /// `n` steps of the left foot, half a second each.
    fn steps(on: Ground, gait: Gait, wet: bool, snow: f32, n: usize) -> Vec<Vec<[f32; 2]>> {
        let mut tread = Tread::new(7);
        let hard = [0.0, WALK, JOG, SPRINT][gait as usize];
        let one = |_| {
            let step = Step { right: false, gait, hard, after: 0.02, wet, on, stair: Stair::None, deep: 0.0, trodden: false };
            if wet { tread.into_water(&step, 1.0, true) } else { tread.begin(&step, hard, snow) }
            let mut all = vec![[0.0; 2]; 24_000];
            all.chunks_mut(480).for_each(|block| tread.add(block, 1.0));
            assert_eq!(tread.soon(4800), 0.0, "it is over");
            all
        };
        (0..n).map(one).collect()
    }

    fn own(of: &[[f32; 2]]) -> Vec<f32> {
        of.iter().map(|f| f[0]).collect()
    }

    fn middle(mut of: Vec<f32>) -> f32 {
        of.sort_by(f32::total_cmp);
        of[of.len() / 2]
    }

    fn top(of: &[f32]) -> f32 {
        of.iter().fold(0.0, |a, x| a.max(x.abs()))
    }

    /// Cumulative share of the energy in steps of 10 Hz, up to 700 Hz.
    fn below(of: &[f32]) -> Vec<f32> {
        // Every 16th sample (3 kHz) is sufficient.
        let of: Vec<f32> = of.chunks(16).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
        let mut sum = 0.0;
        let sums: Vec<f32> = (0..70)
            .map(|i| {
                let w = std::f32::consts::TAU * (i as f32 * 10.0 + 5.0) * 16.0 / RATE;
                let (re, im) = of.iter().enumerate().fold((0.0, 0.0), |(re, im), (n, x)| { let (sin, cos) = (w * n as f32).sin_cos(); (re + x * cos, im + x * sin) });
                sum += re * re + im * im;
                sum
            })
            .collect();
        sums.iter().map(|s| s / sum).collect()
    }

    /// Steps on stairs with the gain that applies at 100% (settings.rs): median strength in dB above the perception
    /// threshold, and the signals.
    fn on_stairs(on: Ground, gait: Gait, stair: Stair, snow: f32) -> (f32, Vec<Vec<f32>>) {
        let mut tread = Tread::new(0x9E37_79B9_7F4A_7C15);
        let hard = [0.0, WALK, JOG, SPRINT][gait as usize];
        let all: Vec<Vec<f32>> = (0..25)
            .map(|_| {
                tread.begin(&Step { right: false, gait, hard, after: 0.02, wet: false, on, stair, deep: 0.0, trodden: false }, hard, snow);
                let mut all = vec![[0.0; 2]; 14_400];
                all.chunks_mut(480).for_each(|block| tread.add(block, 0.25));
                own(&all)
            })
            .collect();
        (middle(all.iter().map(|x| super::super::felt::over(x)).collect()), all)
    }

    #[test]
    fn a_step_on_stairs_is_noticeable_at_every_gait() {
        for on in [Stone, Wood, Metal] {
            for gait in [Walk, Jog, Sprint] {
                for snow in [0.0, 1.0] {
                    let [flat, up, down] = [Stair::None, Stair::Up, Stair::Down].map(|stair| on_stairs(on, gait, stair, snow).0);
                    assert!((20.0..28.0).contains(&up) && (21.5..30.0).contains(&down), "{on:?} {gait:?} snow {snow}: {up} up, {down} down");
                    assert!(up > flat + 1.5 && down > up + 0.5, "{on:?} {gait:?} snow {snow}: {flat} level, {up} up, {down} down");
                }
            }
            // Running on level ground stays below every step downstairs, including at walking speed.
            let running = on_stairs(on, Sprint, Stair::None, 0.0).0;
            assert!([Walk, Jog, Sprint].iter().all(|gait| on_stairs(on, *gait, Stair::Down, 0.0).0 > running + 1.0), "{on:?}: {running}");
        }
    }

    /// The factor applies to level hard ground only and changes continuously between the gaits.
    #[test]
    fn hard_ground_is_stronger_and_everything_else_is_unchanged() {
        let step = |on: Ground, gait: Gait, hard: f32, deep: f32| Step { right: false, gait, hard, after: 0.0, wet: false, on, stair: Stair::None, deep, trodden: true };
        for on in [Stone, Wood, Metal, Ice] {
            let factors = [(Walk, 0.06), (Walk, WALK), (Jog, 0.5 * (WALK + JOG)), (Jog, JOG), (Sprint, SPRINT), (Sprint, 0.34)].map(|(gait, hard)| on_hard_ground(&step(on, gait, hard, 0.0), 0.0));
            assert!(factors.iter().zip([1.8, 1.8, 1.7, 1.6, 1.4, 1.4]).all(|(is, meant)| (is - meant).abs() < 1e-4), "{on:?}: {factors:?}");
            // In snow, whether it covers the ground completely or is trodden, and when sneaking.
            let none = [on_hard_ground(&step(on, Walk, WALK, 0.0), 1.0), on_hard_ground(&step(on, Walk, WALK, USUAL), 0.5), on_hard_ground(&step(on, Sneak, 0.04, 0.0), 0.0)];
            assert_eq!(none, [1.0; 3]);
        }
        for on in [Grass, Earth, Sand, Gravel, Mud, Cloth] {
            assert_eq!(on_hard_ground(&step(on, Sprint, SPRINT, 0.0), 0.0), 1.0, "{on:?}");
        }
    }

    /// Upstairs: two contacts 12 ms apart, the first one higher in frequency. Downstairs: one contact, then the ball of
    /// the foot after 60 ms.
    #[test]
    fn stairs_differ_by_direction_and_do_not_boom() {
        for on in [Stone, Wood] {
            for (stair, contacts) in [(Stair::Up, [(20, 27), (32, 48)]), (Stair::Down, [(20, 40), (80, 96)])] {
                let (_, all) = on_stairs(on, Walk, stair, 0.0);
                for of in &all {
                    let levels = super::super::felt::levels(of, 3);
                    let most = |(from, to): (usize, usize)| levels[from..to].iter().fold(f32::MIN, |t, x| t.max(*x));
                    let gap = levels[contacts[0].1..contacts[1].0].iter().fold(f32::MAX, |t, x| t.min(*x));
                    assert!(contacts.iter().all(|c| most(*c) > gap + 4.0 && most(*c) > 11.0), "{on:?} {stair:?}: {:?}, {gap}", contacts.map(most));
                }
                let shares: Vec<_> = all.iter().map(|x| below(x)).collect();
                let [low, high] = [7, 31].map(|i| middle(shares.iter().map(|b| b[i]).collect()));
                assert!(low < 0.40 && high > 0.94, "{on:?} {stair:?}: {low} under 80 Hz, {high} under 320 Hz");
            }
        }
    }

    #[test]
    fn the_energy_of_a_step_lies_in_the_effective_range_on_every_ground() {
        for on in ALL {
            for (snow, wet) in [(0.0, false), (1.0, false), (0.0, true)] {
                let all: Vec<_> = steps(on, Jog, wet, snow, 24).iter().map(|s| below(&own(s))).collect();
                let [low, high] = [7, 31].map(|i| middle(all.iter().map(|b| b[i]).collect()));
                assert!(low < 0.22 && high > if wet { 0.88 } else { 0.94 }, "{on:?} snow {snow} wet {wet}: {low} under 80 Hz, {high} under 320");
            }
        }
    }

    #[test]
    fn on_a_hard_floor_it_is_short_and_as_strong_as_called() {
        for (gait, hard) in [(Jog, JOG), (Sprint, SPRINT)] {
            let all = steps(Stone, gait, false, 0.0, 60);
            let called = hard * if gait == Jog { HARD_GROUND[1].1 } else { HARD_GROUND[2].1 };
            for step in &all {
                let s = own(step);
                let peak = top(&s);
                assert!((0.6..1.65).contains(&(peak / called)), "{gait:?}: {}", peak / called);
                let over = |x: &f32| x.abs() > 0.1 * peak;
                let long = (s.iter().rposition(over).unwrap() - s.iter().position(over).unwrap()) as f32 * 1000.0 / RATE;
                assert!(long < 36.0, "{long} ms");
                // The other hand receives a fifth of the level.
                assert!((0.1..0.35).contains(&(step.iter().fold(0.0f32, |a, f| a.max(f[1].abs())) / peak)));
            }
            let usual = middle(all.iter().map(|s| top(&own(s))).collect()) / called;
            assert!((0.95..1.3).contains(&usual), "{gait:?}: {usual}");
        }
    }

    /// Properties of a ground: median frequency (Hz), duration above a tenth of the peak (ms), strength.
    fn told(on: Ground, gait: Gait, wet: bool, snow: f32) -> [f32; 3] {
        let all = steps(on, gait, wet, snow, 24);
        let each: Vec<[f32; 3]> = all.iter().map(|s| {
            let s = own(s);
            let below = below(&s);
            let i = below.iter().position(|b| *b > 0.5).unwrap();
            let before = if i > 0 { below[i - 1] } else { 0.0 };
            let mid = 10.0 * (i as f32 + (0.5 - before) / (below[i] - before));
            let peak = top(&s);
            let over = |x: &f32| x.abs() > 0.1 * peak;
            [mid, (s.iter().rposition(over).unwrap() - s.iter().position(over).unwrap()) as f32 * 1000.0 / RATE, (s.iter().map(|x| x * x).sum::<f32>()).sqrt()]
        }).collect();
        [0, 1, 2].map(|i| middle(each.iter().map(|e| e[i]).collect()))
    }

    #[test]
    fn each_ground_is_another_one() {
        let of: Vec<_> = ALL.iter().map(|&on| (on, told(on, Jog, false, 0.0))).collect();
        for (i, (a, x)) in of.iter().enumerate() {
            for (b, y) in &of[..i] {
                // Approximate differences that can be distinguished: 10% in frequency, 25% in duration or strength.
                let far = ((x[0] / y[0]).ln() / 0.10).abs() + ((x[1] / y[1]).ln() / 0.25).abs() + ((x[2] / y[2]).ln() / 0.25).abs();
                assert!(far > 1.0, "{a:?} and {b:?}: {x:?} {y:?}");
            }
        }
        // Similar strength on all grounds, apart from the factor for hard ground.
        let stone = of[0].1[2];
        assert!(of.iter().all(|(_, t)| (0.45..1.6).contains(&(t[2] / stone))), "{of:?}");
    }

    #[test]
    fn no_two_steps_are_alike() {
        let all: std::collections::HashSet<u32> = steps(Stone, Walk, false, 0.0, 200).iter().map(|s| top(&own(s)).to_bits()).collect();
        assert!(all.len() > 190, "{}", all.len());
    }

    /// A step into water has 18, 22, 25.5 and 28.5 dB by gait in the hand of that foot and 9 dB less in the other one: one soft swell
    /// without a click, almost all of it between 60 and 230 Hz, which falls evenly on average and is over 100 to 210 ms after the
    /// step.
    #[test]
    fn a_step_into_water_is_one_soft_swell() {
        use super::super::felt;
        const MANY: usize = 60;
        let (mut tread, mut all) = (Tread::new(11), Vec::new());
        for (gait, hard, is) in [(Sneak, SNEAK, 18.0), (Walk, WALK, 22.0), (Jog, JOG, 25.5), (Sprint, SPRINT, 28.5)] {
            let (mut strong, mut after, mut ends, mut hull, mut uneven) = ([0.0; 2], 0.0, Vec::new(), [0.0f32; 20], 0);
            let mut shares = [0.0; 2];
            for n in 0..MANY {
                let right = n % 2 == 1;
                tread.into_water(&Step { right, gait, hard, after: 0.01, wet: true, on: Stone, stair: Stair::None, deep: 0.0, trodden: false }, 1.0, true);
                let mut step = vec![[0.0; 2]; 14_400];
                step.chunks_mut(480).for_each(|block| tread.add(block, crate::settings::FOOTSTEPS_ARE));
                let [other, mine] = [!right, right].map(|hand| step.iter().map(|x| x[usize::from(hand)]).collect::<Vec<_>>());
                strong = [strong[0] + felt::over(&other) / MANY as f32, strong[1] + felt::over(&mine) / MANY as f32];
                after += felt::levels(&mine, 3)[40..].iter().copied().fold(f32::MIN, f32::max) / MANY as f32;
                ends.push(mine.iter().rposition(|x| x.abs() > 1e-4).unwrap() as f32 / 48.0 - 10.0);
                let below = below(&mine);
                shares = [shares[0] + below[5] / MANY as f32, shares[1] + (1.0 - below[22]) / MANY as f32];
                let own: Vec<f32> = (0..20).map(|i| mine[480 * (i + 1)..480 * (i + 2)].iter().map(|x| x * x).sum::<f32>()).collect();
                hull.iter_mut().zip(&own).for_each(|(sum, x)| *sum += x / MANY as f32);
                uneven += usize::from(own[3..10].windows(2).any(|w| w[1] > 1.1 * w[0]));
            }
            let [first, last] = [f32::min, f32::max].map(|of| ends.iter().copied().reduce(of).unwrap());
            println!("{gait:?}: {:.1} dB, the other hand {:.1} dB, from 30 ms on {after:.1} dB, over after {first:.0} to {last:.0} ms, {uneven} of {MANY} uneven, {shares:.2?} below 60 and above 230 Hz; {:.4?}", strong[1], strong[0], &hull[..16]);
            all.push((gait, strong, is, first, last, shares, hull, uneven));
        }
        for (gait, strong, is, first, last, shares, hull, uneven) in all {
            assert!((strong[1] - is).abs() < 0.8 && (8.0..10.0).contains(&(strong[1] - strong[0])), "{gait:?}: {strong:?}");
            assert!(first > 90.0 && last < 215.0 && shares.iter().all(|share| *share < 0.06), "{gait:?}: {first} {last} {shares:?}");
            assert!(hull[3..].windows(2).all(|w| w[1] <= 1.08 * w[0]) && uneven > MANY / 3, "{gait:?}: {hull:?} {uneven}");
        }
        // Between two gaits, and beyond them.
        assert_eq!([0.0, SNEAK, WALK, SPRINT, 1.0].map(|hard| along(&WATER, hard)), [0.30, 0.30, 0.475, 1.0, 1.0]);
        assert!((along(&WATER, 0.5 * (JOG + SPRINT)) - 0.855).abs() < 1e-3);
    }

    /// Water up to the knees and up to the waist, at a slow walk and faster: one swell in the hand of that leg, 8 to 10 dB weaker in
    /// the other one. Up to the waist it is stronger, duller and longer.
    #[test]
    fn a_leg_pushes_the_water_aside() {
        use super::super::felt;
        const MANY: usize = 50;
        let mut tread = Tread::new(11);
        let mut wades = |deep: f32, pace: f32| {
            let (mut strong, mut long, mut crest, mut pitch) = ([0.0; 2], [f32::MAX, 0.0f32], 0.0, 0.0);
            let mut hull = [0.0f32; 30];
            for n in 0..MANY {
                let right = n % 2 == 1;
                tread.wades(&Wade { right, deep, pace, after: 0.01 }, 1.0);
                let mut all = vec![[0.0; 2]; 36_000];
                all.chunks_mut(480).for_each(|block| tread.add(block, crate::settings::FOOTSTEPS_ARE));
                let [other, mine] = [!right, right].map(|hand| all.iter().map(|x| x[usize::from(hand)]).collect::<Vec<_>>());
                strong = [strong[0] + felt::over(&other) / MANY as f32, strong[1] + felt::over(&mine) / MANY as f32];
                let ends = mine.iter().rposition(|x| x.abs() > 1e-4).unwrap() as f32 / 48.0 - 10.0;
                long = [long[0].min(ends), long[1].max(ends)];
                let energy = |of: &[f32]| of.iter().map(|x| x * x).sum::<f32>();
                let steps: Vec<f32> = (0..30).map(|i| energy(&mine[480 + (i as f32 * 1.6 * ends) as usize..480 + ((i + 1) as f32 * 1.6 * ends) as usize])).collect();
                hull.iter_mut().zip(&steps).for_each(|(sum, x)| *sum += x);
                crest += steps.iter().enumerate().map(|(i, x)| (i as f32 + 0.5) / 30.0 * x).sum::<f32>() / steps.iter().sum::<f32>() / MANY as f32;
                pitch += RATE / std::f32::consts::TAU * mine.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f32>() / mine.iter().map(|x| x.abs()).sum::<f32>() / MANY as f32;
            }
            println!("{deep} at {pace} m/s: {:.1} dB, the other hand {:.1} dB, {:.0?} ms, centre at {crest:.2}, {pitch:.0} Hz", strong[1], strong[0], long);
            assert!((8.0..10.0).contains(&(strong[1] - strong[0])) && (0.30..0.50).contains(&crest), "{deep}, {pace}: {strong:?}, {crest}");
            // It rises to one crest and falls again: no series of pulses.
            let top = hull.iter().copied().fold(0.0, f32::max);
            assert!(hull[7..16].iter().all(|x| *x > 0.5 * top) && hull[..3].iter().chain(&hull[24..]).all(|x| *x < 0.1 * top), "{hull:?}");
            (strong[1], long, pitch)
        };
        let [knees, waist] = [0.2, 0.65].map(|deep| wades(deep, 1.1));
        assert!((knees.0 - 25.0).abs() < 1.0 && (waist.0 - 27.0).abs() < 1.0, "{} and {} dB", knees.0, waist.0);
        assert!(knees.1[0] > 260.0 && knees.1[1] < 370.0 && waist.1[0] > 350.0 && waist.1[1] < 480.0, "{:?} {:?}", knees.1, waist.1);
        assert!(knees.2 > 1.15 * waist.2, "{} and {} Hz", knees.2, waist.2);
        let (slow, fast) = (wades(0.65, 0.5), wades(0.65, 2.5));
        assert!(slow.0 < waist.0 - 1.5 && fast.0 > waist.0 + 1.5 && fast.1[1] < 330.0, "{} and {} dB", slow.0, fast.0);
    }

    #[test]
    fn snow_takes_the_crack_away() {
        let [bare, deep] = [0.0, 1.0].map(|snow| told(Stone, Jog, false, snow));
        assert!(deep[2] < 0.5 * bare[2] && deep[0] < 125.0, "{bare:?} {deep:?}");
        // Independent of the ground below.
        let [stone, wood] = [Stone, Wood].map(|on| told(on, Jog, false, 1.0));
        assert!((stone[0] / wood[0] - 1.0).abs() < 0.1 && (stone[2] / wood[2] - 1.0).abs() < 0.15, "{stone:?} {wood:?}");
    }

    /// Prints the properties of all grounds. Ignored by default; run by name.
    #[test]
    #[ignore = "only prints values"]
    fn print_the_properties_of_all_grounds() {
        for on in ALL {
            println!("{on:?}: {:.0?} Hz, ms, strength", told(on, Jog, false, 0.0));
        }
        println!("water: {:.2?}; snow: {:.2?}", told(Stone, Jog, true, 0.0), told(Stone, Jog, false, 1.0));
    }
}
