//! Wind on the hands. At present nothing plays this effect, and the menu has no option for it.
//!
//! The wind consists of clouds of very fine grains (grain.rs), which are not perceived individually. A cloud swells
//! within some tenths of a second and moves from one hand to the other; this movement is what identifies it as wind. A
//! light wind comes in breaths: each one moves back and forth, fainter with every pass, followed by silence. The
//! stronger the wind, the shorter the interval to the next one. In a storm the clouds merge, most of them coming from
//! the side of the wind, with a murmur beneath them during a gust. While riding, they stream past from the middle to
//! both sides.
// Not used by any effect yet; compiled for the tests only (haptics.rs).
#![allow(dead_code)]

use std::f32::consts::PI;

use super::grain::{Grains, Shape};
use super::rain::{Dice, RATE, STEP, Wanders, mix};
use super::soft::Filter;

/// Intensity of a light and of a fresh wind, and the average interval between two breaths in each (s); and the maximum
/// interval.
const HARD: [f32; 2] = [0.2, 0.5];
const EACH: [f32; 2] = [4.0, 1.6];
const RAREST: f32 = 6.0;
/// Range of intensity over which the share of clouds that cross from one hand to the other rises from none to all; and
/// the corresponding range of the wind speed (m/s) for a player on foot.
const STORM: [f32; 2] = [0.55, 0.85];
const FAST: [f32; 2] = [6.0, 12.0];

// All levels refer to the signal at the actuators at a strength of 100%; 1 is their full scale.
/// Peak level of a grain at the loudest point of its cloud, and its random variation: single grains are not perceived.
/// `TOGETHER`: factor for the clouds in a storm, several of which overlap.
const FINE: f32 = 0.084;
const ALIKE: f32 = 0.10;
const TOGETHER: f32 = 0.60;
/// Grains per second, and the random variation of their intervals. The grains have to merge: at 34 per second each one
/// is still perceived as a tap, at 70 only the cloud is.
const GRAINS: f32 = 70.0;
const UNEVEN: f32 = 0.35;
/// Frequency of the grains at the beginning and at the end of a cloud (Hz).
const SINKS: [f32; 2] = [168.0, 128.0];

/// Breath: duration of each pass (s), total duration (s), share of the level that is left for each following pass, and
/// the positions of the start and of the turning points (1: entirely on one side).
const WAY: [f32; 2] = [0.45, 0.70];
const FALLS: [f32; 2] = [1.3, 2.2];
const LEFT: [f32; 2] = [0.65, 0.75];
const OUT: [f32; 4] = [1.0, 0.95, 0.75, 0.55];
/// Share of the breaths with one more pass.
const ONCE_MORE: f32 = 0.45;
/// Cloud that crosses from one hand to the other: interval to the next one in a storm (s), which is divided by the
/// intensity in a lighter wind (by `LIGHTEST` at least); attack and decay times (s); and how far it gets on the other
/// side.
const GUST: f32 = 0.75;
const LIGHTEST: f32 = 0.3;
const SWELLS: [f32; 2] = [0.5, 0.9];
const DIES: [f32; 2] = [0.7, 1.2];
const ACROSS: f32 = 0.45;
/// Share of the clouds that come from the side of the wind; and the time scale on which the wind changes sides (s).
const FROM_THERE: f32 = 0.85;
const TURNS: f32 = 20.0;
/// Riding: the speed (m/s) from which the clouds stream past, and the one at which they are quickest. It includes the
/// wind, and therefore also applies to a stationary vehicle. Then the duration of a cloud and the interval to the next
/// one (s) at these two speeds, for a fresh wind; in a light wind the interval is up to `LIGHT` times as long.
const RIDES: [f32; 2] = [5.0, 30.0];
const BY: [f32; 2] = [0.85, 0.38];
const NEXT: [f32; 2] = [0.55, 0.22];
const LIGHT: f32 = 1.7;

/// Murmur: RMS level during a strong gust, and its frequency range (Hz).
const MURMUR: f32 = 0.017;
const MURMURS: [f32; 2] = [110.0, 180.0];

/// Time constant with which the speed is followed (s).
const FOLLOWS: f32 = 0.8;
/// Maximum number of simultaneous clouds, and of breaths among them.
const CLOUDS: usize = 5;
const BREATHS: usize = 2;

/// Movement of a cloud.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Goes {
    /// Back and forth between the hands: a breath.
    Sways,
    /// Once from one hand to the other.
    Blows,
    /// From the middle to one side.
    Streams,
}

#[derive(Clone, Copy)]
struct Cloud {
    goes: Goes,
    /// Time since the start (s), the duration of each pass (s; 0: no such pass), and the time until the next grain (s).
    at: f32,
    ways: [f32; 4],
    next: f32,
    /// Side from which the cloud comes, or to which it streams: -1 = left, 1 = right.
    from: f32,
    loud: f32,
    /// Share of the level that is left for each following pass.
    left: f32,
}

/// Smooth transition from 0 to 1.
fn ease(x: f32) -> f32 {
    0.5 - 0.5 * (PI * x.clamp(0.0, 1.0)).cos()
}

impl Cloud {
    fn long(&self) -> f32 {
        self.ways.iter().sum()
    }

    /// Current position (-1 to 1), and the level relative to the maximum of the cloud.
    fn now(&self) -> [f32; 2] {
        let part = (self.at / self.long()).min(1.0);
        match self.goes {
            Goes::Sways => {
                let (mut way, mut since) = (0, self.at);
                while way < 3 && since >= self.ways[way] && self.ways[way + 1] > 0.0 {
                    since -= self.ways[way];
                    way += 1;
                }
                let done = (since / self.ways[way]).min(1.0);
                let ends = |n: usize| if n % 2 == 0 { self.from * OUT[n] } else { -self.from * OUT[n] };
                // The last pass ends in the middle.
                let last = way == 3 || self.ways[way + 1] == 0.0;
                let to = if last { 0.0 } else { ends(way + 1) };
                let settles = if last { (1.0 - done).powi(2) } else { 1.0 };
                // At the turning points, where the cloud is almost stationary, the level is 30% lower.
                let hangs = 1.0 - 0.3 * (2.0 * done - 1.0).powi(2);
                let comes = ease(self.at / (0.55 * self.ways[0]));
                [mix([ends(way), to], ease(done)), comes * hangs * settles * self.left.powf(way as f32 + done)]
            }
            Goes::Blows => {
                let [swells, dies, ..] = self.ways;
                let loud = if self.at < swells { ease(self.at / swells) } else { 1.0 - ease((self.at - swells) / dies) };
                [self.from * mix([1.0, -ACROSS], ease(part)), loud]
            }
            Goes::Streams => [self.from * part.powf(0.7), if part < 0.45 { ease(part / 0.45) } else { 1.0 - ease((part - 0.45) / 0.55) }],
        }
    }
}

/// Soft noise, partly identical in both hands.
struct Murmur {
    filters: [Filter; 4],
    loud: f32,
    /// Change of the level per frame within this step; and whether there is any murmur in this step.
    grows: f32,
    blows: bool,
}

impl Murmur {
    /// RMS level at the filter output before any gain, measured.
    const IS: f32 = 0.01155;

    fn new() -> Self {
        let [from, to] = MURMURS;
        Self { filters: [(from, true), (from, true), (to, false), (to, false)].map(|(hz, above)| Filter::new(hz, 0.707, above)), loud: 0.0, grows: 0.0, blows: false }
    }

    /// Moves the level towards `loud`, by the share `part` of the difference per step.
    fn to(&mut self, loud: f32, part: f32) {
        self.grows = (loud - self.loud) * part / STEP as f32;
        self.blows = self.loud > 1e-5 || self.grows > 0.0;
    }

    fn add(&mut self, dice: &mut Dice, to: &mut [[f32; 2]]) {
        for frame in to {
            self.loud += self.grows;
            // One random number for both hands: its two halves are independent of each other.
            dice.roll();
            let noise = [dice.0 as u32 as i32, (dice.0 >> 32) as u32 as i32].map(|n| n as f32 / 4_294_967_296.0);
            for side in 0..2 {
                let x = noise[side] + 0.5 * noise[1 - side];
                frame[side] += self.filters.iter_mut().fold(x, |x, f| f.step(side, x)) * self.loud;
            }
        }
    }
}

pub(super) struct Wind {
    grains: Grains,
    clouds: [Option<Cloud>; CLOUDS],
    /// Time until the next cloud (s).
    waits: f32,
    /// Direction of the wind; negative: from the left.
    wind: Wanders,
    /// Speed relative to the air (m/s, smoothed), and whether the player is in an open vehicle.
    fast: f32,
    rides: bool,
    murmur: Murmur,
}

impl Wind {
    pub(super) fn new(seed: u64) -> Self {
        Self { grains: Grains::new(seed.wrapping_mul(0x8CB9_2BA7_2F3D_8DD7)), clouds: [None; CLOUDS], waits: 0.0, wind: Wanders::default(), fast: 0.0, rides: false, murmur: Murmur::new() }
    }

    /// Starts the effect anew: all clouds are removed, and the next one follows within 0.4 s.
    pub(super) fn begin(&mut self, fast: f32) {
        (self.clouds, self.fast, self.waits) = ([None; CLOUDS], fast, 0.4 * self.grains.dice.roll());
        self.murmur = Murmur::new();
        self.grains.call_off();
    }

    /// Called instead of [`Wind::step`] while there is no wind: no further grains are scheduled, active ones play to
    /// their end, and the murmur fades out.
    pub(super) fn ends(&mut self) {
        self.clouds = [None; CLOUDS];
        self.murmur.to(0.0, 0.02);
    }

    /// Prepares the next [`STEP`] frames. `hard`: intensity of the wind (0 to 1); `fast`: speed relative to the air
    /// (m/s); `rides`: in an open vehicle, otherwise on foot; `gust`: strength of the gust (0 on average, 1 for a
    /// strong one).
    pub(super) fn step(&mut self, hard: f32, (fast, rides): (f32, bool), gust: f32) {
        const PIECE: f32 = STEP as f32 / RATE;
        let part = |x: f32, [from, all]: [f32; 2]| ((x - from) / (all - from)).clamp(0.0, 1.0);
        self.fast += (if fast > 0.0 { fast.min(99.0) } else { 0.0 } - self.fast) * (PIECE / FOLLOWS);
        self.rides = rides;
        let storm = part(hard, STORM);
        let blows = if rides { storm } else { storm.max(part(self.fast, FAST)) };
        let wind = if self.wind.step(&mut self.grains.dice, TURNS) < 0.0 { -1.0 } else { 1.0 };
        self.waits -= PIECE;
        if self.waits <= 0.0 {
            let (cloud, next) = self.cloud(hard, blows, wind, gust);
            self.waits = next * (0.75 + 0.5 * self.grains.dice.roll());
            let breaths = self.clouds.iter().flatten().filter(|c| c.goes == Goes::Sways).count();
            if (cloud.goes != Goes::Sways || breaths < BREATHS)
                && let Some(to) = self.clouds.iter_mut().find(|c| c.is_none())
            {
                *to = Some(cloud);
            }
        }
        for i in 0..CLOUDS {
            if let Some(mut cloud) = self.clouds[i] {
                self.grains_of(&mut cloud, PIECE);
                self.clouds[i] = (cloud.at < cloud.long()).then_some(cloud);
            }
        }
        // Only during a gust.
        let murmur = MURMUR * blows * ((gust - 0.4) / 1.4).clamp(0.0, 1.0);
        self.murmur.to(murmur / Murmur::IS, 0.006);
    }

    /// The next cloud, and the average time until the one after it (s).
    fn cloud(&mut self, hard: f32, blows: f32, wind: f32, gust: f32) -> (Cloud, f32) {
        let dice = &mut self.grains.dice;
        let mut any = |of: [f32; 2]| mix(of, dice.roll());
        let quick = ((self.fast - RIDES[0]) / (RIDES[1] - RIDES[0])).clamp(0.0, 1.0);
        let loud = FINE * any([0.85, 1.15]);
        let chance = if any([0.0, 1.0]) < 0.5 { -1.0 } else { 1.0 };
        let cloud = Cloud { goes: Goes::Sways, at: 0.0, ways: [0.0; 4], next: 0.0, from: chance, loud, left: any(LEFT) };
        if self.rides && self.fast > RIDES[0] {
            let ways = [mix(BY, quick) * any([0.85, 1.15]), 0.0, 0.0, 0.0];
            return (Cloud { goes: Goes::Streams, ways, ..cloud }, mix(NEXT, quick) * mix([LIGHT, 1.0], (hard / HARD[1]).min(1.0)));
        }
        if any([0.0, 1.0]) < blows {
            let from = if any([0.0, 1.0]) < FROM_THERE { wind } else { -wind };
            let loud = loud * TOGETHER * (0.18 * gust).clamp(-0.3, 0.35).exp();
            return (Cloud { goes: Goes::Blows, ways: [any(SWELLS), any(DIES), 0.0, 0.0], from, loud, ..cloud }, GUST / hard.clamp(LIGHTEST, 1.0) * (-0.25 * gust).exp());
        }
        let mut ways = [0; 3].map(|_| any(WAY));
        // The first pass is the longest or the shortest.
        ways.sort_by(f32::total_cmp);
        if any([0.0, 1.0]) < 0.5 {
            ways.reverse();
        }
        // The last pass covers only about half the distance, to the middle, and is shorter accordingly.
        let ways = if any([0.0, 1.0]) < ONCE_MORE { [ways[0], ways[1], ways[2], 0.6 * ways[2]] } else { [ways[0], ways[1], 0.7 * ways[2], 0.0] };
        let all: f32 = ways.iter().sum();
        let fresh = (hard - HARD[0]) / (HARD[1] - HARD[0]);
        let each = (EACH[0] * (EACH[1] / EACH[0]).powf(fresh)).clamp(EACH[1], RAREST);
        (Cloud { ways: ways.map(|w| w * all.clamp(FALLS[0], FALLS[1]) / all), ..cloud }, each)
    }

    /// Schedules the grains of a cloud for the next `piece` seconds.
    fn grains_of(&mut self, cloud: &mut Cloud, piece: f32) {
        while cloud.next < piece {
            let then = Cloud { at: cloud.at + cloud.next, ..*cloud };
            let [place, loud] = then.now();
            // Constant-power panning: the total strength in both hands does not depend on the position.
            let (right, left) = ((place + 1.0) * PI / 4.0).sin_cos();
            let (near, far) = (left.max(right), left.min(right));
            let side = ((1.0 - far / near) / 0.8).min(1.0) * place.signum();
            let hz = mix(SINKS, (then.at / then.long()).min(1.0)) * self.grains.unlike(0.05);
            let loud = cloud.loud * loud * near * self.grains.unlike(ALIKE);
            self.grains.touch(cloud.next, hz, Shape::Long, loud, side);
            cloud.next += self.grains.unlike(UNEVEN) / GRAINS;
        }
        (cloud.at, cloud.next) = (cloud.at + piece, cloud.next - piece);
    }

    /// Adds the effect to `to`, a part of the frames that [`Wind::step`] has prepared.
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) {
        self.grains.add(to, 1.0);
        if self.murmur.blows {
            self.murmur.add(&mut self.grains.dice, to);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `seconds` of the effect, as the actuators receive it. `gust`: strength of the gust at a time (s).
    fn made(wind: &mut Wind, seconds: f32, hard: f32, fast: f32, gust: impl Fn(f32) -> f32) -> Vec<[f32; 2]> {
        let mut all = vec![[0.0; 2]; (seconds * RATE) as usize / STEP * STEP];
        for (i, piece) in all.chunks_mut(STEP).enumerate() {
            wind.step(hard, (fast, fast > 0.0), gust((i * STEP) as f32 / RATE));
            wind.add(piece);
        }
        all
    }

    /// Usual course of the gusts.
    fn gusts(t: f32) -> f32 {
        1.3 * (t * 0.9).sin() + 0.5 * (t * 2.3).sin()
    }

    fn rms(of: &[[f32; 2]], hand: usize) -> f32 {
        (of.iter().map(|x| x[hand] * x[hand]).sum::<f32>() / of.len() as f32).sqrt()
    }

    /// RMS level per hand over 20 ms, every 5 ms.
    fn hulls(of: &[[f32; 2]]) -> Vec<[f32; 2]> {
        of.windows(960).step_by(240).map(|w| [rms(w, 0), rms(w, 1)]).collect()
    }

    fn cloud(goes: Goes, ways: [f32; 4]) -> Cloud {
        Cloud { goes, at: 0.0, ways, next: 0.0, from: 1.0, loud: 1.0, left: 0.7 }
    }

    /// Position and level of a cloud for every millisecond.
    fn way(cloud: Cloud) -> Vec<[f32; 2]> {
        (0..=(cloud.long() * 1000.0) as usize).map(|ms| Cloud { at: ms as f32 / 1000.0, ..cloud }.now()).collect()
    }

    #[test]
    fn a_breath_sways_and_ends_in_the_middle() {
        for ways in [[0.45, 0.55, 0.70, 0.42], [0.70, 0.60, 0.50, 0.30], [0.60, 0.50, 0.35, 0.0]] {
            let of = way(cloud(Goes::Sways, ways));
            let n = if ways[3] > 0.0 { 4 } else { 3 };
            let ends: Vec<usize> = (0..=n).map(|k| (ways[..k].iter().sum::<f32>() * 1000.0).round() as usize).collect();
            // From one hand to the other, over a shorter distance each time.
            let places: Vec<f32> = ends.iter().map(|&at| of[at.min(of.len() - 1)][0]).collect();
            assert!(places[..n].iter().zip(OUT).enumerate().all(|(k, (p, out))| (p - if k % 2 == 0 { out } else { -out }).abs() < 0.03), "{places:?}");
            assert!(places[n].abs() < 0.02);
            // It begins and ends at 0, and every pass is fainter than the one before.
            let tops: Vec<f32> = ends.windows(2).map(|w| of[w[0]..w[1]].iter().fold(0.0, |a, x| x[1].max(a))).collect();
            assert!(of[0][1] == 0.0 && of[of.len() - 1][1] < 0.001 && tops[0] > 0.75, "{tops:?}");
            assert!(tops.windows(2).all(|w| (0.4..0.95).contains(&(w[1] / w[0]))), "{tops:?}");
            // The position and the level never change abruptly.
            assert!(of.windows(2).all(|w| (w[1][0] - w[0][0]).abs() < 0.008 && (w[1][1] - w[0][1]).abs() < 0.012));
        }
        // A crossing cloud is on the side of the wind for most of the time; a streaming one moves outwards.
        let blown = way(cloud(Goes::Blows, [0.7, 0.9, 0.0, 0.0]));
        let there = blown.iter().map(|x| x[0] * x[1]).sum::<f32>() / blown.iter().map(|x| x[1]).sum::<f32>();
        let by = way(cloud(Goes::Streams, [0.5, 0.0, 0.0, 0.0]));
        assert!(there > 0.2 && by[0][0] == 0.0 && by[by.len() - 1][0] > 0.98 && by.windows(2).all(|w| w[1][0] >= w[0][0]), "{there}");
        assert!([&blown, &by].iter().all(|of| of[0][1] < 0.001 && of[of.len() - 1][1] < 0.001 && of.windows(2).all(|w| (w[1][1] - w[0][1]).abs() < 0.02)));
    }

    /// Measures of what is perceived: onsets per second and hand (the level doubles within 15 ms); share of the energy
    /// in the strongest tenth of the active time; and correlation of the position with the position 150 ms later.
    fn told(of: &[[f32; 2]]) -> [f32; 3] {
        let hulls = hulls(of);
        let all: Vec<f32> = hulls.iter().map(|h| h[0] * h[0] + h[1] * h[1]).collect();
        let top = all.iter().fold(0.0f32, |a, x| a.max(*x));
        let mut taps = 0;
        for hand in 0..2 {
            let mut last = 0;
            for i in 3..hulls.len() {
                if hulls[i][hand] > 2.0 * hulls[i - 3][hand] && hulls[i][hand].powi(2) > 0.03 * top {
                    taps += usize::from(i - last > 5);
                    last = i;
                }
            }
        }
        let near = |i: usize| all[i.saturating_sub(40)..(i + 40).min(all.len())].iter().any(|x| *x > 0.02 * top);
        let mut there: Vec<f32> = (0..all.len()).filter(|&i| near(i)).map(|i| all[i]).collect();
        there.sort_by(|a, b| b.total_cmp(a));
        let strongest = there[..there.len() / 10].iter().sum::<f32>() / there.iter().sum::<f32>();
        let place = |i: usize| (hulls[i][1] - hulls[i][0]) / (hulls[i][1] + hulls[i][0]);
        let both: Vec<[f32; 2]> = (0..all.len() - 30).filter(|&i| all[i].min(all[i + 30]) > 0.01 * top).map(|i| [place(i), place(i + 30)]).collect();
        let mean = [0, 1].map(|k| both.iter().map(|b| b[k]).sum::<f32>() / both.len() as f32);
        let of = |a: usize, b: usize| both.iter().map(|x| (x[a] - mean[a]) * (x[b] - mean[b])).sum::<f32>();
        [taps as f32 / 2.0 / (hulls.len() as f32 * 0.005), strongest, of(0, 1) / (of(0, 0) * of(1, 1)).sqrt()]
    }

    /// Rain and wind must be easy to tell apart: rain consists of separate points in random positions, wind is a
    /// continuous movement.
    #[test]
    fn wind_is_clearly_different_from_rain() {
        use super::super::rain::{How, On, Rain};
        for (hard, taps) in [(0.2, 3.5), (0.5, 4.0), (1.0, 6.0)] {
            let (mut rain, mut all) = (Rain::new(5), vec![[0.0; 2]; 60 * 48_000]);
            rain.anew = true;
            all.chunks_mut(480).for_each(|block| rain.add(block, How { hard, on: On::Player, strength: 1.0, fast: 0.0 }));
            let is = told(&all);
            println!("rain {hard}: {is:.2?}");
            assert!(is[0] > taps && is[1] > 0.38 && is[2].abs() < 0.15, "{hard}: {is:?}");
        }
        for (hard, fast, taps) in [(0.2, 0.0, 0.1), (0.5, 0.0, 0.3), (1.0, 0.0, 1.2), (0.5, 15.0, 0.4)] {
            let is = told(&made(&mut Wind::new(5), 60.0, hard, fast, gusts));
            println!("wind {hard} at {fast} m/s: {is:.2?}");
            assert!(is[0] < taps && is[1] < 0.35 && is[2] > 0.5, "{hard} {fast}: {is:?}");
        }
    }

    /// One breath every 3 to 5 s in a light wind, two at once at most in a fresh one, and silence between them.
    #[test]
    fn breaths_are_few_and_between_them_it_is_quiet() {
        let mut quiet = [0.0; 2];
        for (n, hard) in HARD.into_iter().enumerate() {
            let (mut wind, mut began, mut was) = (Wind::new(9), Vec::new(), 0);
            let mut silent = 0;
            for i in 0..(120.0 * RATE) as usize / STEP {
                // A speed of 3 m/s relative to the air has no influence.
                wind.step(hard, (3.0, n == 1), gusts(i as f32 * STEP as f32 / RATE));
                let mut piece = [[0.0; 2]; STEP];
                wind.add(&mut piece);
                silent += usize::from(piece.iter().flatten().all(|x| x.abs() < 0.001));
                let now = wind.clouds.iter().flatten().filter(|c| c.at <= 2.0 * STEP as f32 / RATE).count();
                if now > was {
                    began.push(i as f32 * STEP as f32 / RATE);
                }
                was = now;
                let clouds: Vec<_> = wind.clouds.iter().flatten().collect();
                assert!(clouds.len() <= BREATHS && clouds.iter().all(|c| c.goes == Goes::Sways && (FALLS[0] - 0.01..FALLS[1] + 0.01).contains(&c.long())));
                assert!(wind.murmur.loud == 0.0);
            }
            let gaps: Vec<f32> = began.windows(2).map(|w| w[1] - w[0]).collect();
            let [least, most] = [gaps.iter().fold(99.0, |a: f32, x| a.min(*x)), gaps.iter().fold(0.0, |a: f32, x| a.max(*x))];
            quiet[n] = silent as f32 * STEP as f32 / RATE / 120.0;
            println!("{hard}: {} breaths in 2 minutes, {least:.1} to {most:.1} s apart, {:.0}% of the time nothing", began.len(), quiet[n] * 100.0);
            assert!(least > 0.74 * EACH[n] && most < if n == 0 { 1.26 * EACH[0] } else { 4.5 });
        }
        assert!(quiet[0] > 0.45 && quiet[1] > 0.02 && quiet[1] < 0.4, "{quiet:?}");
    }

    #[test]
    fn a_storm_blows_from_one_side_and_passes_a_moving_rider() {
        let mut wind = Wind::new(3);
        let blown: Vec<Cloud> = (0..400).map(|_| wind.cloud(1.0, 1.0, -1.0, 0.0).0).collect();
        let there = blown.iter().filter(|c| c.from == -1.0).count();
        assert!(blown.iter().all(|c| c.goes == Goes::Blows) && (300..380).contains(&there), "{there}");
        // Below the intensity of a storm, some of the clouds cross.
        let some = (0..400).filter(|_| wind.cloud(0.7, 0.5, 1.0, 0.0).0.goes == Goes::Blows).count();
        assert!((150..250).contains(&some), "{some}");
        let mut by = |fast: f32, hard: f32| {
            (wind.fast, wind.rides) = (fast, true);
            let all: Vec<_> = (0..400).map(|_| wind.cloud(hard, 1.0, 1.0, 0.0)).collect();
            assert!(all.iter().all(|c| c.0.goes == Goes::Streams));
            let left = all.iter().filter(|c| c.0.from == -1.0).count();
            assert!((160..240).contains(&left), "to both sides: {left}");
            [all.iter().map(|c| c.0.long()).sum::<f32>() / 400.0, all[0].1]
        };
        let [slow, quick, light] = [by(6.0, 1.0), by(40.0, 1.0), by(40.0, 0.2)];
        assert!(quick[0] < 0.5 * slow[0] && quick[1] < 0.5 * slow[1] && light[1] > 1.2 * quick[1], "{slow:?} {quick:?} {light:?}");
        // On foot at this wind speed, the clouds cross even at a low intensity, but they are not more frequent.
        for (hard, least, most) in [(0.2, 1.7, 4.0), (0.5, 1.0, 2.4), (1.0, 0.5, 1.2)] {
            let mut wind = Wind::new(8);
            let mut began = Vec::new();
            for i in 0..(60.0 * RATE) as usize / STEP {
                wind.step(hard, (13.0, false), 0.0);
                assert!(i * STEP < 5 * RATE as usize || wind.clouds.iter().flatten().all(|c| c.goes == Goes::Blows || c.at > 1.0), "{hard}");
                if wind.clouds.iter().flatten().any(|c| c.at <= 1.5 * STEP as f32 / RATE) {
                    began.push(i as f32 * STEP as f32 / RATE);
                }
            }
            assert!(began.windows(2).skip(4).all(|w| (least..most).contains(&(w[1] - w[0]))), "{hard}: {began:?}");
        }
        // The murmur is present only during a gust in a storm.
        for (hard, gust, is) in [(1.0, 1.6, true), (1.0, 0.2, false), (0.5, 1.6, false)] {
            let mut wind = Wind::new(4);
            made(&mut wind, 20.0, hard, 0.0, |_| gust);
            assert_eq!(wind.murmur.loud > 0.1, is, "{hard} {gust}: {}", wind.murmur.loud);
        }
    }

    /// More than 80% of the energy is between 105 and 205 Hz.
    #[test]
    fn it_is_neither_low_nor_heard() {
        for (hard, fast) in [(0.2, 0.0), (0.5, 0.0), (1.0, 0.0), (0.5, 20.0)] {
            let all = made(&mut Wind::new(6), 8.0, hard, fast, gusts);
            let own: Vec<f32> = all.iter().step_by(8).map(|x| x[0]).collect();
            let [low, usual, high] = [(5, 90), (105, 205), (320, 800)].map(|(a, b)| part(&own, a, b));
            println!("{hard} at {fast} m/s: {:.1}% below 90 Hz, {:.1}% from 105 to 205, {:.2}% above 320", low * 100.0, usual * 100.0, high * 100.0);
            assert!(low < 0.09 && usual > 0.80 && high < 0.01, "{hard} {fast}: {low} {usual} {high}");
        }
    }

    /// As `between` in grain.rs, for a signal with 6000 samples per second.
    fn part(of: &[f32], from: usize, to: usize) -> f32 {
        let at = |hz: usize| {
            let w = std::f64::consts::TAU * hz as f64 * 8.0 / f64::from(RATE);
            let (a, b) = of.iter().enumerate().fold((0.0, 0.0), |(a, b), (i, x)| { let (sin, cos) = (w * i as f64).sin_cos(); (a + f64::from(*x) * cos, b + f64::from(*x) * sin) });
            a * a + b * b
        };
        let all: Vec<f64> = (1..=400).map(|k| at(k * 2)).collect();
        (all[from / 2..to / 2].iter().sum::<f64>() / all.iter().sum::<f64>()) as f32
    }

    #[test]
    fn the_murmur_is_as_strong_as_meant() {
        let (mut murmur, mut dice, mut all) = (Murmur::new(), Dice(5), vec![[0.0; 2]; 960_000]);
        murmur.loud = 1.0;
        murmur.add(&mut dice, &mut all);
        println!("{:.5}", rms(&all, 0));
        assert!((rms(&all, 0) / Murmur::IS - 1.0).abs() < 0.05, "{}", rms(&all, 0));
    }
}
