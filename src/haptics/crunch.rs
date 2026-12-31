//! Crunch of snow under the player's feet. Packed snow yields under a foot not in one impact but in many small breaks
//! that are felt individually. Each break is a single round wave; the intervals between them vary, a few are strong and
//! most are weak. Their level follows the weight on the foot, first for the heel, then for the ball. With equal
//! intervals or equal levels, they would be perceived as a hum.
//!
//! With the feel "clear" (soft.rs), each press is one short burst of noise that varies as quickly as pieces of snow break
//! (hiss.rs), as single breaks over a longer time are perceived as a rumble. Fresh snow yields for as long as the foot sinks in,
//! packed snow briefly and hard, slush softly.

use super::feet::{Gait, Gait::*, JOG, SNEAK, SPRINT, Step, WALK};
use super::grain::hands;
use super::hiss::{Hiss, Swell};
use super::rain::{Dice, RATE, mix};
use crate::snow::Under;
use std::f32::consts::{PI, TAU};

/// Level of the strongest breaks of a footstep in deep snow, per gait: at the actuators at a strength of 100%; 1 is
/// their full scale.
const SNEAKS: f32 = 0.064;
const WALKS: f32 = 0.146;
const JOGS: f32 = 0.215;
const SPRINTS: f32 = 0.275;
/// The same for a splash, by gait.
const SPLASHES: [f32; 4] = [0.055, 0.125, 0.155, 0.215];
/// Range of the factor for a footstep that is softer or harder than usual in its gait.
const HARDER: [f32; 2] = [0.5, 1.12];

/// A footstep in snow: its level; the duration of the heel's press (s; 0: there is no separate one), and its level
/// relative to that of the ball; the delay of the ball's press (s, minimum and maximum), and its duration (s); and a
/// factor for the intervals between the breaks, relative to [`LIKE`].
struct Feel {
    loud: f32,
    heel: f32,
    part: f32,
    later: [f32; 2],
    ball: f32,
    close: f32,
}

const fn feel(gait: Gait) -> Feel {
    match gait {
        Sneak => Feel { loud: SNEAKS, heel: 0.082, part: 0.75, later: [0.095, 0.130], ball: 0.118, close: 1.0 },
        Walk => Feel { loud: WALKS, heel: 0.075, part: 0.80, later: [0.080, 0.115], ball: 0.115, close: 1.0 },
        Jog => Feel { loud: JOGS, heel: 0.062, part: 0.85, later: [0.042, 0.060], ball: 0.095, close: 1.0 },
        Sprint => Feel { loud: SPRINTS, heel: 0.0, part: 0.0, later: [0.0; 2], ball: 0.122, close: 0.75 },
    }
}

/// Properties of the breaks: frequency of the weakest and of the strongest (Hz), and the average interval between two
/// of them (s) at the beginning of a press, at its maximum and at its end.
#[derive(Clone, Copy)]
struct Like {
    hz: [f32; 2],
    gaps: [f32; 3],
    /// The greater the value, the fewer strong breaks there are. With too few of them, a press is perceived as a single
    /// impact.
    few: f32,
}
const LIKE: Like = Like { hz: [160.0, 108.0], gaps: [0.0120, 0.0085, 0.0150], few: 0.9 };

/// Minimum and maximum interval between two breaks (s).
const GAPS: [f32; 2] = [0.005, 0.022];
/// Position of the maximum weight within a press; and the level at its beginning and at its end, relative to the
/// maximum.
const MIDDLE: f32 = 0.42;
const SWELLS: [f32; 2] = [0.40, 0.45];
/// Level of the weakest breaks relative to the strongest. Breaks above `STRONG` are isolated: within `ALONE` (s) of one
/// there are only breaks up to `WEAK`, as the hand could not tell them apart otherwise.
const WEAKEST: f32 = 0.12;
const STRONG: f32 = 0.42;
const ALONE: f32 = 0.012;
const WEAK: f32 = 0.36;
/// The breaks of the ball are drier than those of the heel: factor for their frequency and for their intervals.
const DRIER: f32 = 1.10;
/// Random variation (±) of the frequency of a break, and of the duration and the level of a press.
const UNLIKE: f32 = 0.10;
/// Level in the other hand, as a share: minimum and maximum.
const ACROSS: [f32; 2] = [0.15, 0.25];
/// Duration of the presses in the thinnest snow, relative to deep snow.
const THIN: f32 = 0.55;

/// Waveform of a break: its length and its attack, in oscillations (the attack takes 1 to 2 ms), and its peak before
/// normalization.
const WAVES: f32 = 1.45;
const EDGE: f32 = 0.25;
const TOP: f32 = 0.922;
/// Maximum number of simultaneous breaks: those of two feet, with a reserve.
const MOST: usize = 64;

/// A break that is active or scheduled.
#[derive(Clone, Copy)]
struct Grain {
    /// Frames since the start (negative: not started yet), and oscillations per frame.
    at: i32,
    pace: f32,
    sides: [f32; 2],
}

/// Waveform of a break after `turns` oscillations: a short, smooth attack and a decay.
fn wave(turns: f32) -> f32 {
    let up = if turns < EDGE { 0.5 - 0.5 * (PI * turns / EDGE).cos() } else { 1.0 };
    up * (0.5 + 0.5 * (PI * turns / WAVES).cos()) * (TAU * turns).sin() / TOP
}

/// How a type of snow is compressed with the feel "clear": the noise of one press (hiss.rs).
#[derive(Clone, Copy)]
struct Snow {
    /// Frequency at the crest and at the end (Hz).
    hz: [f32; 2],
    /// Level at the crest relative to that of the gait, and duration relative to that of the gait.
    loud: f32,
    long: f32,
}
/// Fresh snow; snow trodden by feet or wheels; and slush.
const FRESH: Snow = Snow { hz: [215.0, 160.0], loud: 1.80, long: 0.80 };
const FIRM: Snow = Snow { hz: [242.0, 198.0], loud: 2.00, long: 0.42 };
const SLUSH: Snow = Snow { hz: [172.0, 128.0], loud: 1.45, long: 0.70 };
/// Share of a press in which the noise rises: for a footstep, whose weight is applied gradually, and for a fall.
const RISES: [f32; 2] = [0.38, 0.10];
/// Lowest factor by which the level varies, the mean time between two changes, and the time constant of a change (s).
const BREAKS: (f32, [f32; 2]) = (0.10, [0.012, 0.0025]);
/// Duration and level of a press relative to the usual ones, in the thinnest and in the deepest snow. Trodden snow does
/// not yield any further: the duration does not depend on its depth, and the level is `HELD`.
const SINKS: [f32; 2] = [0.35, 1.33];
const MUCH: [f32; 2] = [0.70, 1.04];
const HELD: f32 = 0.95;
/// Gain per gait. Sneaking is raised compared with the other feels, as it would not be perceptible otherwise.
const LIFTS: [f32; 4] = [1.45, 1.0, 1.0, 1.0];

impl Under {
    /// The type of snow; and the duration and the level of a press into it, relative to those in snow of the usual
    /// depth.
    fn breaks(&self) -> (Snow, f32, f32) {
        let is = if self.trodden { FIRM } else { FRESH }.to(SLUSH, self.wet.clamp(0.0, 1.0));
        let deep = self.deep.min(1.0);
        let (long, much) = if self.trodden { (1.0, HELD) } else { (mix(SINKS, deep), mix(MUCH, deep)) };
        (is, is.long * long, is.loud * much)
    }

    /// Share of an impact on hard ground that is left in this snow.
    pub(super) fn softens(&self) -> f32 {
        1.0 - if self.trodden { GIVES[1] } else { GIVES[0] } * self.deep.clamp(0.0, 1.0)
    }
}
/// Share of an impact that the deepest snow absorbs, fresh and trodden.
const GIVES: [f32; 2] = [0.60, 0.30];

impl Snow {
    /// Interpolates between this type of snow and `to`.
    fn to(self, to: Snow, part: f32) -> Snow {
        let of = |a: f32, b: f32| mix([a, b], part);
        Snow { hz: [of(self.hz[0], to.hz[0]), of(self.hz[1], to.hz[1])], loud: of(self.loud, to.loud), long: of(self.long, to.long) }
    }
}

/// All breaks that are active or scheduled. Used on the audio thread.
pub(super) struct Crunch {
    dice: Dice,
    like: Like,
    grains: [Option<Grain>; MOST],
    /// Number of `grains` in use.
    left: usize,
    /// The presses with the feel "clear".
    anew: Hiss,
}

impl Crunch {
    pub(super) const fn new(seed: u64) -> Self {
        Self { dice: Dice(seed | 1), like: LIKE, grains: [None; MOST], left: 0, anew: Hiss::coarse(!seed, BREAKS.0, BREAKS.1) }
    }

    /// Starts a footstep in snow of this amount (0 to 1).
    pub(super) fn begin(&mut self, step: &Step, snow: f32) {
        if !(snow > 0.0 && step.hard > 0.0) {
            return;
        }
        let snow = snow.min(1.0);
        let feel = feel(step.gait);
        let usual = [SNEAK, WALK, JOG, SPRINT][step.gait as usize];
        // The less snow, the weaker and the shorter the presses.
        let loud = feel.loud * (step.hard / usual).clamp(HARDER[0], HARDER[1]) * snow.sqrt();
        let deep = mix([THIN, 1.0], snow);
        let mut after = step.after;
        if feel.heel > 0.0 {
            self.press(step.right, after, feel.heel * deep, loud * feel.part, 1.0, feel.close);
            after += mix(feel.later, self.dice.roll());
        }
        self.press(step.right, after, feel.ball * deep, loud, DRIER, DRIER * feel.close);
    }

    /// As [`Crunch::begin`], for the feel "clear": the step contains the depth of the snow and whether it is trodden;
    /// `wet` is its wetness (0 to 1).
    pub(super) fn breaks(&mut self, step: &Step, wet: f32) {
        if !(step.deep > 0.0 && step.hard > 0.0) {
            return;
        }
        let feel = feel(step.gait);
        let usual = [SNEAK, WALK, JOG, SPRINT][step.gait as usize];
        let loud = feel.loud * LIFTS[step.gait as usize] * (step.hard / usual).clamp(HARDER[0], HARDER[1]);
        let (snow, side) = (Under { deep: step.deep, trodden: step.trodden, wet }, if step.right { 1.0 } else { -1.0 });
        let mut after = step.after;
        if feel.heel > 0.0 {
            self.sinks(&snow, after, feel.heel, loud * feel.part, side, false);
            after += mix(feel.later, self.dice.roll());
        }
        self.sinks(&snow, after, feel.ball, loud, side, false);
    }

    /// A foot or another part of the body sinks into this snow, `after` seconds from now. `long` and `loud`: duration
    /// (s) and peak level for snow of the usual depth; `side`: -1 = left, 1 = right; `falls`: the full weight is
    /// applied at once.
    pub(super) fn sinks(&mut self, snow: &Under, after: f32, long: f32, loud: f32, side: f32, falls: bool) {
        if snow.deep > 0.0 && loud > 0.0 {
            let (is, longer, much) = snow.breaks();
            self.gives(after, long * longer, loud * much, &is, side, falls);
        }
    }

    /// Schedules the noise of one press.
    fn gives(&mut self, after: f32, long: f32, loud: f32, is: &Snow, side: f32, falls: bool) {
        let (long, loud, high) = (long * self.unlike(), loud * self.unlike(), self.unlike());
        self.anew.swell(Swell { after, long, rises: RISES[usize::from(falls)], hz: is.hz.map(|hz| hz * high), loud: hands(side).map(|part| part * loud) });
    }

    /// Starts a footstep in a puddle, without any breaks: the impact of the sole on the water, and the water that is
    /// displaced and flows back, all of it low and smooth, followed by a few drops. `gain`: strength relative to 100%.
    pub(super) fn splash(&mut self, step: &Step, gain: f32) {
        let i = step.gait as usize;
        let loud = SPLASHES[i] * (step.hard / [SNEAK, WALK, JOG, SPRINT][i]).clamp(HARDER[0], HARDER[1]) * gain;
        let quick = [1.15, 1.0, 0.85, 0.75][i];
        // The impact; the displaced water; and its return.
        for (after, hz, part) in [(0.0, 74.0, 1.0), (0.034, 58.0, 0.55), (0.105, 50.0, 0.80), (0.138, 60.0, 0.35)] {
            let (at, hz, is) = (after * quick * self.unlike(), hz * self.unlike(), loud * part * self.unlike());
            self.touch(step.after + at, hz, is, step.right);
        }
        let mut at = 0.150 * quick;
        for part in [0.30, 0.20, 0.13] {
            at += 0.020 + 0.035 * self.dice.roll();
            let (hz, is) = (120.0 + 30.0 * self.dice.roll(), loud * part * self.unlike());
            self.touch(step.after + at, hz, is, step.right);
        }
    }

    /// Schedules all breaks of one press at once, so that the result does not depend on the block size.
    fn press(&mut self, right: bool, after: f32, long: f32, loud: f32, higher: f32, apart: f32) {
        let long = long * self.unlike();
        let loud = loud * self.unlike();
        // Time of the strongest break, which is close to the maximum weight; and the time of the last strong one.
        let mut most = Some(long * mix([0.28, 0.50], self.dice.roll()));
        let (mut at, mut last) = (0.003 * self.dice.roll(), -1.0);
        loop {
            let x = at / long;
            let luck = if most.is_some_and(|most| at >= most) {
                most = None;
                1.0
            } else {
                // Few strong breaks, many weak ones.
                let luck = WEAKEST + (0.95 - WEAKEST) * self.dice.roll().powf(self.like.few);
                // The strongest break is isolated on both sides, also from the breaks before it.
                let near = at - last < ALONE || most.is_some_and(|most| most - at < ALONE);
                if near { luck.min(WEAK * (0.6 + 0.4 * self.dice.roll())) } else { luck }
            };
            if luck > STRONG {
                last = at;
            }
            // The stronger a break, the lower its frequency, as with a larger piece.
            let hz = (mix(self.like.hz, luck.sqrt()) * higher * self.unlike()).clamp(90.0, 190.0);
            if at + WAVES / hz > long {
                return;
            }
            let is = if luck == 1.0 { loud } else { loud * luck * swell(x) };
            self.touch(after + at, hz, is, right);
            at += self.gap(x, apart);
        }
    }

    /// Interval to the next break (s) at the position `x` of a press (0 to 1). `apart`: factor for the average
    /// interval.
    fn gap(&mut self, x: f32, apart: f32) -> f32 {
        let [first, thick, last] = self.like.gaps;
        let mean = if x < MIDDLE { mix([first, thick], x / MIDDLE) } else { mix([thick, last], (x - MIDDLE) / (1.0 - MIDDLE)) };
        (GAPS[0] + self.dice.gap() * (mean * apart - GAPS[0]).max(0.0)).min(GAPS[1])
    }

    /// Random factor of 1 ± [`UNLIKE`].
    fn unlike(&mut self) -> f32 {
        1.0 + UNLIKE * (2.0 * self.dice.roll() - 1.0)
    }

    /// Schedules one break, `after` seconds from now. The polarity is random, so that successive breaks do not add up
    /// to a longer wave.
    fn touch(&mut self, after: f32, hz: f32, loud: f32, right: bool) {
        let loud = if self.dice.roll() < 0.5 { loud } else { -loud };
        let over = loud * mix(ACROSS, self.dice.roll());
        let sides = if right { [over, loud] } else { [loud, over] };
        // Without a free slot, the break is omitted: active ones are never cut off.
        if let Some(to) = self.grains.iter_mut().find(|g| g.is_none()) {
            *to = Some(Grain { at: -((after * RATE) as i32), pace: hz / RATE, sides });
            self.left += 1;
        }
    }

    /// Level of the strongest break that is active or starts within `frames`, with the feel "clear" (for order.rs).
    pub(super) fn soon(&self, frames: i32) -> f32 {
        self.anew.soon(frames)
    }

    /// Adds the breaks to `block`, multiplied by `gain`. Without any, the block is not modified.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], gain: f32) {
        self.anew.add(block, gain);
        if self.left == 0 {
            return;
        }
        for slot in &mut self.grains {
            let Some(grain) = slot else { continue };
            let from = grain.at;
            grain.at += block.len() as i32;
            let long = (WAVES / grain.pace) as i32;
            for (i, frame) in (from..long).zip(block.iter_mut()).skip(usize::try_from(-from).unwrap_or(0)) {
                let x = wave(i as f32 * grain.pace) * gain;
                *frame = [frame[0] + x * grain.sides[0], frame[1] + x * grain.sides[1]];
            }
            if grain.at >= long {
                *slot = None;
                self.left -= 1;
            }
        }
    }
}

/// Share of the player's weight on the foot at position `x` of a press (0 to 1).
fn swell(x: f32) -> f32 {
    let of = |part: f32| 0.5 - 0.5 * (PI * part).cos();
    if x < MIDDLE { mix([SWELLS[0], 1.0], of(x / MIDDLE)) } else { mix([1.0, SWELLS[1]], of((x - MIDDLE) / (1.0 - MIDDLE))) }
}

#[cfg(test)]
mod tests {
    use super::super::feet::tests::above;
    use super::*;

    const ALL: [(Gait, f32); 4] = [(Sneak, SNEAK), (Walk, WALK), (Jog, JOG), (Sprint, SPRINT)];

    fn step(gait: Gait) -> Step {
        Step { right: false, gait, hard: ALL[gait as usize].1, after: 0.0, wet: false, on: Default::default(), stair: Default::default(), deep: 1.0, trodden: false }
    }

    /// `n` steps of the left foot, each in a signal of 0.5 s.
    fn steps(like: Like, gait: Gait, snow: f32, n: usize) -> Vec<Vec<[f32; 2]>> {
        let mut crunch = Crunch { like, ..Crunch::new(77) };
        let one = |_| {
            let mut all = vec![[0.0; 2]; 24_000];
            crunch.begin(&step(gait), snow);
            crunch.add(&mut all, 1.0);
            assert_eq!(crunch.left, 0);
            all
        };
        (0..n).map(one).collect()
    }

    fn own(of: &[[f32; 2]]) -> Vec<f32> {
        of.iter().map(|f| f[0]).collect()
    }

    /// The value below which the share `part` of all values lies.
    fn of(mut all: Vec<f32>, part: f32) -> f32 {
        all.sort_by(f32::total_cmp);
        all[((all.len() - 1) as f32 * part) as usize]
    }

    /// Time from the first to the last sample above a twentieth of the peak (ms).
    fn length(of: &[f32]) -> f32 {
        let least = of.iter().fold(0.0f32, |a, x| a.max(x.abs())) / 20.0;
        let at = |x: &f32| x.abs() > least;
        (of.iter().rposition(at).unwrap() - of.iter().position(at).unwrap()) as f32 / 48.0
    }

    /// RMS level over 6 ms, every millisecond.
    fn hull(of: &[f32]) -> Vec<f32> {
        let window: Vec<f32> = (0..288).map(|i| 0.5 - 0.5 * (TAU * i as f32 / 288.0).cos()).collect();
        of.windows(288).step_by(48).map(|w| (w.iter().zip(&window).map(|(x, w)| x * x * w).sum::<f32>() / 144.0).sqrt()).collect()
    }

    /// Normalized autocorrelation at the lag `later`.
    fn alike(of: &[f32], later: usize) -> f32 {
        let same: f32 = of.iter().map(|x| x * x).sum();
        of.iter().zip(&of[later..]).map(|(a, b)| a * b).sum::<f32>() / same
    }

    /// The same for the envelope, at lags of 6 to 40 ms. The influence of the player's weight, which changes far more
    /// slowly, is removed.
    fn rhythm(of: &[f32]) -> Vec<f32> {
        let hull = hull(of);
        let from = hull.iter().position(|x| *x > 1e-4).unwrap();
        let to = hull.iter().rposition(|x| *x > 1e-4).unwrap();
        let hull = &hull[from..=to];
        let quick: Vec<f32> = (0..hull.len()).map(|i| {
            let by = &hull[i.saturating_sub(15)..hull.len().min(i + 16)];
            hull[i] - by.iter().sum::<f32>() / by.len() as f32
        }).collect();
        (6..=40.min(quick.len() - 10)).map(|later| alike(&quick, later)).collect()
    }

    /// A periodic sequence for comparison: one break every `gap` seconds, all with the same level.
    fn machine(gap: f32) -> Vec<f32> {
        let mut crunch = Crunch::new(3);
        (0..20).for_each(|i| crunch.touch(i as f32 * gap, 130.0, 0.15, false));
        let mut all = vec![[0.0; 2]; 24_000];
        crunch.add(&mut all, 1.0);
        own(&all)
    }

    /// Measured properties of one type of footstep.
    #[derive(Debug)]
    struct Told {
        breaks: f32,
        /// 10th, 50th and 90th percentile over the steps.
        long: [f32; 3],
        peak: [f32; 3],
        high: [f32; 2],
        /// Intervals between the breaks: average (ms), and standard deviation relative to it.
        gap: f32,
        unlike: f32,
        /// Maximum autocorrelation of the envelope: 50th and 90th percentile over the steps; and the maximum for the
        /// average of all steps.
        rhythm: [f32; 2],
        together: f32,
        /// Maximum autocorrelation of the signal itself at a lag of one period of 90 to 190 Hz. 1: a tone.
        tone: f32,
        /// Number of breaks with at least a third of the strongest level; and the share of the strongest one in the
        /// total energy.
        strong: f32,
        knock: f32,
        /// How far the level decreases between the breaks: 10th percentile of the envelope relative to the 90th, in the
        /// middle of a step.
        between: f32,
    }

    fn told(like: Like, gait: Gait, snow: f32) -> Told {
        const N: usize = 120;
        let mut crunch = Crunch { like, ..Crunch::new(77) };
        let mut gaps = Vec::new();
        for _ in 0..N {
            // The breaks of a single press, in the order of time.
            crunch.press(false, 0.0, feel(gait).ball, 1.0, DRIER, DRIER * feel(gait).close);
            let mut at: Vec<f32> = crunch.grains.iter().flatten().map(|g| -g.at as f32 / 48.0).collect();
            at.sort_by(f32::total_cmp);
            gaps.extend(at.windows(2).map(|w| w[1] - w[0]));
            (crunch.grains, crunch.left) = ([None; MOST], 0);
        }
        let mean = gaps.iter().sum::<f32>() / gaps.len() as f32;
        let unlike = (gaps.iter().map(|g| (g - mean).powi(2)).sum::<f32>() / gaps.len() as f32).sqrt() / mean;
        let (mut breaks, mut strong, mut knock) = (0, 0, 0.0);
        for _ in 0..N {
            crunch.begin(&step(gait), snow);
            breaks += crunch.left;
            let loud: Vec<f32> = crunch.grains.iter().flatten().map(|g| g.sides[0].abs()).collect();
            let most = loud.iter().fold(0.0, |a: f32, x| a.max(*x));
            strong += loud.iter().filter(|x| **x > most / 3.0).count();
            knock += most * most / loud.iter().map(|x| x * x).sum::<f32>() / N as f32;
            (crunch.grains, crunch.left) = ([None; MOST], 0);
        }
        let all: Vec<_> = steps(like, gait, snow, N).iter().map(|s| own(s)).collect();
        let by = |f: &dyn Fn(&[f32]) -> f32| all.iter().map(|s| f(s)).collect::<Vec<f32>>();
        let three = |x: Vec<f32>| [of(x.clone(), 0.1), of(x.clone(), 0.5), of(x, 0.9)];
        let rhythms: Vec<_> = all.iter().map(|s| rhythm(s)).collect();
        let most = |r: &[f32]| r.iter().fold(-1.0f32, |a, x| a.max(*x));
        let least = rhythms.iter().map(|r| r.len()).min().unwrap();
        let mean_of: Vec<f32> = (0..least).map(|i| rhythms.iter().map(|r| r[i]).sum::<f32>() / N as f32).collect();
        // Only for some of the steps, as this calculation is slow.
        let high = |hz| all[..12].iter().map(|s| above(&s[..14_400], hz)).sum::<f32>() / 12.0;
        Told {
            breaks: breaks as f32 / N as f32,
            long: three(by(&length)),
            peak: three(by(&|s| s.iter().fold(0.0, |a: f32, x| a.max(x.abs())))),
            high: [high(250.0), high(400.0)],
            strong: strong as f32 / N as f32,
            knock,
            gap: mean,
            unlike,
            rhythm: [0.5, 0.9].map(|part| of(rhythms.iter().map(|r| most(r)).collect(), part)),
            together: most(&mean_of),
            tone: of(by(&|s| (253..533).step_by(8).map(|later| alike(s, later)).fold(-1.0, f32::max)), 0.5),
            between: of(by(&|s| {
                let hull: Vec<f32> = hull(s).into_iter().filter(|x| *x > 1e-4).collect();
                let middle = hull[hull.len() / 5..hull.len() * 4 / 5].to_vec();
                of(middle.clone(), 0.1) / of(middle, 0.9)
            }), 0.5),
        }
    }

    #[test]
    #[ignore = "only prints values"]
    fn numbers() {
        let gaps = LIKE.gaps;
        for (name, like) in [
            ("chosen", LIKE),
            ("lower", Like { hz: [120.0, 92.0], ..LIKE }),
            ("higher", Like { hz: [190.0, 140.0], ..LIKE }),
            ("thicker", Like { gaps: gaps.map(|g| g * 0.72), ..LIKE }),
            ("thinner", Like { gaps: gaps.map(|g| g * 1.45), ..LIKE }),
            ("fewer strong", Like { few: 3.0, ..LIKE }),
        ] {
            for (gait, _) in ALL {
                println!("{name} {gait:?}: {:.3?}", told(like, gait, 1.0));
            }
        }
        for gap in [0.007, 0.010, 0.014] {
            let one = machine(gap);
            println!("machine {gap}: {:.2} {:.2}", rhythm(&one).iter().fold(0.0f32, |a, x| a.max(*x)), (253..533).map(|l| alike(&one, l)).fold(0.0, f32::max));
        }
    }

    /// A step lasts 160 to 260 ms while walking and 80 to 140 ms while sprinting (above a twentieth of its peak). After
    /// that the signal is 0, well before the next step of the same foot. In thin snow, a step is shorter and weaker.
    #[test]
    fn it_lasts_as_long_as_the_foot_presses() {
        for (gait, long, peak) in [
            (Sneak, 160.0..260.0, 0.05..0.08),
            (Walk, 160.0..260.0, 0.12..0.18),
            (Jog, 100.0..175.0, 0.185..0.255),
            (Sprint, 80.0..140.0, 0.235..0.325),
        ] {
            let of = |snow| {
                let all: Vec<_> = steps(LIKE, gait, snow, 200).iter().map(|s| own(s)).collect();
                assert!(all.iter().all(|s| s[270 * 48..].iter().all(|x| *x == 0.0)));
                let long: Vec<f32> = all.iter().map(|s| length(s)).collect();
                let peak: Vec<f32> = all.iter().map(|s| s.iter().fold(0.0, |a: f32, x| a.max(x.abs()))).collect();
                [long, peak].map(|x| [of(x.clone(), 0.05), of(x.clone(), 0.5), of(x, 0.95)])
            };
            let (deep, thin) = (of(1.0), of(0.2));
            println!("{gait:?}: {:.0?} ms, up to {:.3?}; in thin snow {:.0?}, {:.3?}", deep[0], deep[1], thin[0], thin[1]);
            assert!(long.contains(&deep[0][0]) && long.contains(&deep[0][2]), "{gait:?}: {deep:?}");
            assert!(peak.contains(&deep[1][0]) && peak.contains(&deep[1][2]), "{gait:?}: {deep:?}");
            assert!(thin[0][1] < deep[0][1] * 0.85 && (0.35..0.6).contains(&(thin[1][1] / deep[1][1])));
        }
    }

    /// Many separate breaks, which are neither a tone nor a single impact. A periodic sequence is detected by the same
    /// measure.
    #[test]
    fn it_crunches_and_does_not_buzz() {
        for (gait, _) in ALL {
            let is = told(LIKE, gait, 1.0);
            println!("{gait:?}: {is:.3?}");
            assert!(is.high[0] < 0.08 && is.high[1] < 0.02, "{gait:?}: it is heard");
            assert!((6.0..14.0).contains(&is.gap) && is.unlike > 0.33, "{gait:?}: the intervals are too regular");
            assert!(is.together < 0.25 && is.rhythm[0] < 0.45 && is.tone < 0.25, "{gait:?}: a rhythm");
            assert!(is.between < 0.25, "{gait:?}: they run into one another");
            assert!(is.strong > 3.5 && is.strong < is.breaks * 0.5 && is.knock < 0.5, "{gait:?}: a knock");
        }
        for gap in [0.010, 0.014] {
            assert!(rhythm(&machine(gap)).iter().any(|x| *x > 0.7), "{gap}");
        }
    }

    /// One push and a smaller opposite one; everything after them is negligible.
    #[test]
    fn a_break_is_one_round_wave() {
        for hz in [90.0f32, 130.0, 190.0] {
            let x: Vec<f32> = (0..=(WAVES / hz * RATE) as usize).map(|i| wave(i as f32 * hz / RATE)).collect();
            let mut pushes = vec![0.0f32];
            for w in x.windows(2) {
                if w[0] * w[1] < 0.0 {
                    pushes.push(0.0);
                }
                let last = pushes.last_mut().unwrap();
                *last = last.max(w[1].abs());
            }
            println!("{hz}: {pushes:.2?}, {:.1} ms", x.len() as f32 / 48.0);
            assert!((pushes[0] - 1.0).abs() < 0.01 && pushes[1] < 0.6 && pushes[2..].iter().all(|p| *p < 0.15));
            // Smooth attack, and 0 at the end.
            let up = x.iter().position(|x| *x > 0.9).unwrap() as f32 / 48.0;
            assert!((0.8..2.5).contains(&up) && x[1] < 0.001 && x.last().unwrap().abs() < 0.001, "{up}");
        }
    }

    #[test]
    fn it_is_felt_on_the_foots_own_side() {
        for right in [false, true] {
            let (mut crunch, mut kinds) = (Crunch::new(5), std::collections::HashSet::new());
            for _ in 0..100 {
                let mut all = [[0.0f32; 2]; 14_400];
                crunch.begin(&Step { right, ..step(Walk) }, 1.0);
                crunch.add(&mut all, 1.0);
                let rms = [0, 1].map(|side| all.iter().map(|f| f[side] * f[side]).sum::<f32>().sqrt());
                let far = rms[usize::from(!right)] / rms[usize::from(right)];
                assert!((0.15..0.25).contains(&far), "{far}");
                kinds.insert(rms[0].to_bits());
            }
            assert!(kinds.len() == 100, "no two alike");
        }
    }

    /// Steps in far quicker succession than in the game: there are enough slots, no click, and the level stays within
    /// the range of the actuators.
    #[test]
    fn feet_on_top_of_each_other_do_not_click() {
        let steepest = |of: &[[f32; 2]]| of.windows(2).fold(0.0, |a: f32, w| a.max((w[1][0] - w[0][0]).abs()).max((w[1][1] - w[0][1]).abs()));
        let one = steps(LIKE, Sprint, 1.0, 100).iter().map(|s| steepest(s)).fold(0.0, f32::max);
        for (every, room) in [(270, 26), (90, 50)] {
            let (mut crunch, mut all, mut most) = (Crunch::new(9), Vec::new(), 0);
            for i in 0..200 {
                let mut block = vec![[0.0; 2]; every * 48];
                crunch.begin(&Step { right: i % 2 == 1, ..step(Sprint) }, 1.0);
                most = most.max(crunch.left);
                crunch.add(&mut block, 1.0);
                all.extend(block);
            }
            let peak = all.as_flattened().iter().fold(0.0, |a: f32, x| a.max(x.abs()));
            println!("one every {every} ms: {most} breaks at once, up to {peak:.3}, steepest {:.4} a frame, one alone {one:.4}", steepest(&all));
            assert!(most < room && peak < 0.5 && steepest(&all) < one * 1.6 && one < 0.03);
        }
    }

    #[test]
    fn it_does_not_go_by_the_blocks() {
        let make = |sizes: &[usize]| {
            let (mut crunch, mut all) = (Crunch::new(21), vec![[0.0f32; 2]; 14_400]);
            crunch.begin(&Step { after: 0.0131, ..step(Walk) }, 0.8);
            let (mut rest, mut sizes) = (&mut all[..], sizes.iter().cycle());
            while !rest.is_empty() {
                let (now, more) = rest.split_at_mut(rest.len().min(*sizes.next().unwrap()));
                crunch.add(now, 1.0);
                rest = more;
            }
            all
        };
        let one = make(&[14_400]);
        assert!(one[..629].iter().all(|f| *f == [0.0; 2]) && one.iter().any(|f| f[0].abs() > 0.05));
        for sizes in [&[1][..], &[441, 7, 64, 1000], &[480]] {
            assert!(make(sizes) == one, "{sizes:?}");
        }
    }

    /// `n` steps of the left foot with the feel "clear", each by itself, for snow of this depth and wetness, trodden or
    /// not.
    fn broken(gait: Gait, deep: f32, trodden: bool, wet: f32, n: usize) -> Vec<Vec<f32>> {
        let mut crunch = Crunch::new(31);
        let one = |_| {
            crunch.breaks(&Step { deep, trodden, ..step(gait) }, wet);
            let mut all = vec![[0.0; 2]; 19_200];
            all.chunks_mut(480).for_each(|block| crunch.add(block, 1.0));
            assert!(crunch.soon(4800) == 0.0 && crunch.left == 0, "it is over");
            own(&all)
        };
        (0..n).map(one).collect()
    }

    /// Depth, trodden, wetness: snow of the usual depth, deeper than the ankles, and very thin; trodden snow; and
    /// slush.
    const SNOWS: [(f32, bool, f32); 5] = [(0.67, false, 0.0), (1.0, false, 0.0), (0.3, false, 0.0), (0.45, true, 0.0), (0.67, false, 1.0)];

    /// For each of [`SNOWS`], the median of 60 steps: duration (ms), frequency (Hz), peak level and energy.
    fn like(gait: Gait) -> [[f32; 4]; 5] {
        SNOWS.map(|(deep, trodden, wet)| {
            let all = broken(gait, deep, trodden, wet, 60);
            let by = |f: &dyn Fn(&[f32]) -> f32| of(all.iter().map(|s| f(s)).collect(), 0.5);
            let energy = |s: &[f32]| s.iter().map(|x| x * x).sum::<f32>().sqrt();
            let high = |s: &[f32]| s.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum::<f32>().sqrt() / energy(s) * RATE / TAU;
            [by(&length), by(&high), by(&|s| s.iter().fold(0.0, |a: f32, x| a.max(x.abs()))), by(&energy)]
        })
    }

    #[test]
    fn each_snow_yields_in_a_way_of_its_own() {
        for gait in [Walk, Jog, Sprint] {
            let all = like(gait);
            println!("{gait:?}: {all:.3?}");
            let [usual, deepest, least, firm, slush] = all;
            assert!(deepest[0] > 1.05 * usual[0] && usual[0] > 1.05 * least[0], "{gait:?}: the deeper, the longer: {all:?}");
            assert!(firm[0] < 0.85 * usual[0] && firm[1] > 1.12 * usual[1], "{gait:?}: trodden it is short and hard: {all:?}");
            assert!(slush[1] < 0.9 * usual[1] && slush[3] < 0.95 * usual[3], "{gait:?}: slush is soft: {all:?}");
            assert!(deepest[3] > 1.10 * usual[3] && usual[3] > 1.1 * least[3], "{gait:?}: the deeper, the more: {all:?}");
        }
    }

    /// In a footstep the weight is applied gradually, in a fall all at once.
    #[test]
    fn a_fall_presses_most_of_it_at_first() {
        let snow = Under { deep: 0.67, trodden: false, wet: 0.0 };
        let parts = |falls: bool| {
            let (mut crunch, mut parts) = (Crunch::new(17), [0.0f32; 2]);
            for _ in 0..60 {
                crunch.sinks(&snow, 0.0, 0.120, 0.2, 0.0, falls);
                let mut all = vec![[0.0; 2]; 9_600];
                crunch.add(&mut all, 1.0);
                assert!(own(&all).iter().all(|x| x.abs() < 0.4) && crunch.anew.rests());
                [&all[..1_500], &all[1_500..]].iter().zip(&mut parts).for_each(|(of, to)| *to += of.iter().map(|x| x[0] * x[0]).sum::<f32>());
            }
            parts[0] / parts[1]
        };
        let [treads, falls] = [parts(false), parts(true)];
        assert!(falls > 2.0 * treads, "{treads} {falls}");
        let mut crunch = Crunch::new(1);
        for (deep, loud) in [(0.0, 0.2), (0.7, 0.0), (f32::NAN, 0.2), (0.7, f32::NAN)] {
            crunch.sinks(&Under { deep, ..snow }, 0.0, 0.120, loud, 0.0, true);
        }
        assert!(crunch.anew.rests());
        // Share of an impact that is left.
        assert_eq!([(0.0, false), (1.0, false), (1.0, true), (9.0, false)].map(|(deep, trodden)| (Under { deep, trodden, wet: 0.0 }.softens() * 100.0).round()), [100.0, 40.0, 70.0, 40.0]);
    }

    /// It is coarse: the level varies strongly from one moment to the next, without a rhythm.
    #[test]
    fn it_is_coarse_and_has_no_rhythm() {
        for (deep, trodden, wet) in SNOWS {
            let (mut varies, mut rhythms) = (vec![], vec![]);
            for one in broken(Walk, deep, trodden, wet, 60) {
                let hull = hull(&one);
                let top = hull.iter().fold(0.0f32, |a, x| a.max(*x));
                let inside: Vec<f32> = hull.iter().copied().filter(|x| *x > 0.03 * top).collect();
                let steps = inside.windows(9).map(|w| (w[8] - w[0]).abs() / w[0].max(w[8])).sum::<f32>() / (inside.len() - 8) as f32;
                varies.push(steps);
                rhythms.push(rhythm(&one).iter().fold(-1.0f32, |a, x| a.max(*x)));
            }
            let (varies, beats) = (of(varies, 0.5), of(rhythms, 0.5));
            println!("{deep} {trodden} {wet}: varies by {varies:.2}, rhythm {beats:.2}");
            assert!(varies > 0.30 && beats < 0.45, "{deep} {trodden} {wet}: {varies} {beats}");
        }
    }

    #[test]
    fn nothing_low_is_under_it_and_nothing_is_heard() {
        use super::super::grain::tests::between;
        for (deep, trodden, wet) in SNOWS {
            let all = broken(Jog, deep, trodden, wet, 8);
            let [low, high] = [(5, 80), (320, 800)].map(|(from, to)| all.iter().map(|s| between(s, from, to)).sum::<f32>() / 8.0);
            assert!(low < 0.08 && high < 0.15, "{deep} {trodden} {wet}: {low} under 80 Hz, {high} over 320");
        }
    }

    #[test]
    fn where_no_snow_lies_nothing_is_done() {
        let mut crunch = Crunch::new(1);
        let mut block = [[-0.0f32; 2]; 480];
        for snow in [0.0, -1.0, f32::NAN] {
            crunch.begin(&step(Walk), snow);
            crunch.add(&mut block, 1.0);
        }
        assert!(crunch.left == 0 && block.as_flattened().iter().all(|x| x.is_sign_negative()));
        // An amount above 1 counts as 1.
        crunch.begin(&step(Walk), f32::INFINITY);
        crunch.add(&mut block, 1.0);
        assert!(crunch.left > 5 && block.as_flattened().iter().all(|x| x.abs() < 0.2));
        // The same with the feel "clear"; NaN has no effect either.
        let mut crunch = Crunch::new(1);
        for (deep, wet) in [(0.0, 0.0), (-1.0, 1.0), (f32::NAN, 0.0), (0.7, f32::NAN)] {
            crunch.breaks(&Step { deep, ..step(Walk) }, wet);
            assert!(crunch.anew.rests(), "{deep} {wet}");
        }
        crunch.breaks(&Step { deep: 9.0, ..step(Sprint) }, 9.0);
        assert!(crunch.soon(4800) < 0.75 && !crunch.anew.rests());
    }
}
