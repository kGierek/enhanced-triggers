//! Falling snow with the feel "clear" (soft.rs): single, separate flakes that land on either hand at random.
//!
//! The effect must be recognizable without looking at the screen. A raindrop is a high, dry tick with immediate attack,
//! and the next one follows before it has ended. A flake is a single low, round touch, like that of a fingertip,
//! followed by a pause. In dense snow there are more flakes, but they stay separate. Nothing swells and nothing moves
//! from one hand to the other, as such a signal is perceived as wind (wind.rs).
//!
//! Each flake must also be noticed by a player who does not expect it, which takes a higher level than perception
//! alone: at the level of a small raindrop, 13 to 15 dB above the perception threshold, a flake is only noticed if it
//! is expected. The flakes are therefore as strong as a large raindrop, but rise only about half as steeply, so that
//! none of them is perceived as a tick.
//!
//! The controller's shell has a resonance: any input continues at its frequency for two or three oscillations, which
//! turns a touch into a small thud. The signal generated here is therefore not the intended movement, but the drive
//! signal that makes the shell perform this movement and rest afterwards.

use std::f32::consts::TAU;

use super::rain::{Dice, RATE, STEP, mix};

/// Resonance of the controller's shell: frequency (Hz) and Q factor, measured with the controller's accelerometer. If
/// the frequency were off by 5 Hz, the residual oscillation after a flake would still be below a tenth of its level.
const RINGS: f32 = 57.0;
const SHARP: f32 = 2.6;

/// Flakes per second in the lightest snow and in a blizzard: 1.3 in light snow (0.2), 2.6 in heavy snow (0.5). At a
/// speed of `MEETS` (m/s) relative to the snow, from riding or from the wind, there are twice as many. The rate never
/// exceeds `DENSEST`.
const MANY: [f32; 2] = [0.45, 4.65];
const MEETS: f32 = 20.0;
const DENSEST: f32 = 6.5;
/// How strongly this rate varies with the gusts.
const GUSTS: f32 = 0.30;
/// Minimum time between two flakes (s); twice as long within the same hand. In closer succession they would feel like a
/// patter. Beyond the minimum, the intervals are random.
const APART: f32 = 0.065;

/// Duration of the smallest and of the largest ordinary flake (s); and their levels: peak movement of the shell as a
/// share of what the controller can produce, at a strength of 200%. At 100% they are half as strong, 19 to 21 dB above
/// the perception threshold (felt.rs), like the player's footsteps while jogging.
const LANDS: [f32; 2] = [0.022, 0.028];
const SOFT: [f32; 2] = [0.165, 0.215];
/// Share of large, wet flakes, which are slightly heavier (22 dB); their durations (s) and levels.
const WET: f32 = 0.13;
const WET_LANDS: [f32; 2] = [0.029, 0.032];
const HEAVY: [f32; 2] = [0.255, 0.285];
/// Maximum increase of the level with the speed relative to the snow.
const HARDER: f32 = 0.25;
/// Level in the other hand, as a share: minimum and maximum.
const ACROSS: [f32; 2] = [0.08, 0.22];
/// Level at which the snow counts in the order of priority (order.rs), also between two flakes. With its actual level,
/// which is 0 most of the time, an idling engine would mask the flakes; with this value it attenuates them no more than
/// the rain.
pub(super) const COUNTS: f32 = 0.066;

/// Time after a footstep during which no flake lands (s): if snow is felt only while standing, and if it is also felt
/// between steps.
const AFTER: [f32; 2] = [0.9, 0.050];
/// Time constant with which the speed is followed (s).
const FOLLOWS: f32 = 0.8;
/// Maximum number of simultaneous flakes. Even the longest one ends before the next one starts.
const MOST: usize = 4;

/// Drive signal at the position `x` (0 to 1) of a flake that takes `long` seconds. With it, the shell moves out
/// quickly, returns more slowly and then rests: its displacement is x^4 (1 - x)^6. At a peak of 1, the movement uses
/// the full range of the controller.
fn given(x: f32, long: f32) -> f32 {
    /// Maximum of `push`, at the turning point of the movement.
    const TOP: f32 = 0.050_468_3;
    let (y, tone) = (1.0 - x, TAU * RINGS * long);
    let (x2, y4) = (x * x, y * y * y * y);
    let push = x2 * y4 * (12.0 - 72.0 * x + 90.0 * x2);
    let pace = x2 * x * y4 * y * (4.0 - 10.0 * x);
    let way = x2 * x2 * y4 * y * y;
    // The intended acceleration, plus the terms that compensate the damping (velocity) and the stiffness (displacement)
    // of the resonance.
    (push + tone / SHARP * pace + tone * tone * way) / TOP
}

#[derive(Clone, Copy)]
struct Flake {
    /// Frames since the start (negative: not started yet), and the duration in frames.
    at: f32,
    lasts: f32,
    loud: [f32; 2],
}

pub(super) struct Flakes {
    dice: Dice,
    on: [Flake; MOST],
    n: usize,
    /// Until the next flake: frames during which none may start, and then the random interval relative to its mean.
    waits: f32,
    luck: f32,
    /// Frames since the last flake in each hand.
    since: [f32; 2],
    /// Speed relative to the snow (m/s), smoothed.
    fast: f32,
    /// Frames during which no flake lands because of a footstep.
    gives: f32,
}

impl Flakes {
    pub(super) fn new(seed: u64) -> Self {
        Self { dice: Dice(seed.wrapping_mul(0x8CB9_2BA7_2F3D_8DD7) | 1), on: [Flake { at: 0.0, lasts: 0.0, loud: [0.0; 2] }; MOST], n: 0, waits: 0.0, luck: 0.0, since: [RATE; 2], fast: 0.0, gives: 0.0 }
    }

    /// Called when it begins to snow or the player comes out into the open: the first flake lands within 0.3 s.
    pub(super) fn begin(&mut self, fast: f32) {
        (self.n, self.waits, self.luck, self.since, self.fast) = (0, 0.3 * RATE * self.dice.roll(), 0.0, [RATE; 2], fast);
    }

    /// Schedules the flakes of the next [`STEP`] frames. `hard`: intensity of the snow (0 to 1); `fast`: speed relative
    /// to the snow (m/s); `gust`: strength of the gust (0 on average, 1 for a strong one); `treads`: Some if there is a
    /// footstep now or shortly, and whether flakes may land between two steps. None ever lands on a step, as the two
    /// would be perceived as one.
    pub(super) fn step(&mut self, hard: f32, fast: f32, gust: f32, treads: Option<bool>) {
        const PIECE: f32 = STEP as f32;
        self.gives = match treads {
            Some(between) => AFTER[usize::from(between)] * RATE,
            None => (self.gives - PIECE).max(0.0),
        };
        if self.gives > 0.0 {
            return self.since.iter_mut().for_each(|s| *s += PIECE);
        }
        self.fast += (if fast > 0.0 { fast.min(99.0) } else { 0.0 } - self.fast) * (PIECE / (RATE * FOLLOWS));
        let quick = (self.fast / MEETS).min(1.0);
        let many = (mix(MANY, hard) * (1.0 + quick) * (GUSTS * gust).clamp(-0.5, 0.5).exp()).min(DENSEST);
        // Mean of the random part of the interval (frames), which follows the minimum time.
        let every = RATE * (1.0 / many - APART);
        let mut at = 0.0;
        while at + self.waits + self.luck * every < PIECE {
            at += self.waits + self.luck * every;
            self.lands(at, quick);
            (self.waits, self.luck) = (APART * RATE, self.dice.gap());
        }
        let rest = PIECE - at;
        self.luck -= (rest - self.waits).max(0.0) / every;
        self.waits = (self.waits - rest).max(0.0);
        self.since.iter_mut().for_each(|s| *s += PIECE);
    }

    /// Schedules one flake that starts `after` frames from now.
    fn lands(&mut self, after: f32, quick: f32) {
        let of = if self.dice.roll() < WET { [WET_LANDS, HEAVY] } else { [LANDS, SOFT] };
        // The larger the flake, the longer and stronger it is. The level also has a random part, so that no two are
        // identical.
        let large = self.dice.roll();
        let long = mix(of[0], large);
        let loud = mix(of[1], 0.7 * large + 0.3 * self.dice.roll()) * (1.0 + HARDER * quick);
        let mut hand = usize::from(self.dice.roll() < 0.5);
        if self.since[hand] + after < 2.0 * APART * RATE {
            hand = 1 - hand;
        }
        self.since[hand] = -after;
        if self.n < MOST {
            let mut both = [loud * mix(ACROSS, self.dice.roll()); 2];
            both[hand] = loud;
            self.on[self.n] = Flake { at: -after, lasts: long * RATE, loud: both };
            self.n += 1;
        }
    }

    /// Adds the flakes to `to`, a part of the frames that [`Flakes::step`] has prepared.
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) {
        let mut left = 0;
        for i in 0..self.n {
            let mut flake = self.on[i];
            for (k, frame) in (0u16..).zip(to.iter_mut()) {
                let x = (flake.at + f32::from(k)) / flake.lasts;
                if x > 0.0 && x < 1.0 {
                    let is = given(x, flake.lasts / RATE);
                    *frame = [frame[0] + is * flake.loud[0], frame[1] + is * flake.loud[1]];
                }
            }
            flake.at += to.len() as f32;
            if flake.at < flake.lasts {
                self.on[left] = flake;
                left += 1;
            }
        }
        self.n = left;
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt::{levels, over};
    use super::super::rain::{How, On, Rain};
    use super::*;
    use crate::settings::{RAIN_IS, SNOW_IS};

    /// Movement of the controller's shell for this signal; 1 is the maximum above its resonance.
    fn shell(of: &[f32]) -> Vec<f64> {
        let (sin, cos) = (std::f64::consts::TAU * f64::from(RINGS / RATE)).sin_cos();
        let damps = sin / (2.0 * f64::from(SHARP));
        let [mut x1, mut x2, mut y1, mut y2] = [0.0f64; 4];
        of.iter().map(|&x| {
            let x = f64::from(x);
            let y = ((1.0 + cos) / 2.0 * (x - 2.0 * x1 + x2) + 2.0 * cos * y1 - (1.0 - damps) * y2) / (1.0 + damps);
            (x2, x1, y2, y1) = (x1, x, y1, y);
            y
        }).collect()
    }

    /// A single flake that starts after 100 ms, as one actuator receives it at 100%.
    fn one(long: f32, loud: f32) -> Vec<f32> {
        let mut flakes = Flakes::new(1);
        (flakes.on[0], flakes.n) = (Flake { at: -4800.0, lasts: long * RATE, loud: [loud * SNOW_IS, 0.0] }, 1);
        let mut all = vec![[0.0; 2]; 14_400];
        all.chunks_mut(STEP).for_each(|piece| flakes.add(piece));
        assert!(flakes.n == 0 && all[..4800].iter().all(|x| *x == [0.0; 2]));
        all.iter().map(|x| x[0]).collect()
    }

    /// The shell moves out, returns and rests: the rise is short enough to be perceived as immediate, and nothing
    /// continues after the flake.
    #[test]
    fn a_flake_lands_once_and_then_it_is_still() {
        for (long, loud) in [(LANDS[0], SOFT[0]), (LANDS[1], SOFT[1]), (WET_LANDS[1], HEAVY[1])] {
            let given = one(long, loud);
            let went = shell(&given);
            let top = went.iter().fold(0.0f64, |a, x| a.max(x.abs()));
            assert!((top / f64::from(loud * SNOW_IS) - 1.0).abs() < 0.03, "as strong as meant: {top}");
            // Displacement of the shell: out once, back to its starting point, then at rest.
            let ends = 4800 + (long * RATE) as usize;
            let (mut pace, mut way) = (0.0f64, vec![0.0f64]);
            went.iter().for_each(|x| { pace += x; way.push(way[way.len() - 1] + pace); });
            let farthest = way.iter().fold(0.0f64, |a, x| a.max(x.abs()));
            assert!(way[ends + 10..].iter().all(|x| x.abs() < 0.02 * farthest) && went[ends + 10..].iter().all(|x| x.abs() < 0.02 * top), "it rings");
            let turns = way[4800..ends].windows(3).filter(|w| w[1].abs() > 0.1 * farthest && (w[1] - w[0]) * (w[2] - w[1]) < 0.0).count();
            assert_eq!(turns, 1);
            let felt = levels(&given, 3);
            let highest = felt.iter().copied().fold(f32::MIN, f32::max);
            let at = felt.iter().position(|x| *x == highest).unwrap();
            let [up, away] = [felt[..at].iter().rev().position(|x| *x < highest - 20.0).unwrap(), felt[at..].iter().position(|x| *x < highest - 20.0).unwrap()];
            println!("{:.0} ms: {highest:.1} dB, up in {up} ms, away in {away}", long * 1000.0);
            assert!((6..=12).contains(&up) && away <= 24, "{up} {away}");
            assert!(given.windows(2).all(|w| (w[1] - w[0]).abs() < 0.004), "no edge in it");
        }
    }

    /// Each flake is as noticeable as a large raindrop or a footstep while jogging, and the wet ones are heavier.
    #[test]
    fn each_flake_is_noticeable_and_none_is_an_impact() {
        for (lands, loud, dbs) in [(LANDS, SOFT, 19.5..21.8), (WET_LANDS, HEAVY, 22.0..23.5)] {
            for large in [0.0, 0.5, 1.0] {
                let is = over(&one(mix(lands, large), mix(loud, large)));
                println!("{:.0} ms, {:.3}: {is:.1} dB", mix(lands, large) * 1000.0, mix(loud, large));
                assert!(dbs.contains(&is), "{large}: {is}");
            }
        }
    }

    /// All flakes within `seconds`: the time (s), the hand and the level of each.
    fn landed(flakes: &mut Flakes, seconds: f32, hard: f32, fast: f32) -> Vec<(f32, usize, f32)> {
        let mut all = Vec::new();
        for i in 0..(seconds * RATE) as usize / STEP {
            flakes.step(hard, fast, 0.0, None);
            // Flakes that have not started yet are the new ones.
            let new = flakes.on[..flakes.n].iter().filter(|f| f.at <= 0.0);
            all.extend(new.map(|f| (((i * STEP) as f32 - f.at) / RATE, usize::from(f.loud[1] > f.loud[0]), f.loud[0].max(f.loud[1]))));
            flakes.add(&mut [[0.0; 2]; STEP]);
        }
        all
    }

    #[test]
    fn each_is_for_itself_and_comes_by_chance() {
        for (hard, many) in [(0.2, 1.29), (0.5, 2.55), (1.0, 4.65)] {
            let all = landed(&mut Flakes::new(7), 900.0, hard, 0.0);
            let gaps: Vec<f32> = all.windows(2).map(|w| w[1].0 - w[0].0).collect();
            let mean = gaps.iter().sum::<f32>() / gaps.len() as f32;
            let uneven = (gaps.iter().map(|g| (g - mean).powi(2)).sum::<f32>() / gaps.len() as f32).sqrt() / mean;
            let least = gaps.iter().fold(9.0f32, |a, g| a.min(*g));
            let own = [0, 1].map(|hand| all.iter().filter(|f| f.1 == hand).map(|f| f.0).collect::<Vec<_>>());
            let same = own.iter().flat_map(|of| of.windows(2).map(|w| w[1] - w[0])).fold(9.0f32, f32::min);
            let wet = all.iter().filter(|f| f.2 >= HEAVY[0]).count() as f32 / all.len() as f32;
            println!("{hard}: {:.2} a second, {least:.3} s apart at least, {same:.3} in one hand, {uneven:.2} uneven, {:.0}% on the left, {:.0}% wet", 1.0 / mean, 100.0 * own[0].len() as f32 / all.len() as f32, wet * 100.0);
            assert!((1.0 / mean / many - 1.0).abs() < 0.08 && least > 0.99 * APART && same > 1.98 * APART && uneven > 0.6, "{hard}");
            assert!((own[0].len() as f32 / own[1].len() as f32 - 1.0).abs() < 0.12 && (WET - 0.03..WET + 0.03).contains(&wet), "{hard}");
        }
        // At speed there are more flakes, and they are slightly stronger, but they never become a patter.
        let of = |hard: f32, fast: f32| {
            let all = landed(&mut Flakes::new(3), 600.0, hard, fast);
            (all.len() as f32 / 600.0, all.iter().map(|f| f.2).sum::<f32>() / all.len() as f32)
        };
        let [stands, rides, storm] = [of(0.5, 0.0), of(0.5, 30.0), of(1.0, 30.0)];
        assert!((1.85..2.15).contains(&(rides.0 / stands.0)) && (1.2..1.3).contains(&(rides.1 / stands.1)), "{stands:?} {rides:?}");
        assert!((5.8..DENSEST).contains(&storm.0), "{storm:?}");
        for fast in [f32::NAN, f32::INFINITY, -5.0] {
            assert!(landed(&mut Flakes::new(3), 20.0, 0.5, fast).len() > 20, "{fast}");
        }
    }

    /// Footsteps of 100 ms every 0.5 s (walking) or 0.8 s (sneaking): no flake lands on one. Between them the rate is
    /// as usual, or 0 if so configured. Once the player stands still, the flakes return.
    #[test]
    fn no_flake_coincides_with_a_step() {
        for (every, wanted) in [(0.5, true), (0.8, true), (0.5, false), (0.8, false)] {
            let mut flakes = Flakes::new(12);
            let (mut on, mut between, mut open) = (0, 0, 0.0f32);
            for i in 0..(300.0 * RATE) as usize / STEP {
                let since = (i * STEP) as f32 / RATE % every;
                flakes.step(1.0, 0.0, 0.0, (since < 0.1).then_some(wanted));
                let new = flakes.on[..flakes.n].iter().filter(|f| f.at <= 0.0).count();
                if since < 0.147 { on += new } else { (between, open) = (between + new, open + STEP as f32 / RATE) }
                flakes.add(&mut [[0.0; 2]; STEP]);
            }
            println!("a step each {every} s: {on} with one, {:.2} a second between them", between as f32 / open);
            assert!(on == 0 && if wanted { (4.0..5.2).contains(&(between as f32 / open)) } else { between == 0 }, "{on} {between} {open}");
            assert!(landed(&mut flakes, 5.0, 1.0, 0.0).len() > 12);
        }
    }

    /// Every perceptible touch in one hand: its peak level (dB above the perception threshold) and its rise time (ms).
    fn touches(of: &[[f32; 2]], hand: usize) -> Vec<(f32, usize)> {
        let felt = levels(&of.iter().map(|x| x[hand]).collect::<Vec<_>>(), 3);
        let highest = |i: usize| felt[i] > 4.0 && felt[i - 30..i].iter().all(|x| *x < felt[i]) && felt[i + 1..i + 30].iter().all(|x| *x <= felt[i]);
        (120..felt.len() - 130).filter(|&i| highest(i)).map(|i| (felt[i], felt[i - 120..i].iter().rev().position(|x| *x < felt[i] - 14.0).unwrap_or(120))).collect()
    }

    /// Steepest rise of the shell's movement as a share of its peak, per millisecond.
    fn sudden(of: &[[f32; 2]]) -> f64 {
        let went = shell(&of.iter().map(|x| x[0]).collect::<Vec<_>>());
        let most = |of: &mut dyn Iterator<Item = f64>| of.fold(0.0f64, |a, x| a.max(x.abs()));
        48.0 * most(&mut went.windows(2).map(|w| w[1] - w[0])) / most(&mut went.iter().copied())
    }

    /// Snow is clearly different from rain, which consists of many hard drops, and from wind, which swells or persists.
    #[test]
    fn snow_is_clearly_different_from_rain_and_from_wind() {
        const SECONDS: f32 = 60.0;
        for hard in [0.2, 0.5, 1.0] {
            let (mut rain, mut drops) = (Rain::new(5), vec![[0.0; 2]; (SECONDS * RATE) as usize]);
            rain.anew = true;
            drops.chunks_mut(480).for_each(|block| rain.add(block, How { hard, on: On::Player, strength: RAIN_IS, fast: 0.0 }));
            drops.iter_mut().flatten().for_each(|x| *x *= super::super::LOUDER);
            let (mut flakes, mut snow) = (Flakes::new(5), vec![[0.0; 2]; (SECONDS * RATE) as usize]);
            for piece in snow.chunks_mut(STEP) {
                flakes.step(hard, 0.0, 0.0, None);
                flakes.add(piece);
            }
            snow.iter_mut().flatten().for_each(|x| *x *= SNOW_IS);
            let [rain, snow_is] = [&drops, &snow].map(|of| {
                let mut all: Vec<_> = (0..2).flat_map(|hand| touches(of, hand)).collect();
                all.sort_by(|a, b| a.0.total_cmp(&b.0));
                let at = |part: f32| all[(all.len() as f32 * part) as usize].0;
                (all.len() as f32 / SECONDS, at(0.5), at(0.9), all.iter().map(|t| t.1).max().unwrap())
            });
            // Share of the time during which anything is perceptible in either hand.
            let [left, right] = [0, 1].map(|hand| levels(&snow.iter().map(|x| x[hand]).collect::<Vec<_>>(), 3));
            let there = left.iter().zip(&right).filter(|(l, r)| l.max(**r) > 0.0).count() as f32 / left.len() as f32;
            let [tick, touch] = [sudden(&drops), sudden(&snow)];
            println!("{hard}: rain {rain:.1?}, snow {snow_is:.1?} (a second, the usual and the strong ones in dB, the slowest in ms), {tick:.2} and {touch:.2} sudden, there {:.0}% of the time", there * 100.0);
            assert!(rain.0 > 2.5 * snow_is.0 && touch < 0.65 * tick, "{hard}: fewer and softer");
            assert!(snow_is.3 <= 16 && there < 0.16, "{hard}: nothing swells, and between them there is nothing");
        }
    }
}
