//! Rustle: noise in a band of frequencies, of which the level swells and falls. For contacts that consist of very many small
//! parts, such as leaves and water: single grains (grain.rs) would be felt as a rattle.
//!
//! The level comes from two sources, which add up: swells of a given course ([`Hiss::swell`]), and a level that follows a
//! movement ([`Hiss::holds`]). All levels are shares of the actuators' range before the gain of [`Hiss::add`].

use std::f32::consts::PI;

use super::passing::{Band, CREST, IS};
use super::rain::{Dice, RATE, mix};

/// One swell. All times in seconds.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Swell {
    /// Time until it begins, duration, and the share of the duration in which it rises.
    pub after: f32,
    pub long: f32,
    pub rises: f32,
    /// Centre frequency at its crest and at its end (Hz).
    pub hz: [f32; 2],
    /// Level at its crest in each hand.
    pub loud: [f32; 2],
}

impl Swell {
    /// Level relative to the crest at `t` seconds after the beginning: without a step at either end.
    fn at(&self, t: f32) -> f32 {
        let (x, rises) = (t / self.long, self.rises.clamp(0.05, 0.95));
        if !(0.0..1.0).contains(&x) {
            0.0
        } else if x < rises {
            0.5 - 0.5 * (PI * x / rises).cos()
        } else {
            0.5 + 0.5 * (PI * (x - rises) / (1.0 - rises)).cos()
        }
    }
}

/// Maximum number of swells at the same time: both legs, and the next one of each.
const MOST: usize = 6;
/// Length of the pieces in which the level is updated (frames).
const STEP: usize = 64;
/// Time constants with which the held level rises and falls (s).
const HOLDS: [f32; 2] = [0.030, 0.090];
/// The level varies irregularly, as the parts are not evenly distributed: mean time between two changes, and time constant of a
/// change (s). The usual values; for coarse material see [`Hiss::coarse`].
const FLUTTERS: [f32; 2] = [0.060, 0.018];
/// Lower levels count as silence.
const NOTHING: f32 = 0.0004;

pub(super) struct Hiss {
    dice: Dice,
    band: Band,
    /// The swells, each with its position (frames; negative: it has not begun).
    swells: [Option<(i32, Swell)>; MOST],
    /// The held level in each hand: as it is and as it is to be; and its frequency (Hz).
    held: [f32; 2],
    to: [f32; 2],
    hz: f32,
    /// The varying factor of each hand: as it is and as it is to be, and the time until the next change (s).
    flutter: [[f32; 3]; 2],
    /// Lowest value of that factor, and its times ([`FLUTTERS`]).
    least: f32,
    flutters: [f32; 2],
    /// Level at the end of the last piece, after the gain.
    loud: [f32; 2],
}

impl Hiss {
    /// `least`: lowest factor by which the level varies irregularly.
    pub(super) const fn new(seed: u64, least: f32) -> Self {
        Self::coarse(seed, least, FLUTTERS)
    }

    /// The same for a material that breaks in pieces: `flutters` are the mean time between two changes of the level, and the time
    /// constant of a change (s).
    pub(super) const fn coarse(seed: u64, least: f32, flutters: [f32; 2]) -> Self {
        Self { dice: Dice(seed | 1), band: Band::NEW, swells: [None; MOST], held: [0.0; 2], to: [0.0; 2], hz: 200.0, flutter: [[1.0, 1.0, 0.0]; 2], least, flutters, loud: [0.0; 2] }
    }

    /// Adds a swell. If there are too many, the one that is nearest to its end is replaced.
    pub(super) fn swell(&mut self, swell: Swell) {
        let is = |x: f32| x.is_finite();
        if !(swell.long > 0.0 && is(swell.after) && swell.hz.into_iter().chain(swell.loud).all(is)) {
            return;
        }
        let left = |slot: &Option<(i32, Swell)>| slot.map_or(f32::MIN, |(at, swell)| swell.long * RATE - at as f32);
        if let Some(slot) = self.swells.iter_mut().min_by(|a, b| left(a).total_cmp(&left(b))) {
            *slot = Some((-((swell.after.max(0.0) * RATE) as i32), swell));
        }
    }

    /// The level that a movement has now in each hand, until the next call.
    pub(super) fn holds(&mut self, to: [f32; 2], hz: f32) {
        self.to = to.map(|x| if x.is_finite() { x.max(0.0) } else { 0.0 });
        if hz.is_finite() && self.to != [0.0; 2] {
            self.hz = hz;
        }
    }

    /// Nothing is under way, and nothing is to come.
    pub(super) fn rests(&self) -> bool {
        self.swells.iter().all(Option::is_none) && self.held == [0.0; 2] && self.to == [0.0; 2] && self.loud == [0.0; 2]
    }

    /// Highest level that is under way or begins within this many frames, before the gain (order.rs).
    pub(super) fn soon(&self, frames: i32) -> f32 {
        let near = self.swells.iter().flatten().filter(|(at, _)| *at > -frames);
        near.fold(self.held[0].max(self.held[1]), |most, (at, swell)| {
            let rest = if (*at as f32) < swell.rises * swell.long * RATE { 1.0 } else { swell.at(*at as f32 / RATE) };
            most.max(rest * swell.loud[0].max(swell.loud[1]))
        })
    }

    pub(super) fn add(&mut self, block: &mut [[f32; 2]], gain: f32) {
        if self.rests() {
            return;
        }
        for piece in block.chunks_mut(STEP) {
            let long = piece.len() as f32 / RATE;
            for (is, to) in self.held.iter_mut().zip(self.to) {
                *is += (to - *is) * (long / HOLDS[usize::from(to < *is)]).min(1.0);
                if to == 0.0 && *is < NOTHING {
                    *is = 0.0;
                }
            }
            let (mut power, mut hz, mut most) = (self.held.map(|x| x * x), self.hz, self.held[0].max(self.held[1]));
            for slot in &mut self.swells {
                let Some((at, swell)) = slot else { continue };
                *at += piece.len() as i32;
                let t = *at as f32 / RATE;
                let loud = swell.loud.map(|loud| loud * swell.at(t));
                power = [0, 1].map(|hand| power[hand] + loud[hand] * loud[hand]);
                if loud[0].max(loud[1]) > most {
                    (most, hz) = (loud[0].max(loud[1]), mix(swell.hz, ((t / swell.long - swell.rises) / (1.0 - swell.rises)).clamp(0.0, 1.0)));
                }
                if t >= swell.long {
                    *slot = None;
                }
            }
            let to: [f32; 2] = std::array::from_fn(|hand| {
                let loud = power[hand].sqrt() * self.flutters(hand, long) * gain;
                if loud > NOTHING * gain { loud } else { 0.0 }
            });
            if to == [0.0; 2] && self.loud == [0.0; 2] {
                continue;
            }
            let (band, whole) = (Band::at(hz), 1.0 / (CREST * IS * (hz / 100.0).sqrt()));
            let (from, many) = (std::mem::replace(&mut self.loud, to), piece.len() as f32);
            for (n, frame) in (1u16..).zip(piece.iter_mut()) {
                let part = f32::from(n) / many;
                self.dice.roll();
                let noise = [self.dice.0 as u32 as i32, (self.dice.0 >> 32) as u32 as i32].map(|n| n as f32 / 4_294_967_296.0);
                let made = self.band.step(noise, band).map(|x| x * whole);
                *frame = [0, 1].map(|hand| frame[hand] + made[hand] / (1.0 + made[hand] * made[hand]).sqrt() * mix([from[hand], to[hand]], part));
            }
        }
    }

    /// The varying factor of this hand, `long` seconds later.
    fn flutters(&mut self, hand: usize, long: f32) -> f32 {
        let ([every, takes], least) = (self.flutters, self.least);
        let [is, to, left] = &mut self.flutter[hand];
        *left -= long;
        if *left <= 0.0 {
            (*to, *left) = (mix([least, 1.0], self.dice.roll()), every * (0.4 + 0.6 * self.dice.gap()));
        }
        *is += (*to - *is) * (long / takes).min(1.0);
        *is
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt;
    use super::super::grain::tests::between;
    use super::*;

    fn runs(hiss: &mut Hiss, seconds: f32, block: usize) -> Vec<[f32; 2]> {
        let mut all = vec![[0.0; 2]; (seconds * RATE) as usize];
        all.chunks_mut(block).for_each(|piece| hiss.add(piece, 1.0));
        all
    }

    const ONE: Swell = Swell { after: 0.1, long: 0.4, rises: 0.3, hz: [200.0, 160.0], loud: [0.2, 0.05] };

    #[test]
    fn a_swell_rises_and_falls_once_without_a_gap_or_a_step() {
        let mut hiss = Hiss::new(5, 0.6);
        hiss.swell(ONE);
        assert!((hiss.soon(9600) - 0.2).abs() < 1e-6 && hiss.soon(2400) == 0.0);
        let all = runs(&mut hiss, 0.7, 480);
        assert!(hiss.rests() && all[..4700].iter().chain(&all[24_200..]).all(|x| *x == [0.0; 2]));
        assert!(all.iter().flatten().all(|x| x.abs() <= 0.2));
        // Level every 20 ms: it has one crest, about a third after the beginning, and no gap in between.
        let mean = |seed: u64, ms: usize| { let mut hiss = Hiss::new(seed, 0.6); hiss.swell(ONE); runs(&mut hiss, 0.7, 480)[48 * ms..48 * (ms + 20)].iter().map(|x| x[0] * x[0]).sum::<f32>() };
        let of: Vec<f32> = (100..500).step_by(20).map(|ms| (0..40).map(|seed| mean(2 * seed + 1, ms)).sum::<f32>()).collect();
        let top = of.iter().copied().fold(0.0, f32::max);
        let crest = of.iter().position(|x| *x == top).unwrap();
        assert!((4..=8).contains(&crest) && of[2..14].iter().all(|x| *x > 0.12 * top), "{crest}: {of:?}");
        // The other hand has a quarter of the level.
        let [left, right] = [0, 1].map(|hand| all.iter().map(|x| x[hand] * x[hand]).sum::<f32>().sqrt());
        assert!((3.0..5.5).contains(&(left / right)), "{left} {right}");
    }

    #[test]
    fn it_is_noise_in_a_band_and_no_rattle() {
        for hz in [130.0, 170.0, 230.0] {
            let mut hiss = Hiss::new(9, 0.6);
            hiss.holds([0.2; 2], hz);
            let own: Vec<f32> = runs(&mut hiss, 6.0, 480)[24_000..].iter().map(|x| x[0]).collect();
            let [low, inside, high] = [between(&own, 5, 70), between(&own, (0.6 * hz) as usize, (1.6 * hz) as usize), between(&own, 420, 900)];
            assert!(low < 0.04 && inside > 0.75 && high < 0.06, "{hz}: {low} {inside} {high}");
            // Between separate pulses the level would fall to zero.
            let hull: Vec<f32> = own.chunks(960).map(|c| (c.iter().map(|x| x * x).sum::<f32>() / 960.0).sqrt()).collect();
            let mean = hull.iter().sum::<f32>() / hull.len() as f32;
            let gaps = hull.iter().filter(|x| **x < 0.25 * mean).count() as f32 / hull.len() as f32;
            println!("{hz} Hz: {:.1} dB, {:.1} dB over 100 ms, {:.1}% gaps", felt::over(&own), felt::levels(&own, 100)[1000..4000].iter().sum::<f32>() / 3000.0, 100.0 * gaps);
            assert!(gaps < 0.04, "{hz}: {gaps}");
        }
    }

    #[test]
    fn the_held_level_follows_a_movement_and_ends() {
        let mut hiss = Hiss::new(3, 0.6);
        hiss.holds([0.3, 0.0], 200.0);
        let all = runs(&mut hiss, 0.5, 128);
        assert!(all[12_000..].iter().any(|x| x[0].abs() > 0.1) && all.iter().all(|x| x[1] == 0.0));
        hiss.holds([f32::NAN, 0.0], f32::NAN);
        runs(&mut hiss, 1.5, 128);
        assert!(hiss.rests());
    }

    #[test]
    fn the_blocks_and_invalid_values_do_not_matter() {
        let of = |n: usize| { let mut hiss = Hiss::new(41, 0.6); hiss.holds([0.2; 2], 180.0); hiss.swell(ONE); runs(&mut hiss, 20.0, n).iter().map(|x| x[0] * x[0]).sum::<f32>() };
        let whole = of(480);
        for n in [32, 128, 441, 1056] {
            assert!((of(n) / whole - 1.0).abs() < 0.1, "{n}");
        }
        let mut hiss = Hiss::new(1, 0.6);
        for odd in [Swell { long: 0.0, ..ONE }, Swell { long: f32::NAN, ..ONE }, Swell { after: f32::INFINITY, ..ONE }, Swell { loud: [f32::NAN; 2], ..ONE }] {
            hiss.swell(odd);
        }
        assert!(hiss.rests());
        (0..20).for_each(|_| hiss.swell(ONE));
        assert!(runs(&mut hiss, 1.0, 480).iter().flatten().all(|x| x.is_finite() && x.abs() < 0.6) && hiss.rests());
    }
}
