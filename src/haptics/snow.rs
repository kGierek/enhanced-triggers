//! Haptics for falling snow, for which the title has none. Each flake is one soft push without a perceptible onset: it
//! swells, presses on the hand once and releases. Flakes are few, on one side or the other, and never evenly
//! distributed. In heavy snow a faint wind effect is added, only during a gust.
//!
//! The effect is added to the title's output before `Shape`, as the rain is (rain.rs), so that the configured strengths
//! apply to all of it. Snow on a roof has no effect.
//!
//! This is the behaviour up to 0.3.0. The feel "clear" (soft.rs) uses different flakes (flakes.rs); only the start and
//! the end of the snowfall are shared.

use super::LOUDER;
use super::flakes::{COUNTS, Flakes};
use super::rain::{Dice, How, Murmur, On, RATE, STEP, Wanders, mix};

// All levels refer to the signal at the actuators at a strength of 100%; 1 is their full scale.
/// Peak level of the smallest flakes, the average of what is added to it in light and in heavy snow, and the peak level
/// of the largest.
const SMALLEST: f32 = 0.075;
const ADDS: [f32; 2] = [0.024, 0.034];
const LARGEST: f32 = 0.18;
/// Level in the other hand, as a share: minimum and maximum.
const ACROSS: [f32; 2] = [0.08, 0.35];
/// RMS level of the wind during an average gust in the heaviest snow, which is at the perception threshold; and the
/// snow intensity from which there is any wind.
const WIND: f32 = 0.0085;
const BLOWS: f32 = 0.6;
/// Upper limit of the wind's frequency range (Hz), and its RMS level at the filter output before any gain, measured.
const WIND_TO: f32 = 70.0;
const WIND_IS: f32 = 0.0043;

/// Frequency of the smallest and of the largest flakes (Hz). Below this range the actuators hardly move; above it, a
/// flake is perceived as a raindrop.
const PITCH: [f32; 2] = [66.0, 54.0];
/// Attack and decay times of a flake at 60 Hz (s); at other frequencies they change with the period.
const SWELLS: f32 = 0.030;
const GOES: f32 = 0.080;
/// Flakes per second in light and in heavy snow, including the pairs; and the factor for an open vehicle, which moves
/// into them.
const FLAKES: [f32; 2] = [2.9, 7.7];
const OPEN: f32 = 1.25;
/// Share of the flakes that are closely followed by another one, and its delay (s, minimum and maximum). No interval is
/// shorter than `LEAST` (s): two overlapping waves would be perceived as one long tremble.
const PAIRS: f32 = 0.15;
const BEHIND: [f32; 2] = [0.070, 0.150];
const LEAST: f32 = 0.055;
/// How strongly the rate and the level follow the gusts; and the time scales of the gusts and of the shorter variations
/// within them (s).
const GUSTS: f32 = 0.4;
const LASTS: [f32; 2] = [5.0, 1.2];

/// Fade time at the beginning and at the end of the snowfall (s); and the time constant with which its intensity is
/// followed (s).
const FADES: f32 = 0.3;
const FOLLOWS: f32 = 0.8;
/// Maximum number of simultaneous flakes.
const MOST: usize = 4;
/// Samples per stored waveform.
const WAVE: usize = 512;

#[derive(Clone, Copy)]
struct Flake {
    /// Position in the waveform (negative: the flake starts later within this step), and its increment per frame.
    at: f32,
    goes: f32,
    loud: [f32; 2],
    /// Mix of the two waveforms (0 to 1).
    round: f32,
}

pub(crate) struct Snow {
    dice: Dice,
    /// The two waveforms of a flake; the second one is longer.
    waves: [[f32; WAVE + 1]; 2],
    flakes: [Flake; MOST],
    falls: usize,
    /// Frames until the next flake; and, if it closely follows another one, the level of that one and whether it was on
    /// the right.
    next: f32,
    behind: Option<(f32, bool)>,
    /// Fade position (0 to 1), share of an open vehicle (0 to 1), intensity of the snow, and configured strength.
    there: f32,
    open: f32,
    hard: f32,
    strength: f32,
    gusts: [Wanders; 2],
    wind: Murmur,
    /// The flakes of the feel "clear", and whether that feel is active. `treads`: Some during a footstep, when no flake
    /// lands, and whether flakes may land between two steps (haptics.rs).
    lands: Flakes,
    pub anew: bool,
    pub treads: Option<bool>,
    /// Frames left in the current step, and the change of `there` and of the strength per frame.
    left: usize,
    rises: f32,
    grows: f32,
}

/// One push with a smaller opposite one before and after it. The amplitude is highest at the maximum of the wave, so
/// that this push dominates: with a constant amplitude there would be six equal ones, which are perceived as a tremble.
/// `steep`: steepness of the attack; `lasts`: time constant of the decay (s).
fn wave(steep: i32, lasts: f32) -> [f32; WAVE + 1] {
    use std::f32::consts::{FRAC_PI_2, TAU};
    let time = |i: usize| i as f32 / WAVE as f32 * (SWELLS + GOES) - SWELLS;
    let loud = |t: f32| if t < 0.0 {
        (FRAC_PI_2 * t / SWELLS).cos().max(0.0).powi(steep)
    } else {
        (1.0 + t / lasts) * (-t / lasts).exp() * (FRAC_PI_2 * t / GOES).cos().max(0.0).powi(2)
    };
    let mut wave: [f32; WAVE + 1] = std::array::from_fn(|i| loud(time(i)) * (TAU * 60.0 * time(i)).cos());
    // Removes the mean, so that the actuator returns to its rest position.
    let part = wave.iter().sum::<f32>() / (0..=WAVE).map(|i| loud(time(i))).sum::<f32>();
    wave.iter_mut().enumerate().for_each(|(i, x)| *x -= part * loud(time(i)));
    let peak = wave.iter().fold(0.0f32, |a, x| a.max(x.abs()));
    wave.map(|x| x / peak)
}

impl Snow {
    pub(crate) fn new(seed: u64) -> Self {
        Self {
            dice: Dice(seed.wrapping_mul(0xD6E8_FEB8_6659_FD93) | 1),
            waves: [wave(8, 0.0038), wave(5, 0.0060)],
            flakes: [Flake { at: 0.0, goes: 0.0, loud: [0.0; 2], round: 0.0 }; MOST],
            falls: 0, next: 0.0, behind: None, there: 0.0, open: 0.0, hard: 0.0, strength: 0.0, gusts: Default::default(),
            wind: Murmur::default(), left: 0, rises: 0.0, grows: 0.0, lands: Flakes::new(seed), anew: false, treads: None,
        }
    }

    /// Adds the snow to `block`. Without snowfall, the block is not modified.
    pub(crate) fn add(&mut self, block: &mut [[f32; 2]], how: How) {
        let mut rest = block;
        while !rest.is_empty() {
            if self.left == 0 && !self.step(how) {
                return;
            }
            let (now, more) = rest.split_at_mut(rest.len().min(self.left));
            let mut made = [[0.0; 2]; STEP];
            let made = &mut made[..now.len()];
            if self.wind.loud > 0.0 || self.wind.grows > 0.0 {
                self.wind.add(&mut self.dice, made);
                self.wind.loud += self.wind.grows * now.len() as f32;
            }
            let waves = &self.waves;
            self.flakes[..self.falls].iter_mut().for_each(|flake| flake.add(waves, made));
            self.lands.add(made);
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

    /// Level at which the snow counts in the order of priority (order.rs), at the scale of the title's mix. With the
    /// feel "clear" it applies for as long as it snows, also between two flakes; with the others it is 0, and only the
    /// actual level counts.
    pub(crate) fn counts(&self) -> f32 {
        if self.anew { COUNTS * self.there * self.strength / LOUDER } else { 0.0 }
    }

    /// Prepares the next [`STEP`] frames. False: there is nothing to play.
    fn step(&mut self, how: How) -> bool {
        let falls = matches!(how.on, On::Player | On::Open) && how.strength > 0.0 && how.hard.is_finite();
        self.there = self.there.clamp(0.0, 1.0);
        if self.there < 1e-4 {
            if !falls {
                (self.there, self.falls, self.wind) = (0.0, 0, Murmur::default());
                return false;
            }
            if self.there == 0.0 {
                // A new snowfall starts with the present values, not with the last ones of the previous snowfall.
                (self.hard, self.strength) = (how.hard.clamp(0.0, 1.0), how.strength);
                self.lands.begin(how.fast);
                (self.open, self.next, self.behind) = ((how.on == On::Open).into(), self.dice.roll() * 0.3 * RATE, None);
            }
        }
        const FADE: f32 = STEP as f32 / (RATE * FADES);
        let ramp = |is: f32, to: bool| if to { FADE.min(1.0 - is) } else { -FADE.min(is) };
        self.rises = ramp(self.there, falls) / STEP as f32;
        self.grows = 0.0;
        if falls {
            // Updated only during the snowfall: in the fade-out, only the level changes.
            self.open += ramp(self.open, how.on == On::Open);
            self.hard += (how.hard.clamp(0.0, 1.0) - self.hard) * (STEP as f32 / (RATE * FOLLOWS));
            self.grows = (how.strength - self.strength) * 0.05 / STEP as f32;
        }
        let gust = 0.8 * self.gusts[0].step(&mut self.dice, LASTS[0]) + 0.6 * self.gusts[1].step(&mut self.dice, LASTS[1]);
        if self.anew {
            self.lands.step(self.hard, how.fast, gust, self.treads);
        }
        self.come((gust * GUSTS).clamp(-1.1, 0.8));
        self.blow(gust);
        self.left = STEP;
        true
    }

    /// Schedules the flakes of the next step.
    fn come(&mut self, gust: f32) {
        let mut n = 0;
        for i in 0..self.falls {
            if self.flakes[i].at < WAVE as f32 {
                self.flakes[n] = self.flakes[i];
                n += 1;
            }
        }
        self.falls = n;
        if self.anew {
            return;
        }
        while self.next < STEP as f32 {
            let (loud, right) = match self.behind {
                Some((loud, right)) => (loud * (0.6 + 0.4 * self.dice.roll()), right),
                None => (SMALLEST + self.dice.gap() * mix(ADDS, self.hard) * (0.4 * gust).exp(), self.dice.roll() < 0.5),
            };
            self.touch(self.next, loud, right);
            self.behind = (self.behind.is_none() && self.dice.roll() < PAIRS).then_some((loud, right));
            self.next += RATE * if self.behind.is_some() { mix(BEHIND, self.dice.roll()) } else { self.gap(gust) };
        }
        self.next -= STEP as f32;
    }

    /// Interval to the next flake that does not closely follow another one (s): chosen so that the rate is correct
    /// including the pairs.
    fn gap(&mut self, gust: f32) -> f32 {
        let every = 1.0 / (mix(FLAKES, self.hard) * mix([1.0, OPEN], self.open) * gust.exp());
        let mean = every + PAIRS * (every - mix(BEHIND, 0.5));
        LEAST + self.dice.gap() * (mean - LEAST).max(0.020)
    }

    /// Schedules one flake, `after` frames from now.
    fn touch(&mut self, after: f32, loud: f32, right: bool) {
        if self.falls == MOST {
            return;
        }
        let loud = loud.min(LARGEST);
        let large = ((loud - SMALLEST) / (LARGEST - SMALLEST)).clamp(0.0, 1.0).sqrt();
        let hz = (mix(PITCH, large) * (0.07 * self.dice.about()).exp()).clamp(50.0, 70.0);
        let goes = WAVE as f32 / ((SWELLS + GOES) * RATE) * hz / 60.0;
        let far = loud * mix(ACROSS, self.dice.roll());
        let loud = if right { [far, loud] } else { [loud, far] };
        self.flakes[self.falls] = Flake { at: -after * goes, goes, loud, round: self.dice.roll() };
        self.falls += 1;
    }

    /// Sets the level of the wind for the end of the next step. It is almost 0 between the gusts, as a continuous
    /// signal would be perceived as a hum.
    fn blow(&mut self, gust: f32) {
        let much = ((self.hard - BLOWS) / (1.0 - BLOWS)).clamp(0.0, 1.0);
        let loud = if self.anew { 0.0 } else { WIND * much * (0.5 + gust).clamp(0.0, 1.8) };
        self.wind.up = std::f32::consts::TAU * WIND_TO / RATE;
        self.wind.grows = (loud / WIND_IS - self.wind.loud) * 0.02 / STEP as f32;
    }
}

impl Flake {
    fn add(&mut self, waves: &[[f32; WAVE + 1]; 2], to: &mut [[f32; 2]]) {
        let wave = |at: f32| {
            if at <= 0.0 || at >= WAVE as f32 {
                return 0.0;
            }
            let (i, part) = (at as usize, at.fract());
            let of = |w: &[f32; WAVE + 1]| w[i] + (w[i + 1] - w[i]) * part;
            of(&waves[0]) + (of(&waves[1]) - of(&waves[0])) * self.round
        };
        let ends = self.at + self.goes * to.len() as f32;
        if ends > 0.0 {
            for (i, frame) in (1i32..).zip(to) {
                let x = wave(self.at + self.goes * i as f32);
                *frame = [frame[0] + self.loud[0] * x, frame[1] + self.loud[1] * x];
            }
        }
        self.at = ends;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAYER: fn(f32) -> How = |hard| How { hard, on: On::Player, strength: 1.0, fast: 0.0 };
    const NONE: How = How { hard: 0.0, on: On::Nothing, strength: 1.0, fast: 0.0 };

    /// `seconds` of the effect, at the level of the actuators.
    fn felt(snow: &mut Snow, seconds: f32, how: How) -> Vec<[f32; 2]> {
        let mut all = vec![[0.0; 2]; (seconds * RATE) as usize];
        all.chunks_mut(480).for_each(|block| snow.add(block, how));
        all.iter().map(|f| f.map(|x| x * LOUDER)).collect()
    }

    fn rms(of: &[[f32; 2]]) -> f32 {
        (of.as_flattened().iter().map(|x| x * x).sum::<f32>() / of.as_flattened().len() as f32).sqrt()
    }

    fn peak(of: &[[f32; 2]]) -> f32 {
        of.as_flattened().iter().fold(0.0, |a, x| a.max(x.abs()))
    }

    /// Steepest change of the signal, per millisecond.
    fn steepest(of: &[[f32; 2]]) -> f32 {
        of.windows(2).fold(0.0, |a: f32, f| a.max((f[1][0] - f[0][0]).abs()).max((f[1][1] - f[0][1]).abs())) * 48.0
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

    /// Envelope per millisecond: the maximum within 12 ms.
    fn hull(of: &[[f32; 2]]) -> Vec<f32> {
        let ms: Vec<f32> = of.chunks(48).map(peak).collect();
        ms.windows(12).map(|w| w.iter().fold(0.0, |a: f32, &x| a.max(x))).collect()
    }

    /// Level of each flake: maxima of the envelope within 25 ms on both sides.
    fn flakes(of: &[[f32; 2]]) -> Vec<f32> {
        let hull = hull(of);
        (25..hull.len() - 25).filter(|&i| {
            hull[i] > 0.055 && hull[i - 25..i].iter().all(|&x| x < hull[i]) && hull[i..i + 25].iter().all(|&x| x <= hull[i])
        }).map(|i| hull[i]).collect()
    }

    #[test]
    fn where_none_falls_nothing_is_done() {
        let mut snow = Snow::new(1);
        let mut block = [[0.5, -0.25]; 480];
        let roof = How { on: On::Roof, ..PLAYER(1.0) };
        for how in [NONE, How::default(), roof, How { strength: 0.0, ..PLAYER(1.0) }, PLAYER(f32::NAN), How { hard: 1.0, ..NONE }] {
            for anew in [false, true] {
                snow.anew = anew;
                snow.add(&mut block, how);
                assert!(block == [[0.5, -0.25]; 480] && snow.left == 0);
            }
        }
    }

    /// One dominant push, not a tremble: the opposite ones before and after it are smaller, and all others are below a
    /// quarter of it.
    #[test]
    fn a_flake_is_one_soft_push() {
        for round in [0.0, 0.5, 1.0] {
            let waves = Snow::new(1).waves;
            let mut all = [[0.0f32; 2]; 5760];
            let goes = WAVE as f32 / ((SWELLS + GOES) * RATE);
            Flake { at: 0.0, goes, loud: [1.0, 0.0], round }.add(&waves, &mut all);
            let x = all.map(|f| f[0]);
            let mut pushes = vec![0.0f32];
            for w in x.windows(2) {
                if (w[0] < 0.0) != (w[1] < 0.0) {
                    pushes.push(0.0);
                }
                let last = pushes.last_mut().unwrap();
                *last = last.max(w[1].abs());
            }
            pushes.sort_by(|a, b| b.total_cmp(a));
            let ms = |over: f32| x.iter().position(|x| x.abs() > over).unwrap() as f32 / 48.0;
            let top = x.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0 as f32 / 48.0;
            let felt = x.iter().rposition(|x| x.abs() > 0.2).unwrap() as f32 / 48.0 - ms(0.2);
            println!("round {round}: pushes {:.2?}, over 0.05 at {:.1} ms, 0.2 at {:.1}, highest at {top:.1}; over 0.2 for {felt:.1} ms; steepest {:.2} a ms",
                &pushes[..5], ms(0.05), ms(0.2), steepest(&all));
            assert!(pushes[1] < 0.75 && pushes[3] < 0.25);
            assert!(top - ms(0.05) > 10.0 && (15.0..45.0).contains(&felt));
            assert!(x[..48].iter().all(|x| x.abs() < 0.001) && x.iter().sum::<f32>().abs() / 48.0 < 0.05);
        }
    }

    /// Hardly any energy above 150 Hz, no abrupt changes, and little energy below the range of the actuators. For a
    /// flake at 60 Hz, this filter attributes a fifth of the energy to the range below 35 Hz.
    #[test]
    fn all_of_it_is_soft() {
        for on in [On::Player, On::Open] {
            for hard in [0.0, 0.5, 1.0] {
                let all = felt(&mut Snow::new(5), 60.0, How { on, ..PLAYER(hard) });
                let (high, low) = (above(150.0, &all), 1.0 - above(35.0, &all));
                println!("{on:?} {hard}: {:.2}% above 150 Hz, {:.1}% below 35, peak {:.3}, rms {:.4}, steepest {:.3} a ms",
                    high * 100.0, low * 100.0, peak(&all), rms(&all), steepest(&all));
                assert!(high < 0.01 && low < 0.35, "{on:?} {hard}: {high} {low}");
                assert!((0.12..0.27).contains(&peak(&all)) && steepest(&all) < 0.11);
            }
        }
    }

    #[test]
    fn the_heavier_it_snows_the_more_flakes() {
        let [light, middle, heavy] = [0.0, 0.5, 1.0].map(|hard| {
            let mut all: Vec<f32> = (1..5).flat_map(|seed| flakes(&felt(&mut Snow::new(seed), 60.0, PLAYER(hard)))).collect();
            let rate = all.len() as f32 / 240.0;
            all.sort_by(f32::total_cmp);
            let of = |part: f32| all[(all.len() as f32 * part) as usize];
            println!("{hard}: {rate:.1} a second, peaks {:.3} {:.3} {:.3} (a tenth, half and nine tenths below)", of(0.1), of(0.5), of(0.9));
            assert!((0.08..0.12).contains(&of(0.5)) && of(0.1) > 0.05 && of(0.9) < LARGEST);
            rate
        });
        assert!((2.4..3.6).contains(&light) && (4.5..6.5).contains(&middle) && (6.8..9.0).contains(&heavy));
        assert!(rms(&felt(&mut Snow::new(2), 60.0, How { on: On::Open, ..PLAYER(0.5) })) > rms(&felt(&mut Snow::new(2), 60.0, PLAYER(0.5))));
    }

    /// Each flake is on one side, and both sides are about equally frequent.
    #[test]
    fn a_flake_falls_on_one_side() {
        let all = felt(&mut Snow::new(4), 120.0, PLAYER(0.4));
        let (mut sides, mut both) = ([0, 0], 0);
        for ms in all.chunks(48 * 60) {
            let of = [0, 1].map(|side| ms.iter().fold(0.0f32, |a, f| a.max(f[side].abs())));
            if of[0].max(of[1]) > 0.06 {
                sides[usize::from(of[1] > of[0])] += 1;
                both += usize::from(of[0].min(of[1]) > 0.5 * of[0].max(of[1]));
            }
        }
        println!("left {}, right {}, both {both}", sides[0], sides[1]);
        assert!((0.75..1.33).contains(&(sides[0] as f32 / sides[1] as f32)) && both * 5 < sides[0] + sides[1]);
    }

    /// The wind is present only in heavy snow, weaker than the flakes, and at times absent.
    #[test]
    fn the_wind_is_absent_at_times() {
        let mut snow = Snow::new(3);
        // Without the flakes.
        let mut all = vec![[0.0; 2]; 240 * 48_000];
        for block in all.chunks_mut(STEP) {
            snow.next = 1e9;
            snow.add(block, PLAYER(1.0));
        }
        all.as_flattened_mut().iter_mut().for_each(|x| *x *= LOUDER);
        let mut by: Vec<f32> = all[48_000..].chunks(24_000).map(rms).collect();
        by.sort_by(f32::total_cmp);
        let of = |part: f32| by[(by.len() as f32 * part) as usize];
        println!("rms {:.4}; by the half second {:.4} {:.4} {:.4}; {:.2}% above 150 Hz", rms(&all), of(0.1), of(0.5), of(0.9), above(150.0, &all) * 100.0);
        assert!(of(0.1) < 0.004 && (0.003..0.010).contains(&of(0.5)) && (0.010..0.018).contains(&of(0.9)) && above(150.0, &all) < 0.01);
        let mut snow = Snow::new(3);
        felt(&mut snow, 20.0, PLAYER(BLOWS));
        assert_eq!(snow.wind.loud, 0.0);
    }

    /// [`WIND_IS`] is the RMS level at the filter output.
    #[test]
    fn the_wind_is_as_strong_as_meant() {
        let (mut wind, mut dice) = (Murmur::default(), Dice(5));
        (wind.loud, wind.up) = (1.0, std::f32::consts::TAU * WIND_TO / RATE);
        let mut all = vec![[0.0; 2]; 60 * 48_000];
        all.chunks_mut(STEP).for_each(|block| wind.add(&mut dice, block));
        println!("{:.5}", rms(&all));
        assert!((rms(&all) / WIND_IS - 1.0).abs() < 0.05);
    }

    /// The signal has no periodicity. A periodic sequence of flakes is detected by the same measure.
    #[test]
    fn it_has_no_rhythm() {
        let rhythm = |of: &[[f32; 2]]| {
            let hull = hull(of);
            let mean = hull.iter().sum::<f32>() / hull.len() as f32;
            let like = |later: usize| hull.iter().zip(&hull[later..]).map(|(a, b)| (a - mean) * (b - mean)).sum::<f32>();
            let (whole, all): (f32, Vec<f32>) = (like(0), (0..1500).map(like).collect());
            // Excess of the autocorrelation over its mean for lags within 150 ms on both sides: this excludes the
            // gusts, which are far slower.
            (200..1300).map(|i| all[i] - all[i - 150..i + 150].iter().sum::<f32>() / 300.0).fold(0.0, f32::max) / whole
        };
        for how in [PLAYER(0.0), PLAYER(0.5), PLAYER(1.0), How { on: On::Open, ..PLAYER(1.0) }] {
            let is = rhythm(&felt(&mut Snow::new(11), 240.0, how));
            println!("{how:?}: {is:.3}");
            assert!(is < 0.06, "{how:?}: {is}");
        }
        let (mut snow, mut all) = (Snow::new(11), vec![[0.0; 2]; 60 * 48_000]);
        for (i, block) in all.chunks_mut(STEP).enumerate() {
            snow.next = if i % 94 == 0 { 0.0 } else { 1e9 };
            snow.add(block, PLAYER(0.5));
        }
        let is = rhythm(&all);
        println!("one every 125 ms: {is:.3}");
        assert!(is > 0.3);
    }

    /// The output does not depend on the block size.
    #[test]
    fn it_does_not_go_by_the_blocks() {
        let make = |sizes: &[usize]| {
            let (mut snow, mut all) = (Snow::new(21), vec![[0.0f32; 2]; 192_000]);
            let (mut rest, mut sizes) = (&mut all[..], sizes.iter().cycle());
            while !rest.is_empty() {
                let (now, more) = rest.split_at_mut(rest.len().min(*sizes.next().unwrap()));
                snow.add(now, PLAYER(0.9));
                rest = more;
            }
            all
        };
        let one = make(&[480]);
        assert!(peak(&one) * LOUDER > 0.08);
        for sizes in [&[1][..], &[441, 7, 64, 1000], &[4800]] {
            assert!(make(sizes).iter().zip(&one).all(|(a, b)| (a[0] - b[0]).abs() + (a[1] - b[1]).abs() < 2e-5), "{sizes:?}");
        }
    }

    /// Going indoors, getting into a car and out of it, a change of the strength: no click, and silence shortly after
    /// the end.
    #[test]
    fn it_comes_and_goes_softly() {
        let mut snow = Snow::new(33);
        let still = steepest(&felt(&mut snow, 60.0, PLAYER(1.0)));
        let roof = How { on: On::Roof, ..PLAYER(1.0) };
        for how in [PLAYER(0.0), How { strength: 2.0, ..PLAYER(1.0) }, PLAYER(1.0), How { on: On::Open, ..PLAYER(0.2) }, PLAYER(1.0)] {
            for away in [NONE, roof] {
                for _ in 0..8 {
                    let now = steepest(&[felt(&mut snow, 0.41, how), felt(&mut snow, 0.13, away)].concat());
                    assert!(now < still * 2.2, "{how:?}: {now}, else {still}");
                }
            }
        }
        for away in [NONE, roof] {
            let mut lasts = 0.0f32;
            for _ in 0..20 {
                felt(&mut snow, 0.6, PLAYER(1.0));
                let ends = felt(&mut snow, 0.5, away);
                lasts = lasts.max(peak(&ends[4800..9600]));
                assert!(peak(&ends[15_000..]) == 0.0 && snow.left == 0);
            }
            assert!(lasts > 0.02, "cut off: {lasts}");
        }
        // The effect starts again.
        assert!(rms(&felt(&mut snow, 4.0, PLAYER(1.0))) > 0.01);
    }

    /// With the feel "clear", the snow is weaker overall than with the others and no stronger than rain, but at 100%
    /// every flake is noticeable.
    #[test]
    fn the_newest_snow_is_a_few_soft_touches() {
        use super::super::{felt::levels, rain::Rain};
        let hand = |of: &[[f32; 2]]| of.iter().map(|x| x[0]).collect::<Vec<f32>>();
        let most = |mut all: Vec<f32>| { all.sort_by(f32::total_cmp); all[all.len() * 95 / 100] };
        for hard in [0.2, 0.5, 1.0] {
            let how = How { strength: crate::settings::SNOW_IS, ..PLAYER(hard) };
            let snow = |anew: bool| { let mut snow = Snow::new(5); snow.anew = anew; hand(&felt(&mut snow, 60.0, how)) };
            let (now, was) = (snow(true), snow(false));
            let mut rain = Rain::new(5);
            rain.anew = true;
            let mut drops = vec![[0.0; 2]; 60 * 48_000];
            drops.chunks_mut(480).for_each(|block| rain.add(block, How { strength: crate::settings::RAIN_IS, ..how }));
            let drops: Vec<f32> = hand(&drops).iter().map(|x| x * LOUDER).collect();
            let peak = levels(&now, 3).into_iter().fold(f32::MIN, f32::max);
            let [now, was, rains] = [&now, &was, &drops].map(|of| most(levels(of, 100)));
            println!("{hard}: at most {peak:.1} dB; a tenth of a second {now:.1}, it was {was:.1}, and rain {rains:.1}");
            assert!((21.5..24.0).contains(&peak) && now < was && now < rains + 0.5, "{hard}: {peak} {now} {was} {rains}");
        }
    }

    /// Any block size, entering and leaving a shelter, a ride, a change of the feel during the snowfall: no click, and
    /// silence at the end.
    #[test]
    fn the_newest_snow_comes_and_goes_softly_too() {
        let make = |sizes: &[usize]| {
            let (mut snow, mut all) = (Snow::new(21), vec![[0.0f32; 2]; 192_000]);
            snow.anew = true;
            let (mut rest, mut sizes) = (&mut all[..], sizes.iter().cycle());
            while !rest.is_empty() {
                let (now, more) = rest.split_at_mut(rest.len().min(*sizes.next().unwrap()));
                snow.add(now, PLAYER(0.9));
                rest = more;
            }
            all
        };
        let one = make(&[480]);
        for sizes in [&[1][..], &[441, 7, 64, 1000], &[4800]] {
            assert!(make(sizes).iter().zip(&one).all(|(a, b)| (a[0] - b[0]).abs() + (a[1] - b[1]).abs() < 2e-5), "{sizes:?}");
        }
        let mut snow = Snow::new(33);
        // A click would be steeper than the largest flake of either kind.
        for how in [PLAYER(1.0), PLAYER(0.2), How { on: On::Open, fast: 25.0, ..PLAYER(0.5) }, PLAYER(0.6)] {
            let mut most = 0.0f32;
            for turn in 0..24 {
                snow.anew = turn % 3 != 1;
                most = most.max(steepest(&[felt(&mut snow, 0.9, how), felt(&mut snow, 0.13, NONE)].concat()));
            }
            println!("{how:?}: {most:.3} a ms at most");
            assert!((0.05..0.16).contains(&most), "{how:?}: {most}");
        }
        snow.anew = true;
        felt(&mut snow, 2.0, PLAYER(1.0));
        let ends = felt(&mut snow, 0.5, NONE);
        assert!(peak(&ends[15_000..]) == 0.0 && snow.left == 0);
        assert!(rms(&felt(&mut snow, 6.0, PLAYER(0.5))) > 0.001, "and there again");
    }

    /// The snow also counts between two flakes; without snowfall it does not.
    #[test]
    fn it_counts_as_long_as_it_snows() {
        let mut snow = Snow::new(9);
        felt(&mut snow, 2.0, PLAYER(0.2));
        assert_eq!(snow.counts(), 0.0);
        snow.anew = true;
        for strength in [0.5, 1.5] {
            felt(&mut snow, 2.0, How { strength, ..PLAYER(0.2) });
            assert!((snow.counts() * LOUDER / strength - COUNTS).abs() < 0.001, "{strength}: {}", snow.counts());
        }
        felt(&mut snow, 0.5, NONE);
        assert_eq!(snow.counts(), 0.0);
    }

    #[test]
    fn it_goes_by_its_strength() {
        let of = |strength| rms(&felt(&mut Snow::new(8), 20.0, How { strength, ..PLAYER(0.7) }));
        assert!((of(0.5) / of(1.0) - 0.5).abs() < 0.001 && (of(2.0) / of(1.0) - 2.0).abs() < 0.001);
    }

    /// Processing time per block.
    #[test]
    fn it_costs_next_to_nothing() {
        for (how, anew) in [(PLAYER(0.1), false), (PLAYER(1.0), false), (NONE, false), (PLAYER(0.5), true), (PLAYER(1.0), true)] {
            let (mut snow, mut block) = (Snow::new(1), [[0.0; 2]; 480]);
            snow.anew = anew;
            let began = std::time::Instant::now();
            (0..5000).for_each(|_| snow.add(std::hint::black_box(&mut block), how));
            let us = began.elapsed().as_secs_f32() * 1e6 / 5000.0;
            println!("{how:?}: {us:.2} us for 10 ms");
            assert!(us < 500.0);
        }
    }
}
