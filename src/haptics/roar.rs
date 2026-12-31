//! The roar of the engine before a gear change in both hands, with the course that crate::roar gives: the title's own sound of this engine
//! (motor.rs), which revving.rs adds with the gain that [`Roar::step`] returns.
//!
//! While the title does not mix such a sound, single pulses take its place, at half the rate of revolutions of an ordinary car: 48 per second
//! at the redline. They alternate between the hands: each one gets 24 per second, which it can still tell apart. A pulse is a click, and 3 ms
//! later a push at a frequency at which the actuators are strong. Four in a row differ, like cylinders.
//!
//! It ends within [`ENDS`], at the moment in which the gear changes.

use super::LOUDER;
use super::grain::{Grains, Shape, bends};
use crate::roar::{LEVELS, Now};

/// Its strength (1: the levels of crate::roar). None: there is no roar.
pub(crate) fn wanted() -> Option<f32> {
    Some(crate::settings::haptics_roar()).filter(|by| *by > 0.0)
}

/// Pulses per second at the redline, for each [`super::revving::Sort`]. That of a car is its redline of 6200 revolutions per
/// minute divided by 128. The other engines get about the same rate, whatever their redline: with 20 per second those of a
/// truck would be single knocks, and with 100 those of a motorcycle a hum.
const RATES: [f32; 3] = [48.4, 54.0, 42.0];
/// The parts of a pulse: delay (s), frequency (Hz), shape and relative level.
const PULSE: [(f32, f32, Shape, f32); 2] = [(0.0, 205.0, Shape::Round, 0.45), (0.003, 72.0, Shape::Crisp, 0.65)];
/// Relative levels of successive pulses, their random variation (plus or minus), and the share of a pulse in the other hand.
const EACH: [f32; 4] = [1.0, 0.85, 0.62, 0.55];
const UNLIKE: f32 = 0.12;
const ACROSS: f32 = 0.12;
/// Level at the actuators at which the strongest pulse has the highest one of [`LEVELS`].
const FULL: f32 = 1.31;
/// By how much the maxima of the title's sound are above its mean strength (dB). They are 8 dB above it, but revving.rs rounds them off:
/// this makes the sound as dense as that of an engine that starts, 41 dB over 25 ms at the highest one of [`LEVELS`].
const PEAKS: f32 = 2.5;
/// Time in which it ends (s); in which its gain follows the course (s); and those in which the other effects of the engine
/// make way for it and return (s).
const ENDS: f32 = 0.010;
const FOLLOWS: f32 = 0.008;
const ASIDE: [f32; 2] = [0.060, 0.100];

pub(super) struct Roar {
    grains: Grains,
    now: Now,
    by: Option<f32>,
    /// Time until the next pulse as a share of their interval, number of pulses in this roar, and the hand of the first one.
    after: f32,
    nth: usize,
    first: usize,
    /// Gain with which it ends, before and after the current step, and gain of the title's sound.
    ends: [f32; 2],
    own: f32,
    /// Share of the other effects of the engine.
    rest: f32,
    /// Whether it is felt now.
    on: bool,
    /// For the log, since the last summary: number of roars, their duration, and that of the title's sound in them (s).
    told: (u32, [f32; 2]),
}

impl Roar {
    pub(super) fn new(seed: u64) -> Self {
        Self { grains: Grains::new(seed), now: Now::Rests, by: None, after: 0.0, nth: 0, first: 0, ends: [0.0; 2], own: 0.0, rest: 1.0, on: false, told: (0, [0.0; 2]) }
    }

    /// Called before each block. `by`: as [`wanted`] returns it.
    pub(super) fn turn(&mut self, now: Now, by: Option<f32>) {
        (self.now, self.by) = (if by.is_some() { now } else { Now::Rests }, by);
    }

    /// The next `dt` seconds. `share`: engine speed as a share of the redline; `sort`: type of the vehicle; `heard`: whether
    /// the title mixes a sound of this engine. Returns the gain of that sound.
    pub(super) fn step(&mut self, dt: f32, share: f32, sort: usize, heard: bool) -> f32 {
        let toward = |is: f32, to: f32, time: f32| is + (to - is).clamp(-dt / time, dt / time);
        let aside = self.now == Now::Silent || self.now != Now::Rests && !heard;
        self.rest = toward(self.rest, f32::from(u8::from(!aside)), ASIDE[usize::from(!aside)]);
        let (Now::Roars(level), Some(by)) = (self.now, self.by) else {
            self.ends = [self.ends[1], toward(self.ends[1], 0.0, ENDS)];
            self.on = false;
            return self.own * self.ends[1];
        };
        if !self.on {
            // It begins with a pulse, each time in the other hand.
            (self.after, self.nth, self.first, self.own) = (0.0, 0, 1 - self.first, 0.0);
            self.told.0 += 1;
        }
        (self.on, self.ends) = (true, [self.ends[1], 1.0]);
        self.told.1 = [self.told.1[0] + dt, self.told.1[1] + if heard { dt } else { 0.0 }];
        let loud = |level: f32| 10f32.powf(level / 20.0) * by;
        self.own += (if heard { loud(level - PEAKS) } else { 0.0 } - self.own) * (dt / FOLLOWS).min(1.0);
        let rate = RATES[sort.min(2)] * share.clamp(0.5, 1.1);
        if !heard {
            self.after -= dt * rate;
            while self.after < 0.0 {
                let after = dt + self.after / rate;
                let loud = loud(level - LEVELS[1]) * FULL * EACH[self.nth % 4] * self.grains.unlike(UNLIKE);
                self.pulse(after.max(0.0), loud);
                (self.nth, self.after) = (self.nth + 1, self.after + 1.0);
            }
        }
        self.own
    }

    fn pulse(&mut self, after: f32, loud: f32) {
        let hand = (self.first + self.nth) % 2;
        for (hand, part) in [(hand, 1.0), (1 - hand, ACROSS)] {
            for (late, hz, shape, by) in PULSE {
                // All with the same polarity, as the rhythm would otherwise not be felt as a pitch.
                self.grains.lone(after + late, hz, shape, loud * by * part, hand, true);
            }
        }
    }

    /// Adds the pulses of the current step to `piece`, at the level of the title's mix.
    pub(super) fn add(&mut self, piece: &mut [[f32; 2]]) {
        if self.grains.rests() {
            return;
        }
        let mut own = [[0.0f32; 2]; super::revving::STEP];
        let own = &mut own[..piece.len()];
        self.grains.add(own, 1.0);
        let ([was, is], len) = (self.ends, own.len() as f32);
        for (i, (to, x)) in piece.iter_mut().zip(own).enumerate() {
            let by = was + (is - was) * (i + 1) as f32 / len;
            *to = [0, 1].map(|hand| to[hand] + by * bends(x[hand]) / LOUDER);
        }
    }

    /// Share of the other effects of the engine (0 to 1): it takes their place.
    pub(super) fn rest(&self) -> f32 {
        self.rest
    }

    /// Whether any of it is felt.
    pub(super) fn there(&self) -> bool {
        self.ends[1] > 0.0
    }

    /// Whether it needs the title's sound.
    pub(super) fn listens(&self) -> bool {
        self.by.is_some()
    }

    /// Expected level of the pulses at the actuators.
    pub(super) fn soon(&self) -> f32 {
        bends(self.grains.levels().into_iter().fold(0.0, f32::max))
    }

    /// Summary for the log since the last call; None: it was not felt.
    pub(super) fn told(&mut self) -> Option<String> {
        let (many, [time, own]) = std::mem::take(&mut self.told);
        (many > 0).then(|| format!("{many} roars before a gear or at the limiter, {time:.1} s, {:.0}% of it with the game's own sound", 100.0 * own / time.max(0.01)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt;
    use super::super::rain::RATE;
    use super::super::revving::STEP;
    use super::*;

    /// The pulses of each hand at the actuators with this level by the time (None: no roar), for a sort of vehicle at its redline.
    fn hands(seconds: f32, sort: usize, level: impl Fn(f32) -> Option<f32>) -> [Vec<f32>; 2] {
        let (mut roar, mut all) = (Roar::new(3), vec![[0.0f32; 2]; (seconds * RATE) as usize / STEP * STEP]);
        for (i, piece) in all.chunks_mut(STEP).enumerate() {
            let t = (i * STEP) as f32 / RATE;
            roar.turn(level(t).map_or(Now::Rests, Now::Roars), Some(1.0));
            roar.step(STEP as f32 / RATE, 1.0, sort, false);
            roar.add(piece);
        }
        [0, 1].map(|hand| all.iter().map(|x| x[hand] * LOUDER).collect())
    }

    /// The highest level in either hand between two times (s).
    fn top(of: &[Vec<f32>; 2], from: f32, to: f32) -> f32 {
        of.iter().map(|x| felt::levels(x, 3)[(1000.0 * from) as usize..(1000.0 * to) as usize].iter().copied().fold(f32::MIN, f32::max)).fold(f32::MIN, f32::max)
    }

    #[test]
    fn it_has_the_level_that_it_is_given_and_ends_at_once() {
        for sort in 0..3 {
            for level in LEVELS {
                let all = hands(1.0, sort, |t| (0.2..0.8).contains(&t).then_some(level));
                let is = top(&all, 0.2, 0.8);
                println!("{sort}: {level} dB, {is:.1}");
                assert!((is - level).abs() < 1.8 && all.iter().flatten().all(|x| x.abs() <= 1.0));
                assert!(top(&all, 0.0, 0.19) < -20.0 && all.iter().all(|x| x[(0.812 * RATE) as usize..].iter().all(|x| *x == 0.0)));
            }
        }
        // It climbs.
        let all = hands(0.6, 0, |t| (t < 0.5).then(|| 24.0 + 36.0 * t));
        let is = [0.05, 0.15, 0.25, 0.35, 0.45].map(|t| top(&all, t - 0.05, t + 0.05));
        println!("{is:.1?}");
        assert!(is.windows(2).all(|is| is[1] > is[0] + 1.5));
    }

    /// The pulses come 48 times per second in a car at its redline, and change sides each time.
    #[test]
    fn the_hands_take_turns() {
        let all = hands(1.0, 0, |_| Some(42.0));
        let [left, right] = all.each_ref().map(|x| felt::levels(x, 3));
        let mut last = usize::MAX;
        let sides: Vec<bool> = (0..1000).filter(|&ms| {
            let now = left[ms].max(right[ms]);
            let is = now > 32.0 && (last == usize::MAX || ms > last + 10) && (ms.saturating_sub(8)..(ms + 9).min(1000)).all(|i| left[i].max(right[i]) <= now);
            last = if is { ms } else { last };
            is
        }).map(|ms| left[ms] > right[ms]).collect();
        println!("{} pulses", sides.len());
        assert!((44..=52).contains(&sides.len()) && sides.windows(2).filter(|side| side[0] == side[1]).count() <= 1);
    }
}
