//! Rain as haptic feedback, for which the title mixes almost nothing. Each drop is a single soft pulse, about one wave
//! long. There are many small drops and few large ones; they arrive in gusts, at times several in quick succession,
//! never evenly. In a downpour there are too many to distinguish: these form a low, slowly modulated murmur beneath the
//! larger ones. On a roof everything is duller, denser and more even, and felt in both hands.
//!
//! With the feel "clear" (soft.rs), the drops are short separate taps without a murmur ([`Light`]).
//!
//! The effect is added to the title's output before `Shape`, so that the configured strengths apply to all of it.

use super::LOUDER;
use super::grain::{Grains, Shape};

/// Sample rate (frames per second).
pub(super) const RATE: f32 = 48_000.0;

// All levels refer to the signal at the actuators at a strength of 100%; 1 is their full scale.
/// Peak level of the smallest drops, the average of what is added to it in a drizzle and in a downpour, and the peak
/// level of the largest. Large drops are rare: the distribution is exponential, as for the sizes of real drops.
const SMALLEST: f32 = 0.10;
const ADDS: [f32; 2] = [0.045, 0.075];
const LARGEST: f32 = 0.35;
/// RMS of the murmur in a downpour, on the player and on a roof, and the rain intensity from which it occurs.
const MURMUR: [f32; 2] = [0.070, 0.085];
const MURMURS: [f32; 2] = [0.35, 0.15];

/// Frequency of the smallest and of the largest drops (Hz), on the player and on a roof. The roundest waveform is a
/// third lower.
const PITCH: [[f32; 2]; 2] = [[150.0, 82.0], [126.0, 78.0]];
/// Drops per second in the lightest drizzle and in a downpour, on the player. `ROOF`: factors for their number and
/// their level on a roof; `OPEN`: factor for their number in an open vehicle, which moves into them.
const DROPS: [f32; 2] = [3.0, 22.0];
const ROOF: [f32; 2] = [1.7, 0.75];
const OPEN: f32 = 1.25;
/// Share of the drops that are followed by smaller ones, and the maximum delay of each of these (s).
const BRINGS: f32 = 0.22;
const AFTER: f32 = 0.060;
/// Gust modulation of the rate, on the player and on a roof (1: at times about a factor of e more or less).
const GUSTS: [f32; 2] = [0.55, 0.22];
/// Time scales of the gusts and of the shorter variations within them (s).
const LASTS: [f32; 2] = [3.5, 0.7];

/// Fade time at the beginning, at the end and between two places (s); and the time constant with which the intensity is
/// followed (s).
const FADES: f32 = 0.3;
const FOLLOWS: f32 = 0.8;
/// Frames per step. All parameters are updated once per step; only the drops and the murmur change within it.
pub(super) const STEP: usize = 64;
/// Maximum number of simultaneous drops, including those that have not started yet.
const MOST: usize = 32;
/// Samples per stored waveform.
const WAVE: usize = 256;

/// Parameters of the drops with the feel "clear" (soft.rs): each drop is one grain (grain.rs), a light and short tap.
/// There is no murmur: a downpour consists of more and larger drops, with silence between them.
struct Light {
    /// Peak level of the smallest drops, the average of what is added to it in a drizzle and in a downpour, and the
    /// peak level of the largest.
    smallest: f32,
    adds: [f32; 2],
    largest: f32,
    /// Frequency of the smallest and of the largest drops (Hz): small ones are a high tick, large ones a lower and
    /// softer pulse.
    pitch: [f32; 2],
    /// Drops per second in the lightest drizzle and in a downpour.
    many: [f32; 2],
    /// How far a drop is to one side: at 1, the other hand receives a fifth of its level.
    aside: f32,
}
const LIGHT: Light = Light { smallest: 0.16, adds: [0.040, 0.075], largest: 0.28, pitch: [190.0, 126.0], many: [3.0, 25.0], aside: 1.0 };
/// Speed (m/s) at which an open vehicle meets twice as many drops; and the maximum number of drops per second.
const MEETS: f32 = 20.0;
const DENSEST: f32 = 20.0;
/// Intensity up to which the drops follow the title's; and the one that they reach in a downpour. With more and larger
/// drops than that, a storm would mask everything else that is felt.
const CALM: [f32; 2] = [0.2, 0.4];
/// On a roof: the roof itself vibrates, which is dull and felt in both hands.
const DULL: Light = Light { smallest: 0.11, adds: [0.036, 0.075], largest: 0.26, pitch: [145.0, 104.0], many: [3.2, 18.0], aside: 0.35 };

/// Where the precipitation falls.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub(crate) enum On {
    /// No precipitation, or none at the player's position.
    #[default]
    Nothing,
    /// On foot in the open.
    Player,
    /// In or on a vehicle without a roof above the player.
    Open,
    Roof,
}

/// The present precipitation.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(crate) struct How {
    /// Intensity, from the lightest drizzle (0) to a downpour (1).
    pub hard: f32,
    pub on: On,
    /// Configured strength, multiplied by the share that reaches the player.
    pub strength: f32,
    /// Horizontal speed of the precipitation relative to the player (m/s), from driving or from the wind: the number of
    /// drops or flakes increases with it. 0: standing or walking in still air.
    pub fast: f32,
}

#[derive(Clone, Copy)]
struct Drop {
    /// Position in the waveform (negative: not started yet), and its increment per frame.
    at: f32,
    goes: f32,
    /// Delay in the other hand, in positions of the waveform. Positive: the right hand is later; negative: the left
    /// hand.
    late: f32,
    loud: [f32; 2],
    /// Mix of the two waveforms (0 to 1).
    round: f32,
}

/// Pseudorandom number generator (xorshift).
pub(super) struct Dice(pub(super) u64);

impl Dice {
    /// Uniformly distributed between 0 and 1, both excluded.
    pub(super) fn roll(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 42) as f32 + 0.5) / (1u32 << 22) as f32
    }

    /// Exponentially distributed with a mean of 1, as the intervals between random events are.
    pub(super) fn gap(&mut self) -> f32 {
        -self.roll().ln()
    }

    /// Approximately normally distributed, with a mean of 0 and a standard deviation of 1; the absolute value is below
    /// 3.5.
    pub(super) fn about(&mut self) -> f32 {
        (0..4).map(|_| self.roll() - 0.5).sum::<f32>() * 1.732
    }
}

/// Random signal around 0 that changes smoothly and has no periodicity.
#[derive(Clone, Copy, Default)]
pub(super) struct Wanders([f32; 2]);

impl Wanders {
    /// Advances by one step. `seconds`: time scale of the changes.
    pub(super) fn step(&mut self, dice: &mut Dice, seconds: f32) -> f32 {
        let part = 2.0 * STEP as f32 / (RATE * seconds);
        // Two stages, the second of which smooths the first. The standard deviation of the result is 1.
        self.0[0] += dice.about() * (4.0 * part).sqrt() - self.0[0] * part;
        self.0[1] += (self.0[0] - self.0[1]) * part;
        self.0[1]
    }
}

/// Linear interpolation from `a` to `b`.
pub(super) fn mix([a, b]: [f32; 2], part: f32) -> f32 {
    a + (b - a) * part
}

/// Intensity of the drops for the title's intensity (0 to 1).
fn calmed(hard: f32) -> f32 {
    hard.min(CALM[0]) + (hard - CALM[0]).max(0.0) * (CALM[1] - CALM[0]) / (1.0 - CALM[0])
}

pub(crate) struct Rain {
    dice: Dice,
    /// The two waveforms of a drop; the second one is rounder.
    waves: [[f32; WAVE + 1]; 2],
    drops: [Drop; MOST],
    falls: usize,
    /// Remaining interval until the next drop, relative to the mean interval.
    next: f32,
    /// Fade position (0 to 1), shares of a roof and of an open vehicle (0 to 1), rain intensity, and configured
    /// strength.
    there: f32,
    roof: f32,
    open: f32,
    hard: f32,
    strength: f32,
    gusts: [Wanders; 2],
    side: Wanders,
    breath: Wanders,
    murmur: Murmur,
    /// The drops of the feel "clear", the speed relative to the rain (m/s, smoothed), and whether that feel is active.
    grains: Grains,
    fast: f32,
    pub anew: bool,
    /// Frames left in the current step, and the change of `there` and of the strength per frame.
    left: usize,
    rises: f32,
    grows: f32,
}

/// Low, modulated noise: the sum of many small drops.
#[derive(Default)]
pub(super) struct Murmur {
    pub(super) loud: f32,
    pub(super) grows: f32,
    /// Filter state: four low-pass and two high-pass stages of the first order.
    kept: [[f32; 2]; 6],
    /// Coefficient of the low-pass stages, which determines the upper limit of the frequency range.
    pub(super) up: f32,
}

impl Murmur {
    /// Frequency (Hz) below which the murmur is not perceptible; and its upper limit, on the player and on a roof.
    const FROM: f32 = 38.0;
    const TO: [f32; 2] = [155.0, 130.0];
    /// RMS level at the filter output before any gain, measured: on the player and on a roof.
    const IS: [f32; 2] = [0.0127, 0.0095];

    pub(super) fn add(&mut self, dice: &mut Dice, to: &mut [[f32; 2]]) {
        const DOWN: f32 = std::f32::consts::TAU * Murmur::FROM / RATE;
        let (up, mut kept) = (self.up, self.kept);
        for (i, frame) in (1i32..).zip(to) {
            let loud = self.loud + self.grows * i as f32;
            // One random number for both hands: its two halves are independent of each other.
            dice.roll();
            let noise = [dice.0 as u32 as i32, (dice.0 >> 32) as u32 as i32].map(|n| n as f32 / 4_294_967_296.0);
            for side in 0..2 {
                // A part of the signal is identical in both hands.
                let mut x = noise[side] + 0.5 * noise[1 - side];
                for k in 0..4 {
                    kept[k][side] += (x - kept[k][side]) * up;
                    x = kept[k][side];
                }
                for k in 4..6 {
                    kept[k][side] += (x - kept[k][side]) * DOWN;
                    x -= kept[k][side];
                }
                frame[side] += x * loud;
            }
        }
        self.kept = kept;
    }
}

impl Rain {
    pub(crate) fn new(seed: u64) -> Self {
        // First waveform: fast, smooth attack and one and a half oscillations. Second one: slower attack and one
        // oscillation.
        let wave = |waves: f32, fades: f32, rises: f32| -> [f32; WAVE + 1] {
            let ease = |x: f32| { let x = x.clamp(0.0, 1.0); x * x * (3.0 - 2.0 * x) };
            let edges = |p: f32| ease(p / rises) * ease((1.0 - p) / 0.35);
            let place = |i: usize| i as f32 / WAVE as f32;
            let mut wave = std::array::from_fn(|i| (std::f32::consts::TAU * waves * place(i)).sin() * (-fades * place(i)).exp() * edges(place(i)));
            // Removes the mean, so that the actuator returns to its rest position.
            let part = wave.iter().sum::<f32>() / (0..=WAVE).map(|i| edges(place(i))).sum::<f32>();
            wave.iter_mut().enumerate().for_each(|(i, x)| *x -= part * edges(place(i)));
            let peak = wave.iter().fold(0.0f32, |a, x| a.max(x.abs()));
            wave.map(|x| x / peak)
        };
        Self {
            dice: Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            waves: [wave(1.5, 2.6, 0.16), wave(1.0, 1.2, 0.34)],
            drops: [Drop { at: 0.0, goes: 0.0, late: 0.0, loud: [0.0; 2], round: 0.0 }; MOST],
            falls: 0, next: 0.0, there: 0.0, roof: 0.0, open: 0.0, hard: 0.0, strength: 0.0, gusts: Default::default(),
            side: Wanders::default(), breath: Wanders::default(), murmur: Murmur::default(), left: 0, rises: 0.0, grows: 0.0,
            grains: Grains::new(seed.wrapping_mul(0xA24B_AED4_963E_E407)), fast: 0.0, anew: false,
        }
    }

    /// Adds the rain to `block`. Without rain, the block is not modified.
    pub(crate) fn add(&mut self, block: &mut [[f32; 2]], how: How) {
        let mut rest = block;
        while !rest.is_empty() {
            if self.left == 0 && !self.step(how) {
                return;
            }
            let (now, more) = rest.split_at_mut(rest.len().min(self.left));
            let mut made = [[0.0; 2]; STEP];
            let made = &mut made[..now.len()];
            if self.murmur.loud > 0.0 || self.murmur.grows > 0.0 {
                self.murmur.add(&mut self.dice, made);
                self.murmur.loud += self.murmur.grows * now.len() as f32;
            }
            let waves = &self.waves;
            self.drops[..self.falls].iter_mut().for_each(|drop| drop.add(waves, made));
            self.grains.add(made, 1.0);
            for (i, (to, made)) in (1i32..).zip(now.iter_mut().zip(made)) {
                let there = self.there + self.rises * i as f32;
                let loud = there * there * (3.0 - 2.0 * there) * (self.strength + self.grows * i as f32) / LOUDER;
                *to = [to[0] + made[0] * loud, to[1] + made[1] * loud];
            }
            self.there += self.rises * now.len() as f32;
            self.strength += self.grows * now.len() as f32;
            self.left -= now.len();
            rest = more;
        }
    }

    /// Prepares the next [`STEP`] frames. False: there is nothing to play.
    fn step(&mut self, how: How) -> bool {
        let falls = how.on != On::Nothing && how.strength > 0.0 && how.hard.is_finite();
        self.there = self.there.clamp(0.0, 1.0);
        if self.there < 1e-4 {
            if !falls {
                (self.there, self.falls, self.murmur) = (0.0, 0, Murmur::default());
                self.grains.call_off();
                return false;
            }
            if self.there == 0.0 {
                // A new rainfall starts with the present values, not with the last ones of the previous one.
                (self.hard, self.strength, self.next) = (how.hard.clamp(0.0, 1.0), how.strength, 0.0);
                (self.roof, self.open) = ((how.on == On::Roof).into(), (how.on == On::Open).into());
            }
        }
        const FADE: f32 = STEP as f32 / (RATE * FADES);
        let ramp = |is: f32, to: bool| if to { FADE.min(1.0 - is) } else { -FADE.min(is) };
        self.rises = ramp(self.there, falls) / STEP as f32;
        self.grows = 0.0;
        if falls {
            // Updated only during the rain: in the fade-out, only the level changes.
            self.roof += ramp(self.roof, how.on == On::Roof);
            self.open += ramp(self.open, how.on == On::Open);
            self.hard += (how.hard.clamp(0.0, 1.0) - self.hard) * (STEP as f32 / (RATE * FOLLOWS));
            self.grows = (how.strength - self.strength) * 0.05 / STEP as f32;
            self.fast += (if how.fast > 0.0 { how.fast.min(99.0) } else { 0.0 } - self.fast) * (STEP as f32 / (RATE * FOLLOWS));
        }
        let gust = 0.8 * self.gusts[0].step(&mut self.dice, LASTS[0]) + 0.6 * self.gusts[1].step(&mut self.dice, LASTS[1]);
        let gust = (gust * mix(GUSTS, self.roof)).clamp(-1.2, 1.0);
        let side = (self.side.step(&mut self.dice, 5.0) * 0.12).clamp(-0.25, 0.25);
        let breath = self.breath.step(&mut self.dice, 1.1);
        self.come(gust, side);
        self.murmur(gust, breath);
        self.left = STEP;
        true
    }

    /// Schedules the drops of the next step.
    fn come(&mut self, gust: f32, side: f32) {
        let mut n = 0;
        for i in 0..self.falls {
            if self.drops[i].at - self.drops[i].late.abs() < WAVE as f32 {
                self.drops[n] = self.drops[i];
                n += 1;
            }
        }
        self.falls = n;
        // The murmur represents the drops that cannot be told apart. With the intensity, the drops therefore increase
        // more in size than in number.
        let rate = if self.anew {
            let meets = 1.0 + self.open * (self.fast / MEETS).min(1.0);
            (mix([LIGHT.many, DULL.many].map(|m| mix(m, calmed(self.hard))), self.roof) * meets).min(DENSEST) * gust.exp() / RATE
        } else {
            mix(DROPS, self.hard) * mix([1.0, ROOF[0]], self.roof) * mix([1.0, OPEN], self.open) * gust.exp() / RATE
        };
        let mut at = 0.0;
        while (STEP as f32 - at) * rate > self.next {
            at += self.next / rate;
            self.next = self.dice.gap();
            if self.anew {
                let size = self.dice.gap() * (0.4 * gust).exp();
                self.tap(at, size, side);
                if self.dice.roll() < BRINGS {
                    let [later, part] = [0.25 + 0.75 * self.dice.roll(), 0.35 + 0.4 * self.dice.roll()];
                    self.tap(at + later * AFTER * RATE, size * part, side);
                }
                continue;
            }
            let size = self.dice.gap() * mix(ADDS, self.hard) * (0.4 * gust).exp();
            self.knock(at, SMALLEST + size, side);
            if self.dice.roll() < BRINGS {
                let (mut after, more) = (at, 1 + (self.dice.roll() * 2.5) as usize);
                for _ in 0..more {
                    after += (0.25 + 0.75 * self.dice.roll()) * AFTER * RATE;
                    let part = 0.35 + 0.4 * self.dice.roll();
                    self.knock(after, (SMALLEST + size) * part, side);
                }
            }
        }
        self.next -= (STEP as f32 - at) * rate;
    }

    /// Schedules one drop with the feel "clear", `after` frames from now. `size`: its size relative to the average.
    fn tap(&mut self, after: f32, size: f32, side: f32) {
        let of = if self.dice.roll() < self.roof { &DULL } else { &LIGHT };
        // Larger drops are rarer; the maximum is approached, but never reached.
        let large = 1.0 - (-size * mix(of.adds, calmed(self.hard)) / (of.largest - of.smallest)).exp();
        let loud = mix([of.smallest, of.largest], large);
        let large = large.sqrt();
        let hz = mix(of.pitch, large) * (0.10 * self.dice.about()).exp();
        let shape = if large < 0.5 && of.aside == 1.0 { Shape::Crisp } else { Shape::Round };
        // Each drop has a random position, but always clearly to one side: in the middle it would be felt in both
        // hands.
        let place = 2.0 * (self.dice.roll() + side).clamp(0.0, 1.0) - 1.0;
        self.grains.touch(after / RATE, hz, shape, loud, of.aside * mix([0.65, 1.0], place.abs()) * place.signum());
    }

    /// Schedules one drop, `after` frames from now.
    fn knock(&mut self, after: f32, loud: f32, side: f32) {
        if self.falls == MOST {
            return;
        }
        let loud = loud.min(LARGEST);
        let roof = self.dice.roll() < self.roof;
        let of = usize::from(roof);
        let large = ((loud - SMALLEST) / (LARGEST - SMALLEST)).clamp(0.0, 1.0).sqrt();
        let hz = mix(PITCH[of], large) * (0.16 * self.dice.about()).exp();
        // The waveform contains one and a half oscillations.
        let goes = WAVE as f32 * hz / (1.5 * RATE);
        // A roof vibrates as a whole; a drop on the player lands on one side and is barely perceptible on the other.
        let place = (self.dice.roll() + side).clamp(0.0, 1.0);
        let far = if roof { 0.55 + 0.4 * self.dice.roll() } else { 0.10 + 0.80 * (1.0 - (2.0 * place - 1.0).abs()) };
        let loud = loud * mix([1.0, ROOF[1]], if roof { 1.0 } else { 0.0 });
        let late = (1.0 - far) * 0.003 * RATE * goes;
        let (loud, late) = if place < 0.5 { ([loud, loud * far], late) } else { ([loud * far, loud], -late) };
        let round = if roof { 0.6 + 0.4 * self.dice.roll() } else { 0.7 * self.dice.roll() };
        self.drops[self.falls] = Drop { at: -after * goes, goes, late, loud, round };
        self.falls += 1;
    }

    /// Sets the level of the murmur for the end of the next step.
    fn murmur(&mut self, gust: f32, breath: f32) {
        let from = mix(MURMURS, self.roof);
        let much = if self.anew { 0.0 } else { ((self.hard - from) / (1.0 - from)).clamp(0.0, 1.0) };
        let loud = mix(MURMUR, self.roof) * much.powf(0.7) * (0.35 * gust + 0.22 * breath).clamp(-0.8, 0.45).exp();
        let up = mix(Murmur::TO, self.roof);
        self.murmur.up = std::f32::consts::TAU * up / RATE;
        self.murmur.grows = (loud / mix(Murmur::IS, self.roof) - self.murmur.loud) * 0.1 / STEP as f32;
    }
}

impl Drop {
    fn add(&mut self, waves: &[[f32; WAVE + 1]; 2], to: &mut [[f32; 2]]) {
        let wave = |at: f32| {
            if at <= 0.0 || at >= WAVE as f32 {
                return 0.0;
            }
            let (i, part) = (at as usize, at.fract());
            let of = |w: &[f32; WAVE + 1]| w[i] + (w[i + 1] - w[i]) * part;
            of(&waves[0]) + (of(&waves[1]) - of(&waves[0])) * self.round
        };
        // Delay of the left and of the right hand.
        let late = [(-self.late).max(0.0), self.late.max(0.0)];
        let ends = self.at + self.goes * to.len() as f32;
        if ends > 0.0 {
            for (i, frame) in (1i32..).zip(to) {
                let at = self.at + self.goes * i as f32;
                *frame = [frame[0] + self.loud[0] * wave(at - late[0]), frame[1] + self.loud[1] * wave(at - late[1])];
            }
        }
        self.at = ends;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAYER: fn(f32) -> How = |hard| How { hard, on: On::Player, strength: 1.0, fast: 0.0 };
    const DRY: How = How { hard: 0.0, on: On::Nothing, strength: 1.0, fast: 0.0 };

    /// `seconds` of the effect, at the level of the actuators.
    fn felt(rain: &mut Rain, seconds: f32, how: How) -> Vec<[f32; 2]> {
        let mut all = vec![[0.0; 2]; (seconds * RATE) as usize];
        all.chunks_mut(480).for_each(|block| rain.add(block, how));
        all.iter().map(|f| f.map(|x| x * LOUDER)).collect()
    }

    fn rms(of: &[[f32; 2]]) -> f32 {
        (of.as_flattened().iter().map(|x| x * x).sum::<f32>() / of.as_flattened().len() as f32).sqrt()
    }

    fn peak(of: &[[f32; 2]]) -> f32 {
        of.as_flattened().iter().fold(0.0, |a, x| a.max(x.abs()))
    }

    fn steepest(of: &[[f32; 2]]) -> f32 {
        of.windows(2).fold(0.0, |a, f| a.max((f[1][0] - f[0][0]).abs()).max((f[1][1] - f[0][1]).abs()))
    }

    /// Share of the energy above `hz` (fourth-order filter, so that a small part from below is included).
    fn above(hz: f32, of: &[[f32; 2]]) -> f32 {
        let k = (std::f32::consts::PI * hz / RATE).tan();
        let all = 1.0 + std::f32::consts::SQRT_2 * k + k * k;
        let (a1, a2) = (2.0 * (k * k - 1.0) / all, (1.0 - std::f32::consts::SQRT_2 * k + k * k) / all);
        let mut x = of.to_vec();
        for _ in 0..2 {
            let mut kept = [[0.0f32; 2]; 2];
            for frame in &mut x {
                for side in 0..2 {
                    let raw = frame[side];
                    let y = raw / all + kept[0][side];
                    kept[0][side] = -2.0 * raw / all - a1 * y + kept[1][side];
                    kept[1][side] = raw / all - a2 * y;
                    frame[side] = y;
                }
            }
        }
        (rms(&x) / rms(of)).powi(2)
    }

    /// Envelope per millisecond: the maximum within 8 ms.
    fn hull(of: &[[f32; 2]]) -> Vec<f32> {
        let ms: Vec<f32> = of.chunks(48).map(peak).collect();
        ms.windows(8).map(|w| w.iter().fold(0.0, |a: f32, &x| a.max(x))).collect()
    }

    #[test]
    fn where_none_falls_nothing_is_done() {
        let mut rain = Rain::new(1);
        let mut block = [[0.5, -0.25]; 480];
        for how in [DRY, How { strength: 0.0, ..PLAYER(1.0) }, PLAYER(f32::NAN), How { hard: 1.0, ..DRY }] {
            rain.add(&mut block, how);
            assert!(block == [[0.5, -0.25]; 480] && rain.left == 0);
        }
    }

    /// Nearly all of the energy is below 200 Hz, where it is felt and not heard, and little of it is too low to be
    /// felt.
    #[test]
    fn all_of_it_is_soft() {
        for on in [On::Player, On::Open, On::Roof] {
            for hard in [0.0, 0.1, 0.5, 1.0] {
                let all = felt(&mut Rain::new(5), 40.0, How { on, ..PLAYER(hard) });
                let (high, low) = (above(200.0, &all), 1.0 - above(35.0, &all));
                println!("{on:?} {hard}: {:.1}% above 200 Hz, {:.1}% below 35, peak {:.2}, rms {:.3}", high * 100.0, low * 100.0, peak(&all), rms(&all));
                assert!(high < 0.05 && low < 0.30, "{on:?} {hard}: {high} {low}");
                assert!((0.1..0.75).contains(&peak(&all)));
                assert!(steepest(&all) < 0.012, "{}", steepest(&all));
            }
        }
    }

    /// Few single drops per second in a drizzle, many in a downpour.
    #[test]
    fn the_harder_it_rains_the_more_drops() {
        let drops = |how: How| {
            let hull = hull(&felt(&mut Rain::new(9), 60.0, how));
            // A drop is a maximum of the envelope within 25 ms on both sides, at least 1.6 times as high as the minimum
            // before it.
            (25..hull.len() - 25).filter(|&i| {
                let before = hull[i - 25..i].iter().fold(9.0, |a: f32, &x| a.min(x));
                hull[i] > 0.05 && hull[i] > before * 1.6 && hull[i - 25..i].iter().all(|&x| x < hull[i]) && hull[i..i + 25].iter().all(|&x| x <= hull[i])
            }).count() as f32 / 60.0
        };
        let [drizzle, rain, downpour] = [0.0, 0.5, 1.0].map(|hard| drops(PLAYER(hard)));
        println!("{drizzle:.1}, {rain:.1} and {downpour:.1} a second");
        assert!((1.5..6.0).contains(&drizzle) && (7.0..16.0).contains(&rain) && (11.0..24.0).contains(&downpour) && rain < downpour);
        let loud = |on, hard| (1..5).map(|seed| rms(&felt(&mut Rain::new(seed), 60.0, How { on, ..PLAYER(hard) }))).sum::<f32>();
        assert!(loud(On::Player, 0.0) * 2.0 < loud(On::Player, 0.5) && loud(On::Player, 0.5) * 1.3 < loud(On::Player, 1.0));
        assert!(loud(On::Open, 0.5) > loud(On::Player, 0.5) && loud(On::Roof, 0.5) > loud(On::Player, 0.5));
    }

    #[test]
    fn a_downpour_murmurs_and_a_drizzle_does_not() {
        for (on, is) in [(On::Player, MURMUR[0]), (On::Roof, MURMUR[1])] {
            let mut rain = Rain::new(3);
            // Without the drops.
            let mut all = vec![[0.0; 2]; 60 * 48_000];
            for block in all.chunks_mut(STEP) {
                rain.add(block, How { on, ..PLAYER(1.0) });
                rain.falls = 0;
            }
            // The drops that start within a step are still included in it.
            let loud = rms(&all[48_000..]) * LOUDER;
            println!("{on:?}: {loud:.4}, meant to be {is}: {:.1}% above 200 Hz, {:.1}% below 35", above(200.0, &all) * 100.0, 100.0 - above(35.0, &all) * 100.0);
            assert!((loud / is - 1.0).abs() < 0.15, "{on:?}: {loud}, not {is}");
        }
        let mut rain = Rain::new(3);
        felt(&mut rain, 5.0, PLAYER(0.2));
        assert_eq!(rain.murmur.loud, 0.0);
    }

    /// Neither the drops nor the murmur have a periodicity.
    #[test]
    fn it_has_no_rhythm() {
        for how in [PLAYER(0.3), PLAYER(1.0), How { on: On::Roof, ..PLAYER(1.0) }] {
            let hull = hull(&felt(&mut Rain::new(11), 60.0, how));
            let mean = hull.iter().sum::<f32>() / hull.len() as f32;
            let like = |later: usize| hull.iter().zip(&hull[later..]).map(|(a, b)| (a - mean) * (b - mean)).sum::<f32>();
            let whole = like(0);
            // Because of the gusts, the autocorrelation decreases with the lag. A periodicity would increase it again
            // at larger lags.
            let (mut least, mut most) = (like(60), 0.0f32);
            for like in (60..1000).map(like) {
                least = least.min(like);
                most = most.max((like - least) / whole);
            }
            println!("{how:?}: {most:.2}");
            assert!(most < 0.12, "{how:?}: {most}");
        }
    }

    /// The output does not depend on the block size.
    #[test]
    fn it_does_not_go_by_the_blocks() {
        let make = |sizes: &[usize]| {
            let (mut rain, mut all) = (Rain::new(21), vec![[0.0f32; 2]; 96_000]);
            let (mut rest, mut sizes) = (&mut all[..], sizes.iter().cycle());
            while !rest.is_empty() {
                let (now, more) = rest.split_at_mut(rest.len().min(*sizes.next().unwrap()));
                rain.add(now, PLAYER(0.8));
                rest = more;
            }
            all
        };
        let one = make(&[480]);
        for sizes in [&[1][..], &[441, 7, 64, 1000], &[4800]] {
            assert!(make(sizes).iter().zip(&one).all(|(a, b)| (a[0] - b[0]).abs() + (a[1] - b[1]).abs() < 5e-5), "{sizes:?}");
        }
    }

    /// Going indoors, getting into a car and out of it, a change of the strength: no click, and silence shortly after
    /// the last end.
    #[test]
    fn it_comes_and_goes_softly() {
        let mut rain = Rain::new(33);
        let still = steepest(&felt(&mut rain, 20.0, PLAYER(1.0)));
        for how in [How { on: On::Roof, ..PLAYER(1.0) }, PLAYER(0.0), How { strength: 2.0, ..PLAYER(1.0) }, PLAYER(1.0), How { on: On::Open, ..PLAYER(0.2) }, PLAYER(1.0)] {
            for _ in 0..8 {
                let now = steepest(&[felt(&mut rain, 0.41, how), felt(&mut rain, 0.13, DRY)].concat());
                assert!(now < still * 2.2, "{how:?}: {now}, else {still}");
            }
        }
        felt(&mut rain, 0.4, PLAYER(1.0));
        let ends = felt(&mut rain, 0.5, DRY);
        assert!(peak(&ends[..9600]) > 0.02 && peak(&ends[15_000..]) == 0.0 && rain.left == 0);
        // The effect starts again.
        assert!(rms(&felt(&mut rain, 2.0, PLAYER(1.0))) > 0.02);
    }

    fn anew(seed: u64) -> Rain {
        let mut rain = Rain::new(seed);
        rain.anew = true;
        rain
    }

    /// Share of the time during which the left hand has a signal.
    fn busy(of: &[[f32; 2]]) -> f32 {
        of.chunks(48).filter(|ms| ms.iter().any(|x| x[0].abs() > 0.01)).count() as f32 * 48.0 / of.len() as f32
    }

    /// With the feel "clear", even a downpour consists of single drops with silence for at least half of the time. With
    /// the other feels it is a continuous murmur.
    #[test]
    fn the_newest_rain_is_single_drops() {
        for (on, hard, most) in [(On::Player, 0.2, 0.10), (On::Player, 1.0, 0.45), (On::Open, 1.0, 0.45), (On::Roof, 1.0, 0.50)] {
            let how = How { on, ..PLAYER(hard) };
            let [now, was] = [felt(&mut anew(5), 40.0, how), felt(&mut Rain::new(5), 40.0, how)];
            println!("{on:?} {hard}: something in {:.0}% of the time, it was {:.0}%; peak {:.2}, it was {:.2}; rms {:.4}, it was {:.4}", busy(&now) * 100.0, busy(&was) * 100.0, peak(&now), peak(&was), rms(&now), rms(&was));
            assert!(busy(&now) < most && (hard < 1.0 || busy(&was) > 0.95), "{on:?} {hard}: {} {}", busy(&now), busy(&was));
        }
    }

    /// At the same configured strength, a drizzle is slightly stronger with the feel "clear" than with the others, as each
    /// of its drops has to be perceptible. A downpour is much weaker: it has no murmur, and hardly more and larger drops
    /// than a moderate rain.
    #[test]
    fn the_newest_rain_is_not_stronger_than_it_was() {
        for on in [On::Player, On::Open, On::Roof] {
            for hard in [0.0, 0.1, 0.3, 0.5, 0.8, 1.0] {
                // 95th percentile of the level in one hand, measured over 100 ms.
                let loud = |anew: bool| {
                    let mut rain = Rain::new(5);
                    rain.anew = anew;
                    let of = felt(&mut rain, 60.0, How { on, strength: crate::settings::RAIN_IS, ..PLAYER(hard) });
                    let mut all = super::super::felt::levels(&of.iter().map(|x| x[0]).collect::<Vec<_>>(), 100);
                    all.sort_by(f32::total_cmp);
                    all[all.len() * 95 / 100]
                };
                let (now, was) = (loud(true), loud(false));
                println!("{on:?} {hard}: {now:.1} dB, it was {was:.1}");
                assert!(now < was + if hard < 0.2 { 3.8 } else { 1.0 } && (6.0..=11.0).contains(&now) || hard == 0.0 && (5.0..6.0).contains(&now), "{on:?} {hard}: {now} {was}");
            }
        }
    }

    /// Every drop is perceptible, and the largest is no stronger than a footstep while sprinting.
    #[test]
    fn the_smallest_drop_is_felt() {
        for (roof, least) in [(0.0, 11.0), (1.0, 9.5)] {
            let drop = |size: f32| {
                let each = (1..40).map(|seed| {
                    let mut rain = anew(seed);
                    (rain.roof, rain.hard) = (roof, 0.5);
                    rain.tap(0.0, size, 0.0);
                    let mut all = vec![[0.0; 2]; 1920];
                    rain.grains.add(&mut all, crate::settings::RAIN_IS);
                    super::super::felt::best(&all)
                });
                let mut each: Vec<f32> = each.collect();
                each.sort_by(f32::total_cmp);
                each[each.len() / 2]
            };
            let [small, usual, large] = [0.0, 0.7, 6.0].map(drop);
            println!("roof {roof}: {small:.1}, {usual:.1} and {large:.1} dB");
            assert!(small > least && usual > small + 1.0 && large > usual + 2.0 && large < 22.5, "{roof}: {small} {usual} {large}");
        }
    }

    /// A small drop is a high tick in one hand, a large one is lower and longer; on a roof all drops are dull and felt
    /// in both hands.
    #[test]
    fn small_drops_are_higher_than_large_ones() {
        let drop = |roof: f32, size: f32| -> [f32; 4] {
            let each: Vec<[f32; 4]> = (1..60).map(|seed| {
                let mut rain = anew(seed);
                (rain.roof, rain.hard) = (roof, 1.0);
                rain.tap(0.0, size, 0.0);
                let mut all = vec![[0.0; 2]; 1920];
                rain.grains.add(&mut all, 1.0);
                let hand = usize::from(all.iter().map(|x| x[1].abs()).fold(0.0, f32::max) > all.iter().map(|x| x[0].abs()).fold(0.0, f32::max));
                let own: Vec<f32> = all.iter().map(|x| x[hand]).collect();
                let (top, other) = (own.iter().fold(0.0f32, |a, x| a.max(x.abs())), all.iter().fold(0.0f32, |a, x| a.max(x[1 - hand].abs())));
                let turns = own.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0) && w[0].abs().max(w[1].abs()) > 0.0).count();
                let long = own.iter().rposition(|x| x.abs() > 0.05 * top).unwrap() as f32 / 48.0;
                [top, long, other / top, turns as f32]
            }).collect();
            [0, 1, 2, 3].map(|k| each.iter().map(|e| e[k]).sum::<f32>() / each.len() as f32)
        };
        let [small, large, dull, heavy] = [drop(0.0, 0.1), drop(0.0, 5.0), drop(1.0, 0.1), drop(1.0, 5.0)];
        println!("small {small:.3?}, large {large:.3?}; on a roof {dull:.3?} and {heavy:.3?}: how high, ms, in the other hand");
        assert!(large[0] > 1.5 * small[0] && large[1] > 1.5 * small[1] && small[1] < 6.5 && large[1] < 13.0);
        assert!(dull[1] > 1.4 * small[1] && heavy[1] > 1.2 * large[1] && small[2] < 0.5 && dull[2] > 0.7);
    }

    /// Any block size, entering and leaving a shelter, a change of the feel during the rain: no click, and silence at
    /// the end.
    #[test]
    fn the_newest_rain_comes_and_goes_softly_too() {
        let make = |sizes: &[usize]| {
            let (mut rain, mut all) = (anew(21), vec![[0.0f32; 2]; 96_000]);
            let (mut rest, mut sizes) = (&mut all[..], sizes.iter().cycle());
            while !rest.is_empty() {
                let (now, more) = rest.split_at_mut(rest.len().min(*sizes.next().unwrap()));
                rain.add(now, PLAYER(0.8));
                rest = more;
            }
            all
        };
        let one = make(&[480]);
        for sizes in [&[1][..], &[441, 7, 64, 1000], &[4800]] {
            assert!(make(sizes).iter().zip(&one).all(|(a, b)| (a[0] - b[0]).abs() + (a[1] - b[1]).abs() < 5e-5), "{sizes:?}");
        }
        let mut rain = anew(33);
        let still = steepest(&felt(&mut rain, 20.0, PLAYER(1.0)));
        for how in [How { on: On::Roof, ..PLAYER(1.0) }, PLAYER(0.0), PLAYER(1.0), How { on: On::Open, fast: 30.0, ..PLAYER(0.2) }, PLAYER(1.0)] {
            for turn in 0..8 {
                rain.anew = turn % 3 != 1;
                let now = steepest(&[felt(&mut rain, 0.41, how), felt(&mut rain, 0.13, DRY)].concat());
                assert!(now < still * 1.6, "{how:?}: {now}, else {still}");
            }
        }
        rain.anew = true;
        felt(&mut rain, 0.4, PLAYER(1.0));
        let ends = felt(&mut rain, 0.5, DRY);
        assert!(peak(&ends[15_000..]) == 0.0 && rain.left == 0);
        // An open vehicle at speed meets more drops.
        let drops = |fast: f32| (1..5).map(|seed| busy(&felt(&mut anew(seed), 60.0, How { on: On::Open, fast, ..PLAYER(0.2) }))).sum::<f32>();
        let [stands, drives] = [0.0, 30.0].map(drops);
        assert!(drives > 1.5 * stands && drives < 2.6 * stands, "{stands} {drives}");
    }

    /// Processing time per block.
    #[test]
    fn it_costs_next_to_nothing() {
        for (how, new) in [(PLAYER(0.1), false), (PLAYER(1.0), false), (How { on: On::Roof, ..PLAYER(1.0) }, false), (DRY, false), (PLAYER(1.0), true)] {
            let (mut rain, mut block) = (Rain::new(1), [[0.0; 2]; 480]);
            rain.anew = new;
            let began = std::time::Instant::now();
            (0..5000).for_each(|_| rain.add(std::hint::black_box(&mut block), how));
            let us = began.elapsed().as_secs_f32() * 1e6 / 5000.0;
            println!("{how:?}: {us:.2} us for 10 ms");
            assert!(us < 500.0);
        }
    }
}
