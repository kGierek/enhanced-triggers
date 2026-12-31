//! Haptics for passing vehicles: a swish. The title only plays a hiss for them while the player drives, and nothing for a
//! player at the roadside. src/passing.rs predicts each vehicle; here its swish is generated, with the same character on
//! foot, in a stationary vehicle and while driving.
//!
//! The signal is band-limited noise without any tone or impact. Its level rises at an increasing rate until the vehicle
//! is beside the player, and decays for slightly longer. Meanwhile its centre frequency decreases, from about 260 to 170
//! Hz for a fast vehicle, as with any sound source that passes. Its energy below 120 Hz is negligible: close to their
//! resonance at 57 Hz the actuators turn it into a thump. Only a large vehicle adds a light push of the air that it
//! displaces, at 80 to 95 Hz.
//!
//! The swish is felt in the hand on the side of the vehicle, and more weakly and slightly later in the other one. Only
//! one vehicle is felt at a time, followed by silence: several at once would merge into a continuous hiss.
//!
//! With the feel "clear", the title's hiss is removed (level.rs). The title also uses it for objects beside the road,
//! such as posts, pillars and walls. If a hiss begins and no vehicle was predicted, it belongs to such an object, and a
//! short swish is generated on that side.

use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::heard::{Begun, Reader, What};
use super::rain::{Dice, RATE, STEP, mix};
use super::{LOUDER, RING};

/// A passing vehicle as predicted by the script. It is reported again with each check until its swish is over.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Air {
    /// Id of the vehicle.
    pub of: u32,
    /// Start of the swish; its peak, at which the vehicle is beside the player; and its end, including the delay of the
    /// other hand ([`LATER`]).
    pub from: Instant,
    pub peak: Instant,
    pub to: Instant,
    /// When the front of the vehicle is beside the player, and when the rear.
    pub nose: Instant,
    pub tail: Instant,
    /// Time that the vehicle takes to cover its own distance from the player (s): it determines how quickly the frequency
    /// and the position between the hands change.
    pub near: f32,
    /// Peak level at a strength of 100%, 0 to 1. The noise does not exceed it.
    pub loud: f32,
    /// Centre frequency of the noise before and after the vehicle passes (Hz).
    pub hz: [f32; 2],
    /// Level of the push of air relative to `loud`; 0 for all but large vehicles.
    pub push: f32,
    /// Position between the hands while the vehicle is beside the player (-1 left, 1 right), and the direction in which
    /// it moves on from there.
    pub side: f32,
    pub goes: f32,
}

/// Maximum number of vehicles to be felt in one report, the current one and the next one; and of known vehicles.
pub(crate) const MOST: usize = 2;
pub(crate) const NEAR: usize = 10;

/// Report of the script.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Told {
    /// The vehicles to be felt.
    pub airs: [Option<Air>; MOST],
    /// When the front and the rear of each vehicle pass the player, for all vehicles that pass at about this time,
    /// including those that are not felt.
    pub known: [Option<[Instant; 2]>; NEAR],
    /// Strength of the swish for other objects that have a hiss in the title, while the player drives past them; 0:
    /// off.
    pub others: f32,
}

impl Told {
    pub(crate) const NOTHING: Self = Self { airs: [None; MOST], known: [None; NEAR], others: 0.0 };
}
static TOLD: Mutex<Told> = Mutex::new(Told::NOTHING);

pub(crate) fn tell(told: Told) {
    *TOLD.lock().unwrap_or_else(|e| e.into_inner()) = told;
}

/// Tests only: the latest report.
#[cfg(test)]
pub(crate) fn told() -> Told {
    *TOLD.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title's sound banks for the hiss.
const THEIRS: [u32; 4] = [1060, 1061, 1600, 1601];
/// The title starts three to eight of these sounds within 30 ms for a single event. Their level rises gradually and
/// peaks this long after the first one began (frames; measured over 33 events). The swish has to begin before that: the
/// sounds are evaluated this long after the first one began (frames), when they have reached this share of their peak.
const LOUDEST: u64 = 4800;
const TOGETHER: u64 = 2880;
const SO_FAR: f32 = 0.4;
/// Level of the swish for sounds that peak at the second value in the title's mix, and the power by which it depends on
/// their level; its rise and its decay (s); the time in which its frequency changes (s); and its frequencies (Hz).
const OBJECT: [f32; 3] = [0.20, 0.03, 0.5];
const OBJECT_LASTS: [f32; 2] = [0.065, 0.095];
const OBJECT_NEAR: f32 = 0.05;
const OBJECT_HZ: [f32; 2] = [255.0, 190.0];
/// A vehicle that passes within this time of the hiss is its cause (s), whether it is felt or has been left out.
const SAME: f32 = 0.35;
/// Minimum silence between two swishes of objects (s). Thinning out a row of them: after `ROW` objects, at intervals of
/// two seconds or less, the silence before each further one is longer by the first value of `THINNER`, up to the second
/// one (s). In a long row of posts, not every one is felt.
const GAP: f32 = 0.28;
const ROW: f32 = 5.0;
const THINNER: [f32; 2] = [0.30, 1.50];
/// First id for the swishes of objects. No vehicle of the title has an id in this range.
const OWN: u32 = 0xFFFF_0000;
/// If the time deviates from the system's clock by more than this (s), it is set anew; otherwise this share of the
/// deviation is corrected with each block.
const OFF: f32 = 0.08;
const FOLLOW: f32 = 0.05;
/// Delay of the picture (s). The actuators follow the signal with a delay of their own (latency.rs). The signal is
/// output earlier by the difference between the two, or later if the controller is faster than the picture.
const SEEN: f64 = 0.035;

pub(super) fn sooner(now: Instant) -> Instant {
    let by = f64::from(super::latency::output_ms()) / 1000.0 - SEEN;
    if by >= 0.0 { now + Duration::from_secs_f64(by) } else { now.checked_sub(Duration::from_secs_f64(-by)).unwrap_or(now) }
}

/// Delay of the hand that is farther from the vehicle (s), and its level relative to the nearer one: 8 to 9 dB less.
pub(crate) const LATER: f32 = 0.020;
const FARTHER: f32 = 0.35;
/// Minimum rise and minimum decay of a swish that is reported late (s); an earlier end of a swish that has begun is only
/// taken over if it is earlier by more than this (s).
const SHORTEST: [f32; 2] = [0.030, 0.050];
const SOONER: f32 = 0.030;
/// The noise passes this many band-pass filters in series, each with this damping (the inverse of its Q factor). For a
/// car, 1% of its energy is then below 120 Hz.
const STAGES: usize = 4;
const DAMPING: f32 = 1.0;
/// RMS of the filtered noise at a centre frequency of 100 Hz. It increases with the square root of the frequency.
pub(super) const IS: f32 = 0.0146;
/// Crests of the noise are compressed, so that they do not exceed the level: at this multiple of the RMS they reach 71%
/// of it. At the same peak level, the noise is thereby felt more strongly and more evenly.
pub(super) const CREST: f32 = 1.5;
/// Push of air of a large vehicle, centred on the peak of the swish: duration (s), and frequencies at its start and at
/// its end (Hz).
const PUSH_LASTS: f32 = 0.060;
const PUSH_HZ: [f32; 2] = [95.0, 80.0];
/// Time constant for the level of each hand (s); and the time in which a swish is faded out if the next one begins (s).
const SOFT: f32 = 0.005;
const ENDS: f32 = 0.03;
/// Lower levels count as silence.
const NOTHING: f32 = 0.0005;

/// Seconds from `then` to `now`; negative: `then` is in the future.
fn since(now: Instant, then: Instant) -> f32 {
    if now >= then { (now - then).as_secs_f32() } else { -(then - now).as_secs_f32() }
}

impl Air {
    /// Level this long after the peak (s; negative: before it), relative to the peak: it rises at an increasing rate and
    /// is round at the peak.
    fn course(&self, after: f32) -> f32 {
        let (rises, decays) = (since(self.peak, self.from), since(self.to, self.peak) - LATER);
        let (part, power) = if after < 0.0 { (1.0 + after / rises.max(0.001), 3) } else { (1.0 - after / decays.max(0.001), 2) };
        (FRAC_PI_2 * part.clamp(0.0, 1.0)).sin().powi(power)
    }

    /// Position between the hands of the point of the vehicle that is nearest to the player.
    fn at(&self, now: Instant) -> f32 {
        let (nose, tail) = (since(now, self.nose), since(now, self.tail));
        let on = (nose.min(0.0) + tail.max(0.0)) / self.near.clamp(0.01, 1.0);
        ((self.side + self.goes * on) / (1.0 + on * on).sqrt()).clamp(-1.0, 1.0)
    }

    /// Gain and delay (s) of each hand at this moment, depending on how much it is the farther one.
    fn hands(&self, now: Instant) -> [[f32; 2]; 2] {
        let side = self.at(now);
        [side, -side].map(|away| [1.0 - (1.0 - FARTHER) * away.max(0.0), LATER * away.max(0.0)])
    }

    /// Level in each hand at this moment, relative to the peak.
    fn levels(&self, now: Instant) -> [f32; 2] {
        let after = since(now, self.peak);
        self.hands(now).map(|[gain, later]| gain * self.course(after - later))
    }

    /// Centre frequency of the noise at this moment (Hz). It changes fastest at the peak, as with the Doppler effect.
    fn frequency(&self, now: Instant) -> f32 {
        let x = since(now, self.peak) / self.near.clamp(0.02, 1.0);
        mix(self.hz, 0.5 + 0.5 * x / (1.0 + x * x).sqrt())
    }
}

/// The push of air this long after the peak of the swish (s): one smooth pulse of about five periods with a peak of 1.
fn push(after: f32) -> f32 {
    let at = after + 0.5 * PUSH_LASTS;
    if !(0.0..PUSH_LASTS).contains(&at) {
        return 0.0;
    }
    let turns = PUSH_HZ[0] * at + 0.5 * (PUSH_HZ[1] - PUSH_HZ[0]) / PUSH_LASTS * at * at;
    (PI * at / PUSH_LASTS).sin().powi(2) * (TAU * turns).sin()
}

/// A swish that is generated or about to begin, and the remaining share of its level: 1, unless it is being faded out in
/// favour of the next one.
#[derive(Clone, Copy)]
struct Felt {
    air: Air,
    left: f32,
}

/// Band-pass filter for both hands: a state-variable filter for each stage. Its frequency can be changed while it is
/// running.
pub(super) struct Band([[[f32; 2]; 2]; STAGES]);

impl Band {
    pub(super) const NEW: Self = Self([[[0.0; 2]; 2]; STAGES]);

    /// Coefficients for a centre frequency in Hz.
    pub(super) fn at(hz: f32) -> [f32; 2] {
        let g = (PI * hz.clamp(40.0, 400.0) / RATE).tan();
        [g, 1.0 / (1.0 + g * (g + DAMPING))]
    }

    pub(super) fn step(&mut self, mut x: [f32; 2], [g, a]: [f32; 2]) -> [f32; 2] {
        for stage in &mut self.0 {
            for ([low, band], x) in stage.iter_mut().zip(&mut x) {
                let b = a * (*band + g * (*x - *low));
                let l = *low + g * b;
                (*band, *low) = (2.0 * b - *band, 2.0 * l - *low);
                *x = DAMPING * b;
            }
        }
        x
    }
}

/// Generates the swishes of all passing vehicles. Audio thread only.
pub(super) struct Passing {
    dice: Dice,
    felt: [Option<Felt>; MOST + 2],
    /// Vehicles of the last two swishes, and when those ended.
    last: [Option<(u32, Instant)>; 2],
    band: Band,
    /// Current level in each hand.
    loud: [f32; 2],
    /// When the next frames are felt.
    now: Instant,
    /// The title's hiss: the sounds as they begin; those of the current event; number of swishes so far; number of
    /// objects in the current row; and when the last one began (frames).
    heard: Reader,
    begun: [Option<Begun>; 8],
    n: u32,
    row: f32,
    last_object: u64,
}

impl Passing {
    pub(super) fn new(seed: u64) -> Self {
        Self {
            dice: Dice(seed | 1), felt: [None; MOST + 2], last: [None; 2], band: Band::NEW, loud: [0.0; 2], now: Instant::now(),
            heard: Reader::new(), begun: [None; 8], n: 0, row: 0.0, last_object: 0,
        }
    }

    /// Called before each block: takes over what is new. `now`: when the block is generated; `from`: first frame of the
    /// title's mix in the block.
    pub(super) fn turn(&mut self, from: u64, now: Instant) {
        let now = sooner(now);
        // The time advances with the frames of the audio stream, as Windows may request several blocks at once, and
        // slowly follows the system's clock.
        let off = since(now, self.now);
        self.now = if off.abs() > OFF {
            now
        } else if off > 0.0 {
            self.now + Duration::from_secs_f32(FOLLOW * off)
        } else {
            self.now.checked_sub(Duration::from_secs_f32(-FOLLOW * off)).unwrap_or(now)
        };
        // The script holds the lock only for a moment. If it does so now, its report is taken over with the next block.
        let Ok(told) = TOLD.try_lock().map(|told| *told) else { return };
        // While the game is paused, the last report is not withdrawn by the script. In a cutscene, the camera may be
        // somewhere else.
        let told = if crate::paused() || super::scenes::felt() { Told::NOTHING } else { told };
        self.hear(told.airs);
        self.theirs(from, &told);
    }

    /// Takes over the vehicles reported by the script. A swish that has begun is completed, whatever is reported after
    /// that; one that has not begun is dropped if it is no longer reported.
    fn hear(&mut self, told: [Option<Air>; MOST]) {
        let now = self.now;
        let withdrawn = |air: &Air| air.of < OWN && air.from > now && told.iter().flatten().all(|t| t.of != air.of);
        self.felt.iter_mut().filter(|f| f.is_some_and(|f| withdrawn(&f.air))).for_each(|f| *f = None);
        for air in told.into_iter().flatten().filter(|air| air.to > now) {
            // The script may expect the end of a swish slightly later than it was: it is not repeated.
            if self.last.iter().flatten().any(|&(of, ended)| of == air.of && since(now, ended) < 1.0) {
                continue;
            }
            // It starts from silence, even if it is reported late.
            let least = |then: Instant, by: f32| then + Duration::from_secs_f32(by);
            let from = air.from.max(now);
            let peak = air.peak.max(least(from, SHORTEST[0]));
            let new = Air { from, peak, to: air.to.max(least(peak, SHORTEST[1] + LATER)), ..air };
            match self.felt.iter_mut().flatten().find(|f| f.air.of == air.of) {
                Some(felt) if felt.air.from > now => felt.air = new,
                Some(felt) => {
                    // Only its end may be moved forward, in favour of the next vehicle.
                    let to = air.to.max(least(felt.air.peak, SHORTEST[1] + LATER)).max(least(now, SHORTEST[1]));
                    if since(felt.air.to, to) > SOONER {
                        felt.air.to = to;
                    }
                }
                None => {
                    if let Some(room) = self.felt.iter_mut().find(|f| f.is_none()) {
                        *room = Some(Felt { air: new, left: 1.0 });
                    }
                }
            }
        }
    }

    /// Evaluates the title's hiss as it begins, and generates a swish if no vehicle is its cause.
    fn theirs(&mut self, from: u64, told: &Told) {
        for b in self.heard.by_ref().filter(|b| matches!(b.what, What::Bank(bank) if THEIRS.contains(&bank))) {
            if let Some(room) = self.begun.iter_mut().find(|b| b.is_none()) {
                *room = Some(b);
            }
        }
        let Some(first) = self.begun.iter().flatten().map(|b| b.at).min() else { return };
        if RING.got().saturating_sub(first) < TOGETHER {
            return;
        }
        let [left, right] = self.begun.iter_mut().filter_map(Option::take).map(|b| b.loud()).fold([0.0f32; 2], |a, b| [a[0].max(b[0]), a[1].max(b[1])]);
        let nose = self.now + Duration::from_secs_f32((first + LOUDEST).saturating_sub(from).min(LOUDEST) as f32 / RATE);
        let mut vehicles = self.felt.iter().flatten().filter(|f| f.air.of < OWN).map(|f| [f.air.nose, f.air.tail]).chain(told.known.into_iter().flatten());
        let known = vehicles.any(|[from, to]| since(nose, from) > -SAME && since(nose, to) < SAME);
        let (top, [to, at, power], [rises, decays]) = (left.max(right) / SO_FAR, OBJECT, OBJECT_LASTS);
        if known || !(told.others * top > 0.0) {
            return;
        }
        let ago = first.saturating_sub(self.last_object) as f32 / RATE;
        let row = (self.row - ago / 2.0).max(0.0) + 1.0;
        if ago < rises + decays + LATER + GAP + (THINNER[0] * (row - ROW).max(0.0)).min(THINNER[1]) {
            return;
        }
        (self.row, self.last_object) = (row, first);
        let side = if left > 1.4 * right { -1.0 } else if right > 1.4 * left { 1.0 } else { 0.0 };
        let loud = told.others * to * (top / at).powf(power).min(1.5);
        if let Some(room) = self.felt.iter_mut().find(|f| f.is_none()) {
            self.n += 1;
            let from = nose.checked_sub(Duration::from_secs_f32(rises)).unwrap_or(nose);
            let air = Air { of: OWN | self.n & 0xFFFF, from, peak: nose, to: nose + Duration::from_secs_f32(decays + LATER), nose, tail: nose, near: OBJECT_NEAR, loud, hz: OBJECT_HZ, push: 0.0, side, goes: 0.0 };
            *room = Some(Felt { air, left: 1.0 });
        }
    }

    /// Adds the signal to `block` and returns the level to be expected within a short time (order.rs). Without a
    /// passing vehicle, the block is not modified.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]]) -> f32 {
        if self.felt.iter().all(|f| f.is_none()) && self.loud == [0.0; 2] {
            self.now += Duration::from_secs_f32(block.len() as f32 / RATE);
            return 0.0;
        }
        for piece in block.chunks_mut(STEP) {
            let (long, many) = (piece.len() as f32 / RATE, piece.len() as f32);
            self.now += Duration::from_secs_f32(long);
            let strongest = self.advance(long);
            let to = self.follow(strongest.as_ref(), long);
            for felt in self.felt.iter().flatten().filter(|f| f.air.push > 0.0 && f.air.from <= self.now) {
                // `now` is the end of the piece.
                let (after, loud) = (since(self.now, felt.air.peak) - long, felt.left * felt.air.loud * felt.air.push / LOUDER);
                let hands = felt.air.hands(self.now);
                for (n, frame) in (1u16..).zip(piece.iter_mut()) {
                    let after = after + f32::from(n) / RATE;
                    *frame = [0, 1].map(|h| frame[h] + loud * hands[h][0] * push(after - hands[h][1]));
                }
            }
            if to != [0.0; 2] || self.loud != [0.0; 2] {
                let hz = strongest.map_or(OBJECT_HZ[1], |f| f.air.frequency(self.now));
                let (band, whole) = (Band::at(hz), 1.0 / (CREST * IS * (hz / 100.0).sqrt()));
                let (from, grows) = (self.loud, [0, 1].map(|h| (to[h] - self.loud[h]) / many));
                for (n, frame) in (1u16..).zip(piece.iter_mut()) {
                    let made = self.noise(band).map(|x| x * whole);
                    *frame = [0, 1].map(|h| frame[h] + made[h] / (1.0 + made[h] * made[h]).sqrt() * (from[h] + grows[h] * f32::from(n)) / LOUDER);
                }
                self.loud = to;
            }
        }
        self.soon(super::order::AHEAD) / LOUDER
    }

    /// One frame of noise for both hands; a part of it is the same in both.
    fn noise(&mut self, band: [f32; 2]) -> [f32; 2] {
        self.dice.roll();
        let noise = [self.dice.0 as u32 as i32, (self.dice.0 >> 32) as u32 as i32].map(|n| n as f32 / 4_294_967_296.0);
        self.band.step([0, 1].map(|h| noise[h] + 0.5 * noise[1 - h]), band)
    }

    /// Advances all swishes by `long` seconds, and returns the strongest one that has begun: only that one is felt.
    fn advance(&mut self, long: f32) -> Option<Felt> {
        let now = self.now;
        let newest = self.felt.iter().flatten().map(|f| f.air.from).filter(|from| *from <= now).max();
        let mut strongest: Option<(f32, Felt)> = None;
        for slot in &mut self.felt {
            let Some(felt) = slot.as_mut().filter(|f| f.air.from <= now) else { continue };
            // An earlier one is faded out as soon as the next one begins.
            if newest.is_some_and(|newest| felt.air.from < newest) {
                felt.left = (felt.left - long / ENDS).max(0.0);
            }
            let loud = felt.left * felt.air.loud * felt.air.levels(now).into_iter().fold(0.0, f32::max);
            if strongest.is_none_or(|s| loud > s.0) {
                strongest = Some((loud, *felt));
            }
            if now > felt.air.to {
                self.last = [Some((felt.air.of, now)), self.last[0]];
                *slot = None;
            }
        }
        strongest.map(|s| s.1)
    }

    /// New level in each hand after `long` seconds. It follows the course of the swish with a short time constant, which
    /// smooths the transition from one swish to the next.
    fn follow(&self, felt: Option<&Felt>, long: f32) -> [f32; 2] {
        let target = felt.map_or([0.0; 2], |f| f.air.levels(self.now).map(|level| f.left * f.air.loud * level));
        let to = [0, 1].map(|h| self.loud[h] + (target[h] - self.loud[h]) * (long / SOFT).min(1.0));
        if to.into_iter().chain(target).any(|level| level > NOTHING) { to } else { [0.0; 2] }
    }

    /// Maximum level within the next `frames`.
    fn soon(&self, frames: i32) -> f32 {
        let at = |f: &Felt, part: f32| f.air.levels(self.now + Duration::from_secs_f32(part * frames as f32 / RATE)).into_iter().fold(0.0, f32::max);
        self.felt.iter().flatten().map(|f| f.left * f.air.loud * [0.0, 0.5, 1.0].map(|part| at(f, part)).into_iter().fold(0.0, f32::max)).fold(0.0, f32::max)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::grain::tests::between;
    use super::super::{FRAME, felt, heard, kinds::Kind};
    use super::*;

    const BLOCK: usize = 480;

    fn s(seconds: f32) -> Duration {
        Duration::from_secs_f32(seconds)
    }

    #[test]
    fn the_output_is_aligned_with_the_picture_for_any_latency() {
        let (now, way) = (Instant::now(), super::super::latency::reset);
        for (ms, by) in [(72.0, 0.037), (60.0, 0.025), (22.5, -0.0125)] {
            way(ms);
            assert!((since(sooner(now), now) - by).abs() < 0.0005, "{ms}");
        }
        way(60.0);
    }

    /// The swish of an oncoming car while driving, on the left: 40 m/s, at a distance of 0.5 m. Its peak is `at` seconds
    /// after `now`.
    fn oncoming(now: Instant, at: f32, loud: f32) -> Air {
        let peak = now + s(at);
        Air { of: 5, from: peak - s(0.081), peak, to: peak + s(0.112 + LATER), nose: peak - s(0.060), tail: peak + s(0.065), near: 0.05, loud, hz: [256.0, 167.0], push: 0.0, side: -1.0, goes: 0.0 }
    }

    /// That of a car at 50 km/h at a distance of 1 m for a player on foot, on the left.
    fn roadside(now: Instant, at: f32, loud: f32) -> Air {
        let peak = now + s(at);
        Air { from: peak - s(0.110), to: peak + s(0.205 + LATER), tail: peak + s(0.285), near: 0.158, hz: [238.0, 185.0], ..oncoming(now, at, loud) }
    }

    /// The signal at the actuators over `seconds`. `airs`: the vehicles that the script reports before the `n`th block of
    /// 10 ms. The time is set explicitly: the result depends neither on the system's clock nor on the output latency.
    fn made(p: &mut Passing, now: Instant, seconds: f32, airs: impl Fn(usize) -> [Option<Air>; MOST]) -> Vec<[f32; 2]> {
        let mut all = vec![[0.0; 2]; (seconds * RATE) as usize];
        p.now = now;
        for (n, block) in all.chunks_mut(BLOCK).enumerate() {
            tell(Told { airs: airs(n), ..Told::NOTHING });
            p.turn(0, now + Duration::from_secs_f32((n * BLOCK) as f32 / RATE) - (sooner(now) - now));
            block.chunks_mut(128).for_each(|piece| { p.add(piece); });
        }
        tell(Told::NOTHING);
        all.iter_mut().for_each(|x| *x = x.map(|x| x * LOUDER));
        all
    }

    /// The same for reports with a time (s since `start`), as src/passing.rs makes them, and a seed for the noise.
    pub(crate) fn generate(reports: &[(f32, [Option<Air>; MOST])], start: Instant, seconds: f32, seed: u64) -> Vec<[f32; 2]> {
        let _one = super::super::tests::one();
        made(&mut Passing::new(seed * 7919), start, seconds, |n| reports.iter().rev().find(|r| r.0 <= n as f32 * 0.01).map_or([None; MOST], |r| r.1))
    }

    /// Of one hand: strength above the perception threshold (dB, felt.rs), and share of the energy below 120 Hz.
    pub(crate) fn strength(of: &[[f32; 2]], side: usize) -> (f32, f32) {
        let hand = hand(of, side);
        (felt::over(&hand), between(&hand, 5, 120))
    }

    fn hand(of: &[[f32; 2]], side: usize) -> Vec<f32> {
        of.iter().map(|x| x[side]).collect()
    }

    /// The same vehicle with many different seeds: the noise is random, its mean course is not.
    fn many(seconds: f32, air: impl Fn(Instant) -> Air) -> Vec<Vec<[f32; 2]>> {
        let now = Instant::now();
        (1..60).map(|seed| made(&mut Passing::new(seed * 7919), now, seconds, |_| [Some(air(now)), None])).collect()
    }

    /// Mean RMS level in one hand over 8 ms around `t` seconds.
    fn course(all: &[Vec<[f32; 2]>], t: f32, side: usize) -> f32 {
        let from = ((t - 0.004) * RATE) as usize;
        let sum: f32 = all.iter().flat_map(|one| &one[from..from + 384]).map(|x| x[side] * x[side]).sum();
        (sum / (384 * all.len()) as f32).sqrt()
    }

    fn mean(of: impl Iterator<Item = f32>) -> f32 {
        let all: Vec<f32> = of.collect();
        all.iter().sum::<f32>() / all.len() as f32
    }

    fn top(of: &[[f32; 2]]) -> f32 {
        of.iter().flatten().fold(0.0f32, |t, x| t.max(x.abs()))
    }

    fn steepest(of: &[[f32; 2]]) -> f32 {
        of.windows(2).fold(0.0f32, |s, w| s.max((w[1][0] - w[0][0]).abs()).max((w[1][1] - w[0][1]).abs()))
    }

    #[test]
    fn the_level_rises_at_an_increasing_rate_and_decays_more_slowly() {
        let _one = super::super::tests::one();
        let all = many(0.6, |now| oncoming(now, 0.3, 0.45));
        let at = |t: f32| course(&all, 0.3 + t, 0) / course(&all, 0.3, 0);
        let rise = [-0.070, -0.060, -0.050, -0.040, -0.030].map(at);
        assert!(rise[0] < 0.08 && rise.windows(3).all(|w| w[2] - w[1] > w[1] - w[0] - 0.02) && rise[4] > 0.45, "{rise:?}");
        let decay = [0.030, 0.050, 0.070, 0.090].map(at);
        assert!(decay.windows(2).all(|w| w[1] < 0.95 * w[0]) && decay[1] > 1.5 * at(-0.050) && decay[3] < 0.35, "{decay:?}");
        // Complete silence before and after it.
        let (from, to) = (((0.3 - 0.081) * RATE) as usize, ((0.3 + 0.112 + LATER) * RATE) as usize);
        assert!(all.iter().all(|one| one[..from - 64].iter().chain(&one[to + 256..]).all(|x| *x == [0.0; 2])));
    }

    #[test]
    fn the_peaks_stay_within_the_reported_level() {
        let _one = super::super::tests::one();
        let tops: Vec<f32> = many(0.6, |now| oncoming(now, 0.3, 0.45)).iter().map(|one| top(one) / 0.45).collect();
        assert!(tops.iter().all(|t| (0.62..1.0).contains(t)) && mean(tops.iter().copied()) > 0.78, "{tops:?}");
    }

    /// The energy lies above 120 Hz, where the actuators have no resonance, and its centre frequency decreases.
    #[test]
    fn the_band_lies_above_the_resonance_and_falls() {
        let _one = super::super::tests::one();
        for air in [oncoming, roadside] {
            let all = many(0.7, |now| air(now, 0.3, 0.45));
            let low: Vec<f32> = all.iter().step_by(4).map(|one| between(&hand(one, 0), 5, 120)).collect();
            assert!(mean(low.iter().copied()) < 0.025 && low.iter().all(|l| *l < 0.05), "{low:?}");
            let bright = |from: f32, to: f32| mean(all.iter().step_by(4).map(|one| between(&hand(&one[(from * RATE) as usize..(to * RATE) as usize], 0), 215, 400)));
            let [before, after] = [bright(0.20, 0.29), bright(0.32, 0.42)];
            assert!(before > 1.25 * after && before > 0.5, "{before} {after}");
        }
    }

    /// Verifies [`IS`], on which the level depends.
    #[test]
    fn the_noise_has_the_calibrated_level() {
        let mut p = Passing::new(99);
        for hz in [150.0, 200.0, 260.0] {
            let band = Band::at(hz);
            let all: Vec<f32> = (0..480_000).map(|_| p.noise(band)[0]).collect();
            let rms = (all[48_000..].iter().map(|x| x * x).sum::<f32>() / 432_000.0).sqrt();
            assert!((rms / (hz / 100.0).sqrt() / IS - 1.0).abs() < 0.04, "{hz}: {}", rms / (hz / 100.0).sqrt());
        }
    }

    #[test]
    fn the_farther_hand_is_weaker_and_later() {
        let _one = super::super::tests::one();
        let left = many(0.6, |now| oncoming(now, 0.3, 0.45));
        let db = |all: &[Vec<[f32; 2]>], side: usize| mean(all.iter().step_by(2).map(|one| strength(one, side).0));
        let less = db(&left, 0) - db(&left, 1);
        assert!((8.0..10.0).contains(&less), "{less}");
        // Time at which the level first reaches half of its peak.
        let half = |side: usize| {
            let levels: Vec<f32> = (0..80u16).map(|n| course(&left, 0.2 + 0.002 * f32::from(n), side)).collect();
            let peak = levels.iter().fold(0.0f32, |t, x| t.max(*x));
            levels.iter().position(|l| *l > 0.5 * peak).unwrap() as f32 * 0.002
        };
        assert!((0.015..0.025).contains(&(half(1) - half(0))), "{}", half(1) - half(0));
        // Mirrored for a vehicle on the right; in front of the player it is felt in both hands alike.
        let right = many(0.6, |now| Air { side: 1.0, ..oncoming(now, 0.3, 0.45) });
        assert!((db(&right, 1) - db(&left, 0)).abs() < 0.6 && (db(&right, 0) - db(&left, 1)).abs() < 0.6);
        let front = many(0.6, |now| Air { side: 0.0, ..oncoming(now, 0.3, 0.45) });
        assert!((db(&front, 0) - db(&front, 1)).abs() < 0.6 && (db(&front, 0) - db(&left, 0)).abs() < 0.6);
    }

    /// A vehicle that crosses in front of the player from left to right.
    #[test]
    fn it_moves_from_one_hand_to_the_other() {
        let _one = super::super::tests::one();
        let across = many(0.8, |now| Air { side: 0.0, goes: 1.0, nose: now + s(0.24), tail: now + s(0.36), near: 0.08, ..roadside(now, 0.3, 0.3) });
        let ratio = |t: f32| course(&across, t, 1) / course(&across, t, 0);
        assert!(ratio(0.21) < 0.8 && (0.85..1.18).contains(&ratio(0.30)) && ratio(0.44) > 1.2, "{} {} {}", ratio(0.21), ratio(0.30), ratio(0.44));
    }

    /// The push of air is the difference between a large vehicle and the same one without it, as the noise is the same.
    #[test]
    fn a_large_vehicle_adds_a_light_push_of_air() {
        let _one = super::super::tests::one();
        let now = Instant::now();
        let lorry = |push: f32, seed: u64| made(&mut Passing::new(seed), now, 0.7, |_| [Some(Air { hz: [223.0, 146.0], push, ..roadside(now, 0.3, 0.45) }), None]);
        let [with, without] = [0.28, 0.0].map(|push| lorry(push, 5));
        let push: Vec<[f32; 2]> = with.iter().zip(&without).map(|(a, b)| [a[0] - b[0], a[1] - b[1]]).collect();
        let own = hand(&push, 0);
        assert!(between(&own, 60, 120) > 0.95 && (top(&push) - 0.28 * 0.45).abs() < 0.01 && steepest(&push) < 0.28 * 0.45 * TAU * 100.0 / RATE, "{}", between(&own, 60, 120));
        let less = mean((1..20).map(|seed| strength(&lorry(0.0, seed), 0).0)) - felt::over(&own);
        assert!((5.0..7.5).contains(&less), "{less}");
        assert!(push[..(0.27 * RATE) as usize].iter().chain(&push[(0.36 * RATE) as usize..]).all(|x| x[0].abs().max(x[1].abs()) < 1e-6));
    }

    /// A swish that has begun is completed, whatever is reported after that; one that has not begun is dropped if it is
    /// no longer reported. One that is reported late starts from silence.
    #[test]
    fn a_swish_is_completed_once_it_has_begun() {
        let _one = super::super::tests::one();
        let now = Instant::now();
        let of = |airs: &dyn Fn(usize) -> [Option<Air>; MOST]| made(&mut Passing::new(3), now, 1.0, airs);
        let is = oncoming(now, 0.4, 0.45);
        let whole = of(&|_| [Some(is), None]);
        assert_eq!(of(&|n| [Some(is).filter(|_| n < 34), None]), whole);
        assert_eq!(of(&|n| [Some(if n < 34 { is } else { Air { to: is.to, ..oncoming(now, 0.37, 0.1) } }), None]), whole);
        assert!(of(&|n| [Some(is).filter(|_| n < 25), None]).iter().all(|x| *x == [0.0; 2]));
        // It is not repeated if the script expects its end later.
        assert!(of(&|n| [Some(if n < 34 { is } else { Air { to: is.to + s(0.1), ..is } }), None])[(0.56 * RATE) as usize..].iter().all(|x| *x == [0.0; 2]));
        // Its end may be moved forward: it then decays sooner, without an edge.
        let sooner = of(&|n| [Some(if n < 42 { is } else { Air { to: is.to - s(0.05), ..is } }), None]);
        let energy = |of: &[[f32; 2]]| of[(0.44 * RATE) as usize..].iter().map(|x| x[0] * x[0]).sum::<f32>();
        assert!(sooner[..(0.42 * RATE) as usize] == whole[..(0.42 * RATE) as usize] && energy(&sooner) < 0.5 * energy(&whole) && steepest(&sooner) <= steepest(&whole));
        let late = mean((1..30).map(|seed| strength(&made(&mut Passing::new(seed), now, 1.0, |n| [Some(is).filter(|_| n >= 37), None]), 0).0));
        let usual = mean((1..30).map(|seed| strength(&made(&mut Passing::new(seed), now, 1.0, |_| [Some(is), None]), 0).0));
        assert!((usual - late).abs() < 1.5, "{late} {usual}");
        // The level is returned in advance (order.rs).
        let mut p = Passing::new(3);
        made(&mut p, now, 0.36, |_| [Some(is), None]);
        assert!(p.add(&mut [[0.0; 2]; 64]) * LOUDER > 0.4);
    }

    /// Two vehicles that the script reports one after the other: silence between them. If the second one begins before
    /// the first one is over, it displaces it within 30 ms, without an edge.
    #[test]
    fn only_one_vehicle_is_felt_at_a_time() {
        let _one = super::super::tests::one();
        let now = Instant::now();
        let first = oncoming(now, 0.3, 0.45);
        for seed in 1..20 {
            let next = Air { of: 6, side: 1.0, ..oncoming(now, 0.8, 0.45) };
            let both = made(&mut Passing::new(seed * 7919), now, 1.2, |_| [Some(first), Some(next)]);
            let part = |from: f32, to: f32| &both[(from * RATE) as usize..(to * RATE) as usize];
            assert!(part(0.445, 0.717).iter().all(|x| *x == [0.0; 2]) && top(part(0.25, 0.35)) > 0.25 && top(part(0.75, 0.85)) > 0.25);
            let soon = Air { of: 6, side: 1.0, ..oncoming(now, 0.39, 0.45) };
            let both = made(&mut Passing::new(seed * 7919), now, 1.0, |_| [Some(first), Some(soon)]);
            let energy = |side: usize| both[(0.37 * RATE) as usize..(0.42 * RATE) as usize].iter().map(|x| x[side] * x[side]).sum::<f32>();
            // The noise itself changes by up to 8% of its level from frame to frame.
            assert!(steepest(&both) < 0.1 * 0.45 && energy(1) > 2.0 * energy(0), "{} {} {}", steepest(&both), energy(1), energy(0));
        }
    }

    #[test]
    fn without_a_vehicle_the_signal_is_not_changed() {
        let _one = super::super::tests::one();
        let (mut p, now) = (Passing::new(5), Instant::now());
        assert!(made(&mut p, now, 0.5, |_| [None; MOST]).iter().all(|x| *x == [0.0; 2]));
        let mut block = [[0.25; 2]; 77];
        assert_eq!((p.add(&mut block), block), (0.0, [[0.25; 2]; 77]));
    }

    /// Advances the title's mixer by `frames`. In the first one, these sounds begin: bank, and level on each side.
    fn mixer(frames: usize, begin: &[(u32, [f32; 2])]) {
        for (i, &(bank, loud)) in begin.iter().enumerate() {
            heard::plays(910 + i as u16, What::Bank(bank), RING.got() as u32, loud, RING.got(), || (Kind::Engines, 900.0));
        }
        (0..frames).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
    }

    /// The signal after these sounds have begun, while the script reports `told`.
    fn of_theirs(p: &mut Passing, now: Instant, told: Told, begin: &[(u32, [f32; 2])]) -> Vec<[f32; 2]> {
        let mut all = Vec::new();
        p.now = now;
        mixer(12, begin);
        for n in 0..40u32 {
            let mut block = [[0.0; 2]; BLOCK];
            tell(told);
            p.turn(RING.got() - 12 * FRAME as u64, now + n * Duration::from_millis(10));
            block.chunks_mut(128).for_each(|piece| { p.add(piece); });
            all.extend(block.map(|x| x.map(|x| x * LOUDER)));
            mixer(2, &[]);
        }
        tell(Told::NOTHING);
        all
    }

    #[test]
    fn an_object_with_a_hiss_in_the_title_is_a_short_swish_on_its_side() {
        let _one = super::super::tests::one();
        let (now, as_strong) = (Instant::now(), |others: f32| Told { others, ..Told::NOTHING });
        // Levels at the time at which they are evaluated ([`TOGETHER`]).
        let three = [(1060, [0.012, 0.0024]), (1600, [0.005, 0.0016]), (1061, [0.008, 0.0012])];
        // The first sound after the start of the program has no preceding one and is not registered.
        of_theirs(&mut Passing::new(1), now, as_strong(1.0), &three);
        // Mean of many runs: strength and share below 120 Hz for each hand.
        let of = |told: &dyn Fn(Instant) -> Told, begin: &[(u32, [f32; 2])]| {
            let all: Vec<_> = (1..30u32).map(|n| of_theirs(&mut Passing::new(u64::from(n) * 104_729), now + n * Duration::from_secs(1), told(now + n * Duration::from_secs(1)), begin)).collect();
            [0, 1].map(|side| (mean(all.iter().map(|one| strength(one, side).0)), mean(all.iter().map(|one| strength(one, side).1))))
        };
        let [left, right] = of(&|_| as_strong(1.0), &three);
        assert!((25.0..29.0).contains(&left.0) && (6.0..10.0).contains(&(left.0 - right.0)) && left.1 < 0.04, "{left:?} {right:?}");
        let [left, right] = of(&|_| as_strong(0.5), &[(1601, [0.0, 0.012])]);
        assert!((19.0..23.0).contains(&right.0) && right.0 > left.0 + 6.0, "{left:?} {right:?}");
        // Silence with the option off, or for another sound; and if the script knows a vehicle that passes at that time,
        // whether it is felt or was left out. A vehicle 0.6 s later has no influence.
        let silent = |told: &dyn Fn(Instant) -> Told, begin: &[(u32, [f32; 2])]| of(told, begin)[0].0 < -60.0;
        let known = |later: f32| move |now: Instant| Told { known: std::array::from_fn(|i| (i == 3).then(|| [now + s(later), now + s(later + 0.1)])), ..as_strong(1.0) };
        assert!(silent(&|_| as_strong(0.0), &three) && silent(&|_| as_strong(1.0), &[(1602, [0.012; 2])]) && silent(&known(0.1), &three) && !silent(&known(0.6), &three));
        // Twenty posts of a fence, half a second apart: after the first ones, some are left out; those that are felt
        // have their full level.
        let mut p = Passing::new(77);
        let felt: Vec<bool> = (0..20u32).map(|n| top(&of_theirs(&mut p, now + n * Duration::from_millis(490), as_strong(1.0), &three)) > 0.08).collect();
        let many = felt.iter().filter(|f| **f).count();
        assert!(felt[..5] == [true; 5] && (9..=15).contains(&many) && p.n == many as u32 && !felt.windows(4).any(|w| w == [false; 4]), "{felt:?}");
    }
}
