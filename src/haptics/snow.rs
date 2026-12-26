//! Haptics for falling snow, for which the title has none. Each flake is one soft push without a perceptible
//! onset: it swells, presses on the hand once and releases. Flakes are few, on one side or the other, and never
//! evenly distributed. In heavy snow a faint wind effect lies beneath them, only while a gust passes.
//!
//! Added to the title's output before `Shape`, as the rain is (rain.rs), so the selected strengths apply to all
//! of it. On a roof, snow makes no sound and nothing is felt.

use super::LOUDER;
use super::rain::{Dice, How, Murmur, On, RATE, STEP, Wanders, mix};

// All levels are of what the actuators get at 100%, 1 is all they can.
/// The peak of the smallest flakes, what is added to it on average, in light and in heavy snow, and the largest.
const SMALLEST: f32 = 0.075;
const ADDS: [f32; 2] = [0.024, 0.034];
const LARGEST: f32 = 0.18;
/// How much of a flake the other hand feels, at least and at most.
const ACROSS: [f32; 2] = [0.08, 0.35];
/// The wind's RMS as a gust of the usual strength goes by in the heaviest snow: on the edge of what is felt. And from how
/// heavy a snow on there is some.
const WIND: f32 = 0.0085;
const BLOWS: f32 = 0.6;
/// How far up the wind goes (Hz), and its RMS as it leaves the filters with that, where nothing makes it louder: measured.
const WIND_TO: f32 = 70.0;
const WIND_IS: f32 = 0.0043;

/// The wave of a flake (Hz): the smallest and the largest. Lower, the actuators hardly move; higher, it is a drop.
const PITCH: [f32; 2] = [66.0, 54.0];
/// How long a flake of 60 Hz swells, and how long it takes to go (s); the others by their pitch.
const SWELLS: f32 = 0.030;
const GOES: f32 = 0.080;
/// Flakes a second in light and in heavy snow, all counted; in an open vehicle, which drives into them, more.
const FLAKES: [f32; 2] = [2.9, 7.7];
const OPEN: f32 = 1.25;
/// So many have another one close behind, that much later (s). None comes sooner after the last than `LEAST`: two waves
/// into each other would be one long tremble.
const PAIRS: f32 = 0.15;
const BEHIND: [f32; 2] = [0.070, 0.150];
const LEAST: f32 = 0.055;
/// How much of it comes and goes with the gusts, and how long a gust is about, and the shorter ones in it (s).
const GUSTS: f32 = 0.4;
const LASTS: [f32; 2] = [5.0, 1.2];

/// Seconds in which it begins or ends; and in which it follows how heavy it is.
const FADES: f32 = 0.3;
const FOLLOWS: f32 = 0.8;
/// Most flakes at once.
const MOST: usize = 4;
/// Places in a flake's wave.
const WAVE: usize = 512;

#[derive(Clone, Copy)]
struct Flake {
    /// Where in the wave it is; below 0 it comes within this step. And how far a frame takes it.
    at: f32,
    goes: f32,
    loud: [f32; 2],
    /// Between the two waves.
    round: f32,
}

pub(crate) struct Snow {
    dice: Dice,
    /// A flake's two waves, the second longer.
    waves: [[f32; WAVE + 1]; 2],
    flakes: [Flake; MOST],
    falls: usize,
    /// Frames until the next one; and what it follows closely, if it does: how loud that was, and whether on the right.
    next: f32,
    behind: Option<(f32, bool)>,
    /// How far it is there (0 to 1), how much of it is in an open vehicle, how heavy it is, and its strength.
    there: f32,
    open: f32,
    hard: f32,
    strength: f32,
    gusts: [Wanders; 2],
    wind: Murmur,
    /// Frames of the step that are still to come, and how `there` and the strength change in them.
    left: usize,
    rises: f32,
    grows: f32,
}

/// One push with a smaller one back before and after it. The highest point of the wave is where it has swollen, so the
/// one push stands out: were it as loud for all of its time, there would be six alike, and that is a tremble. `steep`:
/// how late it swells, `lasts`: how long it stays (s).
fn wave(steep: i32, lasts: f32) -> [f32; WAVE + 1] {
    use std::f32::consts::{FRAC_PI_2, TAU};
    let time = |i: usize| i as f32 / WAVE as f32 * (SWELLS + GOES) - SWELLS;
    let loud = |t: f32| if t < 0.0 {
        (FRAC_PI_2 * t / SWELLS).cos().max(0.0).powi(steep)
    } else {
        (1.0 + t / lasts) * (-t / lasts).exp() * (FRAC_PI_2 * t / GOES).cos().max(0.0).powi(2)
    };
    let mut wave: [f32; WAVE + 1] = std::array::from_fn(|i| loud(time(i)) * (TAU * 60.0 * time(i)).cos());
    // It leaves the actuator where it was.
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
            wind: Murmur::default(), left: 0, rises: 0.0, grows: 0.0,
        }
    }

    /// Adds the snow to `block`. Nothing is done where there is none.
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

    /// What the next [`STEP`] frames are to be like. False: silence.
    fn step(&mut self, how: How) -> bool {
        let falls = matches!(how.on, On::Him | On::Open) && how.strength > 0.0 && how.hard.is_finite();
        self.there = self.there.clamp(0.0, 1.0);
        if self.there < 1e-4 {
            if !falls {
                (self.there, self.falls, self.wind) = (0.0, 0, Murmur::default());
                return false;
            }
            if self.there == 0.0 {
                // It begins as it is now, not as the last one was.
                (self.hard, self.strength) = (how.hard.clamp(0.0, 1.0), how.strength);
                (self.open, self.next, self.behind) = ((how.on == On::Open).into(), self.dice.roll() * 0.3 * RATE, None);
            }
        }
        const FADE: f32 = STEP as f32 / (RATE * FADES);
        let ramp = |is: f32, to: bool| if to { FADE.min(1.0 - is) } else { -FADE.min(is) };
        self.rises = ramp(self.there, falls) / STEP as f32;
        self.grows = 0.0;
        if falls {
            // As it ends all stays as it was: only that is quieter.
            self.open += ramp(self.open, how.on == On::Open);
            self.hard += (how.hard.clamp(0.0, 1.0) - self.hard) * (STEP as f32 / (RATE * FOLLOWS));
            self.grows = (how.strength - self.strength) * 0.05 / STEP as f32;
        }
        let gust = 0.8 * self.gusts[0].step(&mut self.dice, LASTS[0]) + 0.6 * self.gusts[1].step(&mut self.dice, LASTS[1]);
        self.come((gust * GUSTS).clamp(-1.1, 0.8));
        self.blow(gust);
        self.left = STEP;
        true
    }

    /// The flakes of the next step.
    fn come(&mut self, gust: f32) {
        let mut n = 0;
        for i in 0..self.falls {
            if self.flakes[i].at < WAVE as f32 {
                self.flakes[n] = self.flakes[i];
                n += 1;
            }
        }
        self.falls = n;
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

    /// Seconds to the next flake that does not follow closely: as long as makes the rate right with those that do.
    fn gap(&mut self, gust: f32) -> f32 {
        let every = 1.0 / (mix(FLAKES, self.hard) * mix([1.0, OPEN], self.open) * gust.exp());
        let mean = every + PAIRS * (every - mix(BEHIND, 0.5));
        LEAST + self.dice.gap() * (mean - LEAST).max(0.020)
    }

    /// One flake, so many frames from now.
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

    /// The wind at the end of the next step: nearly none between the gusts, so that it is never a hum.
    fn blow(&mut self, gust: f32) {
        let much = ((self.hard - BLOWS) / (1.0 - BLOWS)).clamp(0.0, 1.0);
        let loud = WIND * much * (0.5 + gust).clamp(0.0, 1.8);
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

    const HIM: fn(f32) -> How = |hard| How { hard, on: On::Him, strength: 1.0 };
    const NONE: How = How { hard: 0.0, on: On::Nothing, strength: 1.0 };

    /// So many seconds of it, as loud as the actuators get it.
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

    /// The most it changes in a millisecond.
    fn steepest(of: &[[f32; 2]]) -> f32 {
        of.windows(2).fold(0.0, |a: f32, f| a.max((f[1][0] - f[0][0]).abs()).max((f[1][1] - f[0][1]).abs())) * 48.0
    }

    /// What part of the energy is above so many Hz (of the fourth order, so a little from below it counts too).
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

    /// How loud it is by the millisecond: the loudest within 12 ms.
    fn hull(of: &[[f32; 2]]) -> Vec<f32> {
        let ms: Vec<f32> = of.chunks(48).map(peak).collect();
        ms.windows(12).map(|w| w.iter().fold(0.0, |a: f32, &x| a.max(x))).collect()
    }

    /// The flakes in it: how loud each is where it is the loudest for 25 ms around.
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
        let roof = How { on: On::Roof, ..HIM(1.0) };
        for how in [NONE, How::default(), roof, How { strength: 0.0, ..HIM(1.0) }, HIM(f32::NAN), How { hard: 1.0, ..NONE }] {
            snow.add(&mut block, how);
            assert!(block == [[0.5, -0.25]; 480] && snow.left == 0);
        }
    }

    /// One push that stands out, not a tremble: the ones back before and after it are smaller, and none of the rest is a quarter.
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

    /// Hardly anything above 150 Hz, no edges, and not so low that the actuators do not follow (of a flake of 60 Hz this
    /// filter lets a fifth fall below 35 Hz).
    #[test]
    fn all_of_it_is_soft() {
        for on in [On::Him, On::Open] {
            for hard in [0.0, 0.5, 1.0] {
                let all = felt(&mut Snow::new(5), 60.0, How { on, ..HIM(hard) });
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
            let mut all: Vec<f32> = (1..5).flat_map(|seed| flakes(&felt(&mut Snow::new(seed), 60.0, HIM(hard)))).collect();
            let rate = all.len() as f32 / 240.0;
            all.sort_by(f32::total_cmp);
            let of = |part: f32| all[(all.len() as f32 * part) as usize];
            println!("{hard}: {rate:.1} a second, peaks {:.3} {:.3} {:.3} (a tenth, half and nine tenths below)", of(0.1), of(0.5), of(0.9));
            assert!((0.08..0.12).contains(&of(0.5)) && of(0.1) > 0.05 && of(0.9) < LARGEST);
            rate
        });
        assert!((2.4..3.6).contains(&light) && (4.5..6.5).contains(&middle) && (6.8..9.0).contains(&heavy));
        assert!(rms(&felt(&mut Snow::new(2), 60.0, How { on: On::Open, ..HIM(0.5) })) > rms(&felt(&mut Snow::new(2), 60.0, HIM(0.5))));
    }

    /// Each hand by itself, and both about as often.
    #[test]
    fn a_flake_falls_on_one_side() {
        let all = felt(&mut Snow::new(4), 120.0, HIM(0.4));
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

    /// In heavy snow only, fainter than its flakes, and at times none.
    #[test]
    fn the_wind_breathes() {
        let mut snow = Snow::new(3);
        // Without its flakes.
        let mut all = vec![[0.0; 2]; 240 * 48_000];
        for block in all.chunks_mut(STEP) {
            snow.next = 1e9;
            snow.add(block, HIM(1.0));
        }
        all.as_flattened_mut().iter_mut().for_each(|x| *x *= LOUDER);
        let mut by: Vec<f32> = all[48_000..].chunks(24_000).map(rms).collect();
        by.sort_by(f32::total_cmp);
        let of = |part: f32| by[(by.len() as f32 * part) as usize];
        println!("rms {:.4}; by the half second {:.4} {:.4} {:.4}; {:.2}% above 150 Hz", rms(&all), of(0.1), of(0.5), of(0.9), above(150.0, &all) * 100.0);
        assert!(of(0.1) < 0.004 && (0.003..0.010).contains(&of(0.5)) && (0.010..0.018).contains(&of(0.9)) && above(150.0, &all) < 0.01);
        let mut snow = Snow::new(3);
        felt(&mut snow, 20.0, HIM(BLOWS));
        assert_eq!(snow.wind.loud, 0.0);
    }

    /// `WIND_IS` is what the filters leave.
    #[test]
    fn the_wind_is_as_strong_as_meant() {
        let (mut wind, mut dice) = (Murmur::default(), Dice(5));
        (wind.loud, wind.up) = (1.0, std::f32::consts::TAU * WIND_TO / RATE);
        let mut all = vec![[0.0; 2]; 60 * 48_000];
        all.chunks_mut(STEP).for_each(|block| wind.add(&mut dice, block));
        println!("{:.5}", rms(&all));
        assert!((rms(&all) / WIND_IS - 1.0).abs() < 0.05);
    }

    /// Nothing in it comes back after a time. Made as by a machine it would, and that is seen here.
    #[test]
    fn it_has_no_rhythm() {
        let rhythm = |of: &[[f32; 2]]| {
            let hull = hull(of);
            let mean = hull.iter().sum::<f32>() / hull.len() as f32;
            let like = |later: usize| hull.iter().zip(&hull[later..]).map(|(a, b)| (a - mean) * (b - mean)).sum::<f32>();
            let (whole, all): (f32, Vec<f32>) = (like(0), (0..1500).map(like).collect());
            // How much more alike than a little sooner and later: gusts are far slower than that.
            (200..1300).map(|i| all[i] - all[i - 150..i + 150].iter().sum::<f32>() / 300.0).fold(0.0, f32::max) / whole
        };
        for how in [HIM(0.0), HIM(0.5), HIM(1.0), How { on: On::Open, ..HIM(1.0) }] {
            let is = rhythm(&felt(&mut Snow::new(11), 240.0, how));
            println!("{how:?}: {is:.3}");
            assert!(is < 0.06, "{how:?}: {is}");
        }
        let (mut snow, mut all) = (Snow::new(11), vec![[0.0; 2]; 60 * 48_000]);
        for (i, block) in all.chunks_mut(STEP).enumerate() {
            snow.next = if i % 94 == 0 { 0.0 } else { 1e9 };
            snow.add(block, HIM(0.5));
        }
        let is = rhythm(&all);
        println!("one every 125 ms: {is:.3}");
        assert!(is > 0.3);
    }

    /// However the blocks are cut it is the same snow: so none of their edges is felt.
    #[test]
    fn it_does_not_go_by_the_blocks() {
        let make = |sizes: &[usize]| {
            let (mut snow, mut all) = (Snow::new(21), vec![[0.0f32; 2]; 192_000]);
            let (mut rest, mut sizes) = (&mut all[..], sizes.iter().cycle());
            while !rest.is_empty() {
                let (now, more) = rest.split_at_mut(rest.len().min(*sizes.next().unwrap()));
                snow.add(now, HIM(0.9));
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

    /// Indoors, into a car, out, a strength changed in the menu: all without a click, and silence soon after.
    #[test]
    fn it_comes_and_goes_softly() {
        let mut snow = Snow::new(33);
        let still = steepest(&felt(&mut snow, 60.0, HIM(1.0)));
        let roof = How { on: On::Roof, ..HIM(1.0) };
        for how in [HIM(0.0), How { strength: 2.0, ..HIM(1.0) }, HIM(1.0), How { on: On::Open, ..HIM(0.2) }, HIM(1.0)] {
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
                felt(&mut snow, 0.6, HIM(1.0));
                let ends = felt(&mut snow, 0.5, away);
                lasts = lasts.max(peak(&ends[4800..9600]));
                assert!(peak(&ends[15_000..]) == 0.0 && snow.left == 0);
            }
            assert!(lasts > 0.02, "cut off: {lasts}");
        }
        // And there again.
        assert!(rms(&felt(&mut snow, 4.0, HIM(1.0))) > 0.01);
    }

    #[test]
    fn it_goes_by_its_strength() {
        let of = |strength| rms(&felt(&mut Snow::new(8), 20.0, How { strength, ..HIM(0.7) }));
        assert!((of(0.5) / of(1.0) - 0.5).abs() < 0.001 && (of(2.0) / of(1.0) - 2.0).abs() < 0.001);
    }

    /// What one block costs (for the log of the tests).
    #[test]
    fn it_costs_next_to_nothing() {
        for how in [HIM(0.1), HIM(1.0), NONE] {
            let (mut snow, mut block) = (Snow::new(1), [[0.0; 2]; 480]);
            let began = std::time::Instant::now();
            (0..5000).for_each(|_| snow.add(std::hint::black_box(&mut block), how));
            let us = began.elapsed().as_secs_f32() * 1e6 / 5000.0;
            println!("{how:?}: {us:.2} us for 10 ms");
            assert!(us < 500.0);
        }
    }
}
