//! Haptics for moments in which the ground gives way, as detected by src/footing.rs. Walking and running themselves
//! are not felt.
//!
//! - A sharp turn: the outer foot grinds over the ground for 80 to 160 ms, as a few grains of its material that thin
//!   out.
//! - A slide down a steep slope: one slip as the feet lose their hold, separate small slips at irregular intervals
//!   while it lasts, more of them the faster it is, and one contact as the feet find hold again.
//! - A blade of a kayak's paddle goes into the water (src/paddle.rs): one soft, round splash in the hand on its side.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::*};

use super::LOUDER;
use super::crunch::Crunch;
use super::feet::{Ground, Ground::*, Step};
use super::grain::{Grains, Shape, Shape::*};
use super::rain::{RATE, mix};
use crate::snow::Under;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum What {
    /// The foot on the outer side grinds over the ground.
    Turn,
    /// A slide begins, and ends.
    Slips,
    Holds,
    /// A blade of a kayak's paddle goes into the water (src/paddle.rs), with the strength of the option for water.
    Blade,
}
const WHATS: [What; 4] = [What::Turn, What::Slips, What::Holds, What::Blade];

/// One moment. Of the ground, the foot, the material and the snow are used.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Moment {
    pub what: What,
    /// Strength, 0 to 1.
    pub hard: f32,
    pub right: bool,
    pub on: Ground,
    /// Depth of the snow, 0 to 1, and whether it has been trodden (feet.rs).
    pub deep: f32,
    pub trodden: bool,
}

impl Moment {
    /// The moment `what` at the contact of `step`, whose ground and snow are known.
    pub(crate) fn new(what: What, hard: f32, step: &Step) -> Self {
        Self { what, hard, right: step.right, on: step.on, deep: step.deep, trodden: step.trodden }
    }
}

const GROUNDS: [Ground; 10] = [Stone, Wood, Metal, Grass, Earth, Sand, Gravel, Mud, Cloth, Ice];

/// Whether the ground is firm: a shoe only scuffs over it.
pub(crate) fn firm(on: Ground, deep: f32) -> bool {
    deep <= 0.0 && matches!(on, Stone | Wood | Metal | Cloth | Ice)
}

/// Queue from the script to the audio thread, as for the steps (feet.rs): each entry is packed into one number, 0 is
/// empty.
static QUEUE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static PUT: AtomicUsize = AtomicUsize::new(0);
/// The current slide: its speed and ground, packed like an entry of the queue (0: none), and a counter that the script
/// increments with each update.
static SLIDE: AtomicU64 = AtomicU64::new(0);
static UPDATES: AtomicU32 = AtomicU32::new(0);

fn pack(m: &Moment) -> u64 {
    let snow = ((m.deep.clamp(0.0, 1.0) * 15.0).round() as u64) << 26 | u64::from(m.trodden) << 30;
    let hard = if m.hard.is_finite() { m.hard.clamp(0.0, 1.0) } else { 0.0 };
    u64::from(hard.to_bits()) << 32 | snow | (m.on as u64) << 22 | (m.what as u64) << 2 | u64::from(m.right) << 1 | 1
}

fn unpack(is: u64) -> Moment {
    Moment {
        what: WHATS[(is >> 2 & 3) as usize],
        hard: f32::from_bits((is >> 32) as u32),
        right: is & 2 != 0,
        on: GROUNDS.get((is >> 22 & 15) as usize).copied().unwrap_or_default(),
        deep: (is >> 26 & 15) as f32 / 15.0,
        trodden: is >> 30 & 1 != 0,
    }
}

/// From the script. Dropped if the queue is full.
pub(crate) fn moment(moment: Moment) {
    let at = PUT.load(Relaxed);
    if QUEUE[at % QUEUE.len()].compare_exchange(0, pack(&moment), Release, Relaxed).is_ok() {
        PUT.store(at.wrapping_add(1), Relaxed);
    }
}

/// From the script, in each frame of a slide: its speed as `hard`, the lower foot as `right`. None: no slide.
pub(crate) fn slide(now: Option<Moment>) {
    SLIDE.store(now.map_or(0, |m| pack(&m)), Relaxed);
    UPDATES.fetch_add(1, Relaxed);
}

/// Takes an entry from the queue. The moments are far enough apart that their order in it does not matter.
fn next() -> Option<Moment> {
    let is = QUEUE.iter().find_map(|q| (q.load(Relaxed) != 0).then(|| q.swap(0, Acquire)))?;
    Some(unpack(is))
}

/// For tests: all queued entries, and the current slide.
#[cfg(test)]
pub(crate) fn taken() -> (Vec<Moment>, Option<Moment>) {
    let slide = SLIDE.load(Relaxed);
    (std::iter::from_fn(next).collect(), (slide != 0).then(|| unpack(slide)))
}

/// Material that moves under a shoe.
struct Grit {
    /// Displaced mass under the sole: frequency (Hz) and level relative to the strongest grain. 0: none.
    mass: (f32, f32),
    /// Frequency of the strongest and of the weakest grain (Hz), and shape.
    hz: [f32; 2],
    shape: Shape,
    /// Mean interval between grains at the beginning of a grind (s).
    apart: f32,
    /// Exponent of the distribution of the levels: the higher, the fewer grains are strong.
    few: f32,
    /// Level relative to other materials, for the same perceived strength.
    level: f32,
}

const fn grit(on: Ground) -> Grit {
    match on {
        // Few hard stones, each of them distinct.
        Gravel => Grit { mass: (92.0, 0.35), hz: [150.0, 215.0], shape: Crisp, apart: 0.0130, few: 1.5, level: 1.06 },
        // No distinct grains: soft pulses of similar strength.
        Sand => Grit { mass: (84.0, 0.70), hz: [118.0, 160.0], shape: Round, apart: 0.0105, few: 0.5, level: 0.74 },
        Earth => Grit { mass: (76.0, 0.88), hz: [104.0, 140.0], shape: Round, apart: 0.0190, few: 0.9, level: 0.67 },
        Grass => Grit { mass: (80.0, 0.85), hz: [110.0, 165.0], shape: Round, apart: 0.0150, few: 1.0, level: 0.70 },
        Mud => Grit { mass: (66.0, 1.00), hz: [84.0, 108.0], shape: Round, apart: 0.0240, few: 0.7, level: 0.74 },
        // Firm ground: a dry scuff of the sole.
        Stone | Wood | Metal | Cloth | Ice => Grit { mass: (0.0, 0.0), hz: [172.0, 205.0], shape: Round, apart: 0.0110, few: 0.6, level: 0.80 },
    }
}

/// Levels (peak at the actuators at 100%) of the strongest grain. Measured above the perception threshold: a turn 26 to
/// 28 dB on loose ground and 23 to 24 dB on firm ground; the beginning of a slide 32 dB, and its end 30 dB.
const TURN: [f32; 2] = [0.155, 0.200];
/// A turn within this time after the previous one (s), and its share of the level.
const REPEATS: f32 = 4.0;
const REPEATED: f32 = 0.65;
const SCUFF: f32 = 0.170;
const SLIPS: f32 = 0.315;
const HOLDS: f32 = 0.235;
/// Frequency of the displaced mass and of the weights in a slide, relative to that in a turn: with less energy near the
/// resonance of the actuators (57 Hz) a slide is no rumble.
const HIGHER: f32 = 1.25;
/// Duration of a grind (s): of a turn, from the slowest to the fastest; on firm ground; and of the beginning of a slide.
const LONG: [f32; 2] = [0.080, 0.160];
const SHORT: f32 = 0.070;
const SLIPS_FOR: f32 = 0.170;
/// Level at the end of a grind relative to its beginning, and exponent by which the grains thin out.
const FADES: f32 = 0.35;
const THINS: f32 = 1.5;

/// Small slips while a slide lasts: mean time between two of them (s) and their level, at the lowest and at the highest
/// speed (21 to 25 dB); their minimum duration, and their maximum one at the lowest and at the highest speed (s); and the share of those that are a single larger stone or lump, and its
/// level (up to 30 dB).
const EVERY: [f32; 2] = [0.330, 0.105];
const SLIDES: [f32; 2] = [0.088, 0.140];
const SLIP_LONG: [f32; 3] = [0.025, 0.080, 0.130];
const LUMPS: f32 = 0.14;
const LUMP: f32 = 1.50;
/// Minimum pause between the end of a slip and the next one (s).
const PAUSE: f32 = 0.045;
/// Without an update by the script for this long (s), a slide is over: the game is paused.
const SILENT: f32 = 0.20;

/// Panning: a turn and the end of a slide (the other hand 6 dB weaker), the lower foot in a slide, and
/// how far a slide drifts to either side.
const SIDE: f32 = 0.62;
const LOWER: f32 = 0.18;
const DRIFT: f32 = 0.60;
/// Snow: level of its crunch relative to a grain of the same strength.
const CRUNCHES: f32 = 1.62;
/// Splash of a paddle's blade at the lowest and at the highest force.
const BLADE: [f32; 2] = [0.26, 0.42];
/// The water that is pushed after the splash: time (s) and level relative to it.
const PUSHED: [(f32, f32); 4] = [(0.045, 0.70), (0.090, 0.55), (0.140, 0.40), (0.195, 0.25)];
/// Random variation of frequency and level.
const UNLIKE: f32 = 0.08;

/// Generator on the audio thread.
pub(super) struct Footing {
    grains: Grains,
    crunch: Crunch,
    share: f32,
    /// Configured strength of the water; 0: disabled.
    pub(super) water: f32,
    /// Last update by the script, and time since then (s).
    update: (u32, f32),
    /// While a slide lasts: time until the next small slip (s), and the current balance, -1 (left) to 1.
    due: f32,
    drift: f32,
    /// Time since the last turn (s).
    turned: f32,
    /// For the log: number of moments of each type, of small slips, and the highest level.
    told: [u32; 5],
    top: f32,
}

impl Footing {
    pub(super) fn new(seed: u64) -> Self {
        // Discards moments that were queued while no output was active.
        while next().is_some() {}
        Self::quiet(seed)
    }

    const fn quiet(seed: u64) -> Self {
        Self { grains: Grains::new(seed), crunch: Crunch::new(!seed), share: 0.0, water: 0.0, update: (0, SILENT), due: 0.0, turned: REPEATS, drift: 0.0, told: [0; 5], top: 0.0 }
    }

    /// Before each block of `frames`. `share`: configured strength; 0: disabled.
    pub(super) fn turn(&mut self, frames: usize, share: f32) {
        self.share = share;
        while let Some(moment) = next() {
            if share > 0.0 || moment.what == What::Blade && self.water > 0.0 {
                self.begin(&moment);
            }
        }
        self.turned += frames as f32 / RATE;
        let (dt, updates) = (frames as f32 / RATE, UPDATES.load(Relaxed));
        self.update = if updates == self.update.0 { (updates, self.update.1 + dt) } else { (updates, 0.0) };
        let slide = SLIDE.load(Relaxed);
        if share > 0.0 && slide != 0 && self.update.1 < SILENT {
            self.slides(dt, &unpack(slide));
        } else {
            // The report of the slope follows the slip at its beginning by one frame of the script.
            self.due = (self.due - dt).max(0.0);
        }
    }

    fn begin(&mut self, m: &Moment) {
        let side = if m.right { 1.0 } else { -1.0 };
        self.told[m.what as usize] += 1;
        let often = if m.what == What::Turn && std::mem::replace(&mut self.turned, 0.0) < REPEATS { REPEATED } else { 1.0 };
        match m.what {
            What::Turn if firm(m.on, m.deep) => self.grinds(m, 0.0, SHORT, often * SCUFF * mix([0.85, 1.0], m.hard), SIDE * side),
            What::Turn => self.grinds(m, 0.0, mix(LONG, m.hard), often * mix(TURN, m.hard), SIDE * side),
            What::Slips => {
                self.grinds(m, 0.0, SLIPS_FOR, SLIPS, LOWER * side);
                (self.due, self.drift) = (SLIPS_FOR + PAUSE, 0.0);
            }
            What::Holds => {
                // Both soles press into the material and stop: the weight, with little of the material after it.
                let loud = HOLDS * self.share * self.grains.unlike(UNLIKE);
                self.top = self.top.max(loud);
                let [a, b] = [0; 2].map(|_| self.grains.unlike(UNLIKE));
                self.grains.strike(0.0, (128.0 * a, Round, 0.8 * loud), (HIGHER * 70.0 * b, Round, 1.00 * loud), 0.004, LOWER * side);
                self.grinds(m, 0.012, 0.050, 0.4 * HOLDS, LOWER * side);
            }
            What::Blade => {
                let loud = mix(BLADE, m.hard) * self.water * self.grains.unlike(UNLIKE);
                self.top = self.top.max(loud);
                let [a, b] = [0; 2].map(|_| self.grains.unlike(UNLIKE));
                self.grains.strike(0.0, (168.0 * a, Round, 0.7 * loud), (92.0 * b, Round, loud), 0.008, SIDE * side);
                for (after, part) in PUSHED {
                    let hz = 128.0 * self.grains.unlike(UNLIKE);
                    self.grains.hit(after, hz, Round, part * loud, SIDE * side);
                }
            }
        }
    }

    /// A shoe grinds over the ground for `long` seconds: the displaced mass, then grains that thin out and become weaker.
    fn grinds(&mut self, m: &Moment, after: f32, long: f32, loud: f32, side: f32) {
        let loud = loud * self.share * self.grains.unlike(UNLIKE);
        self.top = self.top.max(loud);
        if m.deep > 0.0 {
            let snow = Under { deep: m.deep, trodden: m.trodden, wet: crate::snow::wet() };
            return self.crunch.sinks(&snow, after, long, CRUNCHES * loud, side, true);
        }
        let of = grit(m.on);
        let up = if m.what == What::Turn { 1.0 } else { HIGHER };
        let loud = loud * of.level;
        let (hz, part) = of.mass;
        if part > 0.0 {
            let hz = up * hz * self.grains.unlike(UNLIKE);
            self.grains.hit(after, hz, Round, part * loud, side);
        }
        let (mut at, mut first) = (0.004 * self.grains.dice.roll(), true);
        while at < long {
            let x = at / long;
            // The first grain has the full level, so that each grind has the same strength.
            let luck = if std::mem::take(&mut first) { 1.0 } else { 0.25 + 0.75 * self.grains.dice.roll().powf(of.few) };
            let hz = mix(of.hz, 1.0 - luck) * self.grains.unlike(UNLIKE);
            self.grains.touch(after + at, hz, of.shape, loud * luck * mix([1.0, FADES], x), side);
            at += of.apart * (1.0 + THINS * x) * mix([0.55, 1.45], self.grains.dice.roll());
        }
    }

    /// The small slips of a slide. Each is a short group of grains; the pauses between them vary by a factor of 6.
    fn slides(&mut self, dt: f32, m: &Moment) {
        self.due -= dt;
        if self.due > 0.0 {
            return;
        }
        let [least, slow, fast] = SLIP_LONG;
        let long = mix([least, mix([slow, fast], m.hard)], self.grains.dice.roll());
        // The balance shifts by a random amount and returns to the middle.
        self.drift = (0.6 * self.drift + 1.1 * (self.grains.dice.roll() - 0.5)).clamp(-1.0, 1.0);
        let side = DRIFT * self.drift + if m.right { LOWER } else { -LOWER };
        let level = mix(SLIDES, m.hard);
        let lump = self.grains.dice.roll() < LUMPS && m.deep <= 0.0;
        if lump {
            // One stone or lump alone.
            let loud = level * LUMP * grit(m.on).level * self.share * self.grains.unlike(UNLIKE);
            let hz = [0.9 * grit(m.on).hz[0], HIGHER * 72.0].map(|hz| hz * self.grains.unlike(UNLIKE));
            self.top = self.top.max(loud);
            self.grains.strike(0.0, (hz[0], grit(m.on).shape, loud), (hz[1], Round, 0.24 * loud), 0.004, side);
        } else {
            let level = level * mix([0.80, 1.05], self.grains.dice.roll());
            self.grinds(m, 0.0, long, level, side);
        }
        self.told[4] += 1;
        let pause = mix(EVERY, m.hard) * mix([0.30, 1.80], self.grains.dice.roll().powf(1.2));
        self.due = if lump { 0.030 } else { long } + pause.max(PAUSE);
    }

    /// Adds the output to a part of the block. Returns the level of what is active or about to start (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.grains.add(to, 1.0 / LOUDER);
        self.crunch.add(to, 1.0 / LOUDER);
        self.grains.soon(super::order::AHEAD).max(self.crunch.soon(super::order::AHEAD)) / LOUDER
    }

    /// Log line for the period since the last call. None: no moments.
    pub(super) fn told(&mut self) -> Option<String> {
        let ([turns, slides, ends, blades, slips], top) = (std::mem::take(&mut self.told), std::mem::take(&mut self.top));
        let any = turns + slides + ends + blades + slips > 0;
        any.then(|| format!("footing: {turns} sharp turns, {slides} slides with {slips} slips, {ends} ended, {blades} blades of a paddle, up to {top:.2}"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt;
    use super::*;

    const LOOSE: [Ground; 5] = [Grass, Earth, Sand, Gravel, Mud];

    fn of(what: What, hard: f32, on: Ground) -> Moment {
        Moment { what, hard, right: true, on, deep: 0.0, trodden: false }
    }

    /// Output as sent to the actuators; `at` is called before each block of 10 ms.
    fn made(seed: u64, seconds: f32, mut at: impl FnMut(&mut Footing, usize)) -> Vec<[f32; 2]> {
        let mut footing = Footing::quiet(seed);
        (footing.share, footing.water) = (1.0, 1.0);
        let mut all = vec![[0.0; 2]; (seconds * RATE) as usize];
        for (n, block) in all.chunks_mut(480).enumerate() {
            at(&mut footing, n);
            footing.add(block);
            block.iter_mut().for_each(|x| *x = x.map(|x| x * LOUDER));
        }
        all
    }

    fn hand(of: &[[f32; 2]], hand: usize) -> Vec<f32> {
        of.iter().map(|x| x[hand]).collect()
    }

    /// Mean strength in the left and in the right hand over many seeds (dB), and the highest peak.
    fn mean(m: Moment) -> ([f32; 2], f32) {
        let all: Vec<_> = (1..40).map(|seed| made(seed, 0.5, |f, n| if n == 1 { f.begin(&m) })).collect();
        let top = all.iter().flatten().flatten().fold(0.0f32, |t, x| t.max(x.abs()));
        ([0, 1].map(|i| all.iter().map(|x| felt::over(&hand(x, i))).sum::<f32>() / all.len() as f32), top)
    }

    /// Each moment has its level on each ground, on its side, and stays within the range of the actuators at 100%.
    #[test]
    fn each_moment_has_its_level() {
        let mut wrong = Vec::new();
        let mut check = |name: String, m: Moment, range: std::ops::Range<f32>, sides: std::ops::Range<f32>| {
            let ([left, right], top) = mean(m);
            println!("{name}: {left:.1} and {right:.1} dB, peak {top:.2}");
            if !range.contains(&right) || !sides.contains(&(right - left)) || top > 0.9 {
                wrong.push(name);
            }
        };
        let snow = |m: Moment| Moment { deep: 0.66, ..m };
        for (what, hard, range, sides) in [
            (What::Turn, 1.0, 27.0..29.5, 4.0..7.5),
            (What::Turn, 0.0, 24.8..28.0, 4.0..7.5),
            (What::Slips, 1.0, 31.0..33.5, 0.0..3.0),
            (What::Holds, 1.0, 29.0..31.5, 0.0..3.0),
        ] {
            for on in LOOSE {
                check(format!("{what:?} {hard} {on:?}"), of(what, hard, on), range.clone(), sides.clone());
            }
            check(format!("{what:?} {hard} snow"), snow(of(what, hard, Stone)), range, sides);
        }
        for (hard, range) in [(1.0, 36.0..38.5), (0.4, 34.0..36.5)] {
            check(format!("Blade {hard}"), of(What::Blade, hard, Stone), range, 4.0..7.5);
        }
        check("Turn Stone".into(), of(What::Turn, 1.0, Stone), 22.5..25.0, 4.0..7.5);
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// A slide has at most this share of its energy near the resonance of the actuators.
    #[test]
    fn a_slide_is_no_rumble() {
        for on in LOOSE {
            let begins = made(5, 0.5, |f, n| if n == 1 { f.begin(&of(What::Slips, 1.0, on)) });
            let goes = made(5, 12.0, |f, _| f.slides(0.01, &of(What::Slips, 0.6, on)));
            let ends = made(5, 0.5, |f, n| if n == 1 { f.begin(&of(What::Holds, 1.0, on)) });
            let low = [begins, goes, ends].map(|x| super::super::grain::tests::parts(&hand(&x, 1), [[20, 90]])[0]);
            let most = if on == Mud { 0.62 } else { 0.40 };
            println!("{on:?}: {low:.2?}");
            assert!(low.iter().all(|x| *x < most), "{on:?}: {low:.2?}");
        }
    }

    /// A turn is over after its duration.
    #[test]
    fn moments_are_short() {
        let ends = |m: Moment| (1..20).map(|seed| made(seed, 0.6, |f, n| if n == 0 { f.begin(&m) }).iter().rposition(|x| x[1].abs() > 0.01).unwrap() as f32 / RATE).fold(0.0f32, f32::max);
        for on in LOOSE {
            let turn = ends(of(What::Turn, 1.0, on));
            println!("{on:?}: turn {turn:.3}");
            assert!((0.10..0.20).contains(&turn), "{on:?}: {turn}");
        }
        assert!(ends(of(What::Turn, 1.0, Stone)) < 0.095);
    }

    /// A slide consists of separate slips: the pauses between them are irregular and make up a large part of it at every
    /// speed; it is stronger and denser with speed, and does not stay in one hand.
    #[test]
    fn a_slide_is_irregular() {
        for on in LOOSE {
            let at = |hard: f32| {
                let all = made(5, 12.0, |f, _| f.slides(0.01, &of(What::Slips, hard, on)));
                let [left, right] = [0, 1].map(|i| felt::levels(&hand(&all, i), 10));
                let both: Vec<f32> = left.iter().zip(&right).map(|(a, b)| a.max(*b)).take(12_000).collect();
                let quiet = both.iter().filter(|x| **x < 12.0).count() as f32 / both.len() as f32;
                // Pauses: at least 25 ms below 12 dB.
                let mut pauses = vec![0usize];
                both.iter().for_each(|x| if *x < 12.0 { *pauses.last_mut().unwrap() += 1 } else if *pauses.last().unwrap() > 0 { pauses.push(0) });
                pauses.retain(|p| *p >= 25);
                let n = pauses.len() as f32;
                let long = pauses.iter().sum::<usize>() as f32 / n;
                let varies = (pauses.iter().map(|p| (*p as f32 - long).powi(2)).sum::<f32>() / n).sqrt() / long;
                let most = felt::best(&all);
                let to_left = left.iter().zip(&right).filter(|(a, b)| a.max(**b) > 18.0 && *a > *b).count() as f32;
                let to_right = left.iter().zip(&right).filter(|(a, b)| a.max(**b) > 18.0 && *b > *a).count() as f32;
                println!("{on:?} {hard}: quiet {quiet:.2}, {:.1} slips/s, pause {long:.0} ms, varies {varies:.2}, up to {most:.1} dB, left {:.2}", n / 12.0, to_left / (to_left + to_right));
                (quiet, n / 12.0, varies, most, to_left / (to_left + to_right))
            };
            let (slow, fast) = (at(0.0), at(1.0));
            assert!(slow.0 > 0.55 && fast.0 > 0.50 && slow.1 < fast.1, "{on:?}: quiet {} and {}, {} and {} a second", slow.0, fast.0, slow.1, fast.1);
            assert!(slow.2 > 0.33 && fast.2 > 0.33, "{on:?}: regular");
            assert!((22.0..29.0).contains(&slow.3) && (26.0..31.0).contains(&fast.3), "{on:?}: {} and {} dB", slow.3, fast.3);
            assert!((0.08..0.48).contains(&fast.4), "{on:?}: the lower side is stronger, but not always");
        }
    }

    /// Moments and the slide pass from the script unchanged, follow the configured strength, and end with the updates.
    #[test]
    fn the_script_reaches_the_audio_thread() {
        let _alone = super::super::feet::tests::one();
        let mut footing = Footing::new(3);
        for m in [Moment { deep: 0.6, trodden: true, ..of(What::Turn, 0.25, Ice) }, Moment { right: false, ..of(What::Holds, 1.0, Sand) }] {
            assert_eq!(unpack(pack(&m)), m);
        }
        let mut run = |share: f32, updates: bool| {
            let mut block = vec![[0.0; 2]; 480];
            let mut top = 0.0f32;
            for _ in 0..200 {
                if updates {
                    slide(Some(of(What::Slips, 1.0, Gravel)));
                }
                footing.turn(480, share);
                block.fill([0.0; 2]);
                footing.add(&mut block);
                top = block.iter().flatten().fold(top, |t, x| t.max(x.abs()));
            }
            top
        };
        assert_eq!(run(0.0, true), 0.0);
        assert!(run(1.0, true) > 0.0);
        run(1.0, false);
        assert_eq!(run(1.0, false), 0.0, "no updates");
        slide(None);
        moment(of(What::Turn, 1.0, Gravel));
        assert!(run(1.0, false) > 0.0 && footing.told().is_some_and(|line| line.starts_with("footing: 1 sharp turns")));
        assert_eq!(taken(), (vec![], None));
    }
}
