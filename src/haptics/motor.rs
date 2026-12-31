//! The sound of the engine of the player's vehicle, for revving.rs.
//!
//! The title mixes the engine and the exhaust of each vehicle near the camera into groups of their own, before their
//! distance, their direction and the surroundings are applied, and plays these groups into the effects. The groups are
//! found from the vehicle itself, through the title's own pointers ([`of`]), so no other engine can be taken for it. At
//! the end of each frame the mixer thread stores their sum at a quarter of the sampling rate (12 kHz). From this the
//! sound thread makes a signal for the hand:
//!
//! - The part below 250 Hz is used as it is.
//! - The part above it cannot be felt, but the course of its level can: the roughness of the exhaust. Its components
//!   between 30 and 110 Hz are added.
//! - The sum is compensated for the resonance of the shell and for the sensitivity of the hand ([`Feels`]).
//! - The level of the title's sound differs from engine to engine and rises with the revs. A gain control brings it to a
//!   strength of 1, relative to the perception threshold. It is slow, so the onset, the rev limiter, the overrun and
//!   single bangs remain, but it keeps them within a range ([`BELOW`], [`ABOVE`]).

use std::f64::consts::{SQRT_2, TAU};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*, fence};

use super::rain::RATE;
use super::scenes::{CHANNELS, GROUP, PART, WHERE, quarter};
use super::{FRAME, measure};
use crate::loader::peek;

// ---- Which groups, on the title's thread for its vehicles ------------------

/// Pool of the title's engine sounds (build 1.0.2.1), one of the types of sounds that a vehicle has: the address of its
/// entries, their size, their maximum number, the address of a word for each of them, and the bit in that word that marks
/// an entry as used.
const ENGINES: usize = 0x9E2_E670;
/// Offsets in an entry: its type (`OF_AN_ENGINE`), its owner, and in that the vehicle; the addresses of its engines, and
/// their number.
const OF_AN_ENGINE: usize = 0x662_BA70;
const WHOSE: usize = 0x40;
const VEHICLE: usize = 0xB0;
const EACH: usize = 0x68;
const COUNT: usize = 0x78;
/// Offsets in an engine: a group for the engine and one for the exhaust, or else one group with four channels, of which
/// the first is the engine and the second the exhaust. Each is the address of an entry in the title's list of such
/// groups, which begins with the address of the group; 0: there is none.
const APART: [usize; 2] = [0xE0, 0xE8];
const AS_ONE: usize = 0x118;
/// Number of channels that are used, and maximum number of groups of a vehicle.
const USED: u32 = 2;
const MOST: usize = 4;
/// Maximum number of entries that are searched; the interval until the second search for the same vehicle (ms), and how
/// many times it is doubled, as each search costs up to a millisecond.
const ENTRIES: usize = 512;
const AGAIN: u64 = 250;
const RARER: u64 = 5;

/// Addresses of the groups of the player's vehicle; 0: none.
static GROUPS: [AtomicUsize; MOST] = [const { AtomicUsize::new(0) }; MOST];

/// The groups of this engine sound, if it belongs to the vehicle.
fn groups(base: usize, sound: usize, vehicle: usize) -> Option<[usize; MOST]> {
    if peek::<usize>(sound)? != base + OF_AN_ENGINE || peek::<usize>(peek::<usize>(sound + WHOSE)? + VEHICLE)? != vehicle {
        return None;
    }
    let count = peek::<u32>(sound + COUNT)?.min(2) as usize;
    let engines = peek::<[usize; 2]>(sound + EACH)?;
    let group = |at: usize| peek::<usize>(at).filter(|&entry| entry != 0).and_then(peek::<usize>).unwrap_or(0);
    let mut all = [0; MOST];
    for (to, engine) in all.chunks_exact_mut(2).zip(&engines[..count]) {
        match group(engine + AS_ONE) {
            0 => to.copy_from_slice(&APART.map(|at| group(engine + at))),
            one => to[0] = one,
        }
    }
    Some(all)
}

/// The engine sound of this vehicle.
fn search(base: usize, vehicle: usize) -> Option<usize> {
    let [all, sizes, _, _, _, words, bit] = peek::<[usize; 7]>(peek::<usize>(base + ENGINES)?)?;
    let [long, room] = [sizes & 0xFFFF_FFFF, sizes >> 32];
    (0..room.min(ENTRIES)).find_map(|i| {
        let one = all + i * long;
        (peek::<u32>(words + 4 * i)? & bit as u32 != 0 && groups(base, one, vehicle).is_some()).then_some(one)
    })
}

/// Called once per game frame for the player's vehicle: finds the groups of its engine. 0: there is no vehicle whose
/// engine can be felt. `now`: time (ms).
pub(crate) fn of(base: usize, vehicle: usize, now: u64) {
    static SOUND: AtomicUsize = AtomicUsize::new(0);
    /// When it was last searched for, for which vehicle, and how many times.
    static SEARCHED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    let known = |sound: usize| (vehicle != 0 && sound != 0).then(|| groups(base, sound, vehicle)).flatten();
    let found = known(SOUND.load(Relaxed)).or_else(|| {
        let [last, whose, times] = SEARCHED.each_ref().map(|x| x.load(Relaxed));
        let times = if whose == vehicle as u64 { times } else { 0 };
        if vehicle == 0 || times > 0 && now.saturating_sub(last) < AGAIN << (times - 1).min(RARER) {
            return None;
        }
        SEARCHED.iter().zip([now, vehicle as u64, times + 1]).for_each(|(to, x)| to.store(x, Relaxed));
        let sound = search(base, vehicle)?;
        SOUND.store(sound, Relaxed);
        SEARCHED[2].store(0, Relaxed);
        known(sound)
    });
    if measure::ON && vehicle != 0 {
        tells::found(vehicle, found);
    }
    GROUPS.iter().zip(found.unwrap_or_default()).for_each(|(to, group)| to.store(group, Relaxed));
}

// ---- Input, on the title's mixer thread ------------------------------------

/// Number of samples that are kept: a third of a second.
const KEEPS: usize = 4096;
/// Sum of the groups, indexed by the number of the sample (a quarter of the ring's count); the number of the first sample
/// from which on there is no gap, and the end of the stored samples.
static HEARD: [AtomicU32; KEEPS] = [const { AtomicU32::new(0) }; KEEPS];
static FROM: AtomicU64 = AtomicU64::new(0);
static UP_TO: AtomicU64 = AtomicU64::new(0);
/// From the sound thread: whether the sum is needed.
static WANTED: AtomicBool = AtomicBool::new(false);
/// For each group a number computed from its last samples. If they are the same in the next frame, the title has not
/// mixed the group, and its buffer still contains the previous frame.
static LAST: [AtomicU64; MOST] = [const { AtomicU64::new(0) }; MOST];

/// Called at the end of the mixer's frame, on its thread. `at`: number of its first sample in the ring.
///
/// # Safety
/// Only on the mixer's own thread, with its mixer.
pub(super) unsafe fn frame(mixer: usize, at: u64) {
    if !WANTED.load(Relaxed) {
        return;
    }
    // SAFETY: by contract.
    let (first, count) = unsafe { (((mixer + 0x18) as *const usize).read(), ((mixer + 0x14) as *const u32).read() as usize) };
    let mut sum = [0.0f32; PART];
    for (group, last) in GROUPS.iter().zip(&LAST) {
        let group = group.load(Relaxed);
        let is_one = first != 0 && group >= first && (group - first) % GROUP == 0 && (group - first) / GROUP < count;
        let mut one = [0.0f32; PART];
        if is_one {
            // SAFETY: one of the mixer's groups; the title has just used its buffers itself.
            unsafe {
                let channels = ((group + CHANNELS) as *const u32).read().min(USED) as usize;
                for channel in (0..channels).filter_map(|i| ((group + WHERE + i * 8) as *const *const [f32; FRAME]).read().as_ref()) {
                    quarter(channel, |i, x| one[i] += x);
                }
            }
        }
        let is = one.iter().fold(0u64, |sum, x| sum.rotate_left(7) ^ u64::from(x.to_bits()));
        if last.swap(is, Relaxed) != is {
            sum.iter_mut().zip(one).for_each(|(to, x)| *to += if x.is_finite() { x } else { 0.0 });
        }
    }
    tell(&sum, at);
    if measure::ON {
        // SAFETY: by contract.
        unsafe { tells::frame(first, count) };
    }
}

/// Stores one frame of the sum.
fn tell(heard: &[f32; PART], at: u64) {
    let from = at / 4;
    if UP_TO.load(Relaxed) != from {
        FROM.store(from, Relaxed);
    }
    // `FROM` becomes visible before the samples that replace the oldest ones.
    fence(Release);
    for (i, x) in (from as usize..).zip(heard) {
        HEARD[i % KEEPS].store(x.to_bits(), Relaxed);
    }
    UP_TO.store(from + PART as u64, Release);
}

/// The sample with this number; 0 if it is not stored.
fn sample(n: u64) -> f32 {
    let x = f32::from_bits(HEARD[n as usize % KEEPS].load(Relaxed));
    fence(Acquire);
    let up_to = UP_TO.load(Relaxed);
    if n >= FROM.load(Relaxed) && n < up_to && n + (KEEPS - PART) as u64 > up_to { x } else { 0.0 }
}

// ---- Filters ---------------------------------------------------------------

/// Sampling rate of the sum (Hz).
const HERE: f64 = RATE as f64 / 4.0;

/// A second-order filter.
#[derive(Clone, Copy, Default)]
struct Two {
    b: [f64; 3],
    a: [f64; 2],
    kept: [f64; 2],
}

impl Two {
    /// From the coefficients of s², s and 1 in the numerator and in the denominator of the analogue filter.
    fn new(over: [f64; 3], under: [f64; 3]) -> Self {
        let k = 2.0 * HERE;
        let of = |[two, one, none]: [f64; 3]| [two * k * k + one * k + none, 2.0 * (none - two * k * k), two * k * k - one * k + none];
        let (b, a) = (of(over), of(under));
        Self { b: b.map(|b| b / a[0]), a: [a[1] / a[0], a[2] / a[0]], kept: [0.0; 2] }
    }

    fn low(hz: f64, sharp: f64) -> Self {
        let w = TAU * hz;
        Self::new([0.0, 0.0, w * w], [1.0, w / sharp, w * w])
    }

    fn high(hz: f64, sharp: f64) -> Self {
        let w = TAU * hz;
        Self::new([1.0, 0.0, 0.0], [1.0, w / sharp, w * w])
    }

    fn step(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.kept[0];
        self.kept = [self.b[1] * x - self.a[0] * y + self.kept[1], self.b[2] * x - self.a[1] * y];
        y
    }
}

/// Compensation for the shell and the hand: a component of the amplitude 1 results in a level at the actuators that a
/// hand just perceives, accurate to 1.5 dB from 40 to 150 Hz. The inverse of the resonance (57 Hz, Q 2.6), of the high-pass
/// at 300 Hz in the sensitivity of the hand, and of the movement at a constant acceleration. It ends at [`DEEPEST`] (Hz),
/// as the actuators would have to move too far below that. Above 150 Hz a component is weaker, as in the filter `felt`,
/// which shows how strong the result is relative to the perception threshold.
struct Feels {
    shell: Two,
    /// First-order part: its coefficients, and its state.
    hand: ([f64; 3], f64),
    felt: Two,
}
const DEEPEST: f64 = 32.0;
const LEAST: f64 = 0.002_917;

impl Feels {
    fn new() -> Self {
        let [shell, deep, hand] = [57.0, DEEPEST, 300.0].map(|hz| TAU * hz);
        let (k, whole) = (2.0 * HERE, 2.0 * HERE + deep);
        Self {
            shell: Two::new([1.0, shell / 2.6, shell * shell], [1.0, deep / 0.75, deep * deep]),
            hand: ([(k + hand) / whole, (hand - k) / whole, (deep - k) / whole], 0.0),
            felt: Two::low(200.0, 0.8),
        }
    }

    /// The level at the actuators, and what is felt of it.
    fn step(&mut self, x: f64) -> [f64; 2] {
        let (x, felt) = (self.shell.step(x), self.felt.step(x));
        let ([now, before, was], kept) = &mut self.hand;
        let y = *now * x + *kept;
        *kept = *before * x - *was * y;
        [LEAST * y, felt]
    }
}

// ---- The signal, on the sound thread ---------------------------------------

/// The part that is used as it is (Hz, two filters of second order with these Q factors).
const LOWEST: f64 = 32.0;
const LOW: (f64, [f64; 2]) = (250.0, [0.54, 1.31]);
/// The roughness: the frequency from which on the level of the sound is followed, the range of its course (Hz), and its
/// share relative to the low part if it varies between 0 and twice its mean.
const HIGH: f64 = 300.0;
const COURSE: [f64; 2] = [30.0, 110.0];
const ROUGH: f64 = 1.3;
/// Time over which the levels of both parts are averaged (s).
const PARTS: f64 = 0.25;
/// Gain control: time over which the strength is averaged, and the times in which the gain falls and rises (s). The
/// strength is the mean of the fourth power, as single strokes are felt more than their mean square shows.
const LEVEL: f64 = 0.045;
const FALLS: f64 = 0.012;
const RISES: f64 = 0.8;
/// The mean strength never falls further below the intended one than this (factor); and the peaks never exceed it by
/// more than this.
const BELOW: f64 = 0.60;
const ABOVE: f64 = 2.2;
/// Time (s) in which a peak is forgotten by that limit, and by which the first gain is found.
const PEAK: f64 = 0.015;
const FIRST: f64 = 0.12;
/// Level (mean square root) below which there is no engine. It counts as present after the first time (s), and remains
/// so until there has been nothing for the difference to the second one.
const SILENT: f64 = 0.002;
const THERE: [f64; 2] = [0.05, 0.12];
/// Time over which that level is averaged (s).
const INPUT: f64 = 0.025;

/// The engine as the hand feels it.
pub(super) struct Motor {
    /// Number of the next frame of the ring that is output.
    at: u64,
    /// The signal at the actuators for the current and for the next sample at 12 kHz.
    out: [f32; 2],
    deep: Two,
    low: [Two; 2],
    high: Two,
    hull: Two,
    course: Two,
    feels: Feels,
    /// Mean square of the low part, mean level of the high part, mean square of the input, mean of the fourth power and
    /// peak of what is felt, and the gain.
    parts: [f64; 2],
    input: f64,
    level: f64,
    peak: f64,
    gain: f64,
    /// Time since the analysis began, and for how long there has been a sound (s).
    since: f64,
    there: f64,
    told: tells::Told,
}

impl Motor {
    pub(super) fn new() -> Self {
        let (hz, [one, two]) = LOW;
        Self {
            at: 0, out: [0.0; 2], deep: Two::high(LOWEST, 0.71), low: [Two::low(hz, one), Two::low(hz, two)], high: Two::high(HIGH, 0.71), hull: Two::low(COURSE[1], 0.71), course: Two::high(COURSE[0], 0.71),
            feels: Feels::new(), parts: [0.0; 2], input: 0.0, level: 0.0, peak: 0.0, gain: 1.0, since: 0.0, there: 0.0, told: tells::Told::default(),
        }
    }

    /// Called before each block. `from`: number of its first frame in the title's mix. `wanted`: whether an engine is
    /// running that may be felt; otherwise nothing is analysed.
    pub(super) fn hears(&mut self, from: u64, wanted: bool) {
        if WANTED.swap(wanted, Relaxed) != wanted {
            *self = Self { told: std::mem::take(&mut self.told), ..Self::new() };
        }
        self.at = from;
    }

    /// Whether the title mixes an engine sound of this vehicle at the moment.
    pub(super) fn there(&self) -> bool {
        self.there >= THERE[0]
    }

    /// The next sample at the actuators, with a mean strength of 1 relative to the perception threshold.
    pub(super) fn next(&mut self) -> f32 {
        let part = self.at % 4;
        if part == 0 {
            self.out = [self.out[1], self.step(f64::from(sample(self.at / 4)))];
        }
        self.at += 1;
        self.out[0] + (self.out[1] - self.out[0]) * part as f32 * 0.25
    }

    fn step(&mut self, x: f64) -> f32 {
        const DT: f64 = 1.0 / HERE;
        let near = |is: &mut f64, to: f64, time: f64| *is += (to - *is) * (DT / time);
        self.since += DT;
        near(&mut self.input, x * x, INPUT);
        let silent = self.input < SILENT * SILENT;
        self.there = if silent { (self.there.min(THERE[1]) - DT).max(0.0) } else { self.there + DT };
        let low = self.deep.step(x);
        let low = self.low.iter_mut().fold(low, |x, filter| filter.step(x));
        let high = self.high.step(x).abs();
        let course = self.course.step(self.hull.step(high));
        // At the beginning the means are those since then.
        let time = self.since.clamp(2.0 * DT, PARTS);
        near(&mut self.parts[0], low * low, time);
        near(&mut self.parts[1], high, time);
        let rough = ROUGH * (SQRT_2 * self.parts[0].sqrt() / self.parts[1].max(1e-6)).min(8.0);
        let [y, felt] = self.feels.step(low + rough * course);
        near(&mut self.level, felt.powi(4), self.since.clamp(2.0 * DT, LEVEL));
        self.peak = (self.peak * (1.0 - DT / PEAK)).max(felt.abs());
        if silent {
            // The gain remains, so that the next sound does not begin with the highest one.
            return (self.gain * y) as f32;
        }
        let wanted = 1.0 / self.strength().max(1e-6);
        let time = if self.there < FIRST { 0.01 } else if wanted < self.gain { FALLS } else { RISES };
        near(&mut self.gain, wanted, time);
        self.gain = self.gain.max(BELOW * wanted).min(ABOVE / self.peak.max(1e-9));
        (self.gain * y) as f32
    }

    /// Strength of what is felt, before the gain: the amplitude of a wave that is as strong.
    fn strength(&self) -> f64 {
        (self.level * 8.0 / 3.0).sqrt().sqrt()
    }

    /// Diagnostic builds only: notes the block that has been output. `rpm`: engine speed; `real`: share of the title's
    /// sound in what is felt; `felt`: whether anything is felt.
    pub(super) fn notes(&mut self, rpm: f32, real: f32, felt: bool) {
        if measure::ON {
            let numbers = [f64::from(rpm), self.input.sqrt(), self.gain * self.strength(), f64::from(real)];
            self.told.block(numbers, felt, self.at);
        }
    }
}

/// Diagnostic builds only: which groups are used, their level, how their pitch follows the engine speed, and the loudest
/// other groups of this type, for the log.
mod tells {
    use super::super::listen::{Group, number};
    use super::super::scenes::top_of;
    use super::*;

    /// Peak of each of the title's groups for single vehicles and loudspeakers since the last line.
    static TOPS: [AtomicU32; 256] = [const { AtomicU32::new(0) }; 256];
    /// Address of the first group, and the names of all groups (their hashes).
    static FIRST: AtomicUsize = AtomicUsize::new(0);
    static NAMES: [AtomicU32; 256] = [const { AtomicU32::new(0) }; 256];
    /// Offset of the hash of its name in a group.
    const NAME: usize = 0x810;

    /// # Safety
    /// Only on the mixer's own thread, with its groups.
    pub(super) unsafe fn frame(first: usize, count: usize) {
        let is_new = FIRST.swap(first, Relaxed) != first;
        for (i, (top, name)) in TOPS.iter().zip(&NAMES).enumerate().take(count) {
            // SAFETY: by contract.
            unsafe {
                if is_new {
                    let hash = ((first + i * GROUP + NAME) as *const u32).read();
                    name.store(if OF_ONE.contains(&hash) { hash } else { 0 }, Relaxed);
                }
                if name.load(Relaxed) != 0 {
                    top.fetch_max(top_of(first, i, count).to_bits(), Relaxed);
                }
            }
        }
    }

    /// The names of the groups that the title assigns to single vehicles and loudspeakers (their hashes).
    const OF_ONE: [u32; 64] = {
        let (mut all, mut i) = ([0; 64], 0);
        while i < 64 {
            all[i] = match i {
                0..32 => number("Dyn", Some(i as u8)),
                32..48 => number("DynStereo", Some(i as u8 - 32)),
                _ => number("DynQuad", Some(i as u8 - 48)),
            };
            i += 1;
        }
        all
    };

    /// Whether the engine sound of the vehicle is known, and its number of groups, whenever this changes.
    pub(super) fn found(vehicle: usize, groups: Option<[usize; MOST]>) {
        static LAST: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
        let many = groups.map_or(0, |all| 1 + all.iter().filter(|&&g| g != 0).count());
        let is_new = LAST[0].swap(vehicle, Relaxed) != vehicle;
        if (LAST[1].swap(many, Relaxed) != many || is_new) && LAST[2].fetch_add(1, Relaxed) < 60 {
            tracing::info!("motor: {}", if many == 0 { "no engine sound of this vehicle is known".into() } else { format!("the engine sound of this vehicle has {} groups", many - 1) });
        }
    }

    /// Sums for a correlation: number, and for each of the two values the sum and the sum of the squares; the products.
    #[derive(Default, Clone, Copy)]
    struct Alike([f64; 6]);

    impl Alike {
        fn adds(&mut self, x: f64, y: f64) {
            self.0.iter_mut().zip([1.0, x, x * x, y, y * y, x * y]).for_each(|(to, x)| *to += x);
        }
        fn is(&self) -> f64 {
            let [n, x, xx, y, yy, xy] = self.0;
            (n * xy - x * y) / ((n * xx - x * x) * (n * yy - y * y)).max(1e-12).sqrt()
        }
    }

    /// One phase in which the engine is felt.
    #[derive(Default)]
    pub(super) struct Told {
        blocks: u32,
        idle: u32,
        rpm: [f64; 2],
        /// Of the title's sound: sum and maximum of the level, sum of the felt level (dB), and sum of its share.
        level: [f64; 4],
        pitch: Alike,
        loud: Alike,
        lines: u32,
    }

    impl Told {
        pub(super) fn block(&mut self, [rpm, input, felt, real]: [f64; 4], is_felt: bool, up_to: u64) {
            if !is_felt {
                self.idle += 1;
                if self.idle == 30 && self.blocks > 20 {
                    self.line();
                }
                if self.idle >= 30 {
                    *self = Self { lines: self.lines, idle: 30, ..Self::default() };
                }
                return;
            }
            // The samples of the last 10 ms: their pitch by the ratio of the slope to the level.
            let last: [f32; 120] = std::array::from_fn(|i| sample((up_to / 4).saturating_sub(120) + i as u64));
            let (far, large) = (last.windows(2).map(|w| f64::from((w[1] - w[0]).abs())).sum::<f64>(), last.iter().map(|x| f64::from(x.abs())).sum::<f64>());
            if large > 1e-3 {
                self.pitch.adds(rpm, HERE / TAU * far / large);
                self.loud.adds(rpm, input.max(1e-6).log10());
            }
            self.rpm = if self.blocks == 0 { [rpm; 2] } else { [self.rpm[0].min(rpm), self.rpm[1].max(rpm)] };
            self.level = [self.level[0] + input, self.level[1].max(input), self.level[2] + 20.0 * felt.max(1e-3).log10(), self.level[3] + real];
            (self.blocks, self.idle) = (self.blocks + 1, 0);
            // The signal itself, for the choice of the constants above: the engine speed and 120 samples of 16 bits.
            let samples = last.iter().flat_map(|x| ((x.clamp(-2.0, 2.0) * 16_000.0) as i16).to_le_bytes());
            measure::note(RECORD, &(rpm as f32).to_le_bytes().into_iter().chain(samples).collect::<Vec<_>>());
        }

        fn line(&mut self) {
            let (first, n) = (FIRST.load(Relaxed), f64::from(self.blocks));
            let mut others: Vec<(f32, u32)> = TOPS.iter().zip(&NAMES).map(|(top, name)| (f32::from_bits(top.swap(0, Relaxed)), name.load(Relaxed))).collect();
            let own: Vec<String> = GROUPS.iter().map(|g| g.load(Relaxed)).filter(|&g| g >= first && first != 0).map(|g| {
                others.get_mut((g - first) / GROUP).map_or(String::new(), |of| format!("{} {:.3}", Group::of(of.1), std::mem::take(&mut of.0)))
            }).collect();
            others.sort_by(|a, b| b.0.total_cmp(&a.0));
            self.lines += 1;
            if self.lines <= 60 {
                let others: Vec<String> = others.iter().take(3).map(|(top, name)| format!("{} {top:.3}", Group::of(*name))).collect();
                tracing::info!(
                    "motor: {:.1} s, {:.0} to {:.0} rpm, its own sound for {:.0}%; groups [{}], mean {:.4}, {:.4} at most, felt {:+.1} dB; with the rpm: pitch r {:.2}, level r {:.2}; other groups [{}]",
                    n * 0.01, self.rpm[0], self.rpm[1], 100.0 * self.level[3] / n, own.join(", "), self.level[0] / n, self.level[1], self.level[2] / n, self.pitch.is(), self.loud.is(), others.join(", "),
                );
            }
        }
    }

    /// Type of the records in the file of the measurements.
    const RECORD: u8 = 23;
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::felt::levels;
    use super::super::rain::Dice;
    use super::super::{Is, RING, now_is};
    use super::*;
    use crate::ground::tests::Title;
    use std::f32::consts::TAU as TURN;

    /// The mixer of the title with a few of its groups, and the groups of a vehicle.
    pub(in crate::haptics) struct Mixer {
        groups: Vec<u64>,
        mixer: [u64; 4],
        channels: Vec<Box<[f32; FRAME]>>,
        _one: std::sync::MutexGuard<'static, ()>,
    }
    const COUNT: usize = 12;

    impl Mixer {
        /// `each`: number of channels of each group, from the first one on.
        pub(in crate::haptics) fn new(each: &[u32]) -> Self {
            let one = super::super::tests::one();
            let mut of = Self { groups: vec![0; COUNT * GROUP / 8], mixer: [0; 4], channels: (0..4 * COUNT).map(|_| Box::new([0.0; FRAME])).collect(), _one: one };
            for (i, many) in each.iter().enumerate() {
                of.groups[(i * GROUP + CHANNELS) / 8] = u64::from(*many);
                for k in 0..*many as usize {
                    of.groups[(i * GROUP + WHERE) / 8 + k] = of.channels[4 * i + k].as_ptr() as u64;
                }
            }
            (of.mixer[2], of.mixer[3]) = ((COUNT as u64) << 32, of.groups.as_ptr() as u64);
            now_is(Is::Plays);
            GROUPS.iter().for_each(|g| g.store(0, Relaxed));
            LAST.iter().for_each(|l| l.store(0, Relaxed));
            WANTED.store(false, Relaxed);
            of
        }

        pub(in crate::haptics) fn group(&self, n: usize) -> usize {
            self.groups.as_ptr() as usize + n * GROUP
        }

        /// The vehicle has these groups.
        pub(in crate::haptics) fn has(&self, groups: &[usize]) {
            GROUPS.iter().zip(groups.iter().map(|n| self.group(*n)).chain([0; MOST])).for_each(|(to, g)| to.store(g, Relaxed));
        }

        /// The samples of a channel of a group in the next frame.
        pub(in crate::haptics) fn plays(&mut self, group: usize, channel: usize, samples: &[f32]) {
            self.channels[4 * group + channel].copy_from_slice(samples);
        }

        pub(in crate::haptics) fn done(&self) {
            // SAFETY: the mixer and its groups are complete.
            unsafe { frame(self.mixer.as_ptr() as usize, RING.got()) };
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
        }
    }

    impl Drop for Mixer {
        fn drop(&mut self) {
            now_is(Is::Off);
            GROUPS.iter().for_each(|g| g.store(0, Relaxed));
            WANTED.store(false, Relaxed);
        }
    }

    /// An engine with this pattern of cylinders (strength of each) at an engine speed (rpm) by the time (s), four strokes.
    /// Returns the engine and the exhaust. `hard`: part of the short, high sound of each combustion. `loud`: level by the
    /// time.
    pub(in crate::haptics) fn sounds(cylinders: &[f32], seconds: f32, hard: f32, rpm: impl Fn(f32) -> f32, loud: impl Fn(f32) -> f32) -> [Vec<f32>; 2] {
        let (mut dice, mut turn, mut n, mut ago, mut strong) = (Dice(77), 0.0f32, 0, 1.0f32, 0.0f32);
        let (mut engine, mut exhaust) = (Vec::new(), Vec::new());
        for i in 0..(seconds * RATE) as usize {
            let t = i as f32 / RATE;
            turn += rpm(t) / 120.0 * cylinders.len() as f32 / RATE;
            ago += 1.0 / RATE;
            if turn >= 1.0 {
                (turn, n, ago) = (turn - 1.0, (n + 1) % cylinders.len(), 0.0);
                strong = cylinders[n] * (0.92 + 0.16 * dice.roll());
            }
            let hiss = 2.0 * dice.roll() - 1.0;
            let thump = strong * (TURN * 95.0 * ago).sin() * (-ago / 0.009).exp();
            let crack = strong * hiss * (-ago / 0.0035).exp();
            exhaust.push(loud(t) * (0.55 * thump + hard * crack + 0.02 * hiss));
            engine.push(loud(t) * (0.15 * (TURN * 310.0 * t).sin() * strong + 0.05 * hiss));
        }
        [engine, exhaust]
    }

    /// What a hand would feel of this engine at 20 dB above the threshold (level at the actuators), from its start on.
    fn felt(engine: &[Vec<f32>; 2]) -> Vec<f32> {
        let mut mixer = Mixer::new(&[1, 1]);
        mixer.has(&[0, 1]);
        let mut motor = Motor::new();
        motor.hears(RING.got(), true);
        let (mut all, mut at) = (Vec::new(), RING.got());
        for i in 0..engine[0].len() / FRAME {
            (0..2).for_each(|n| mixer.plays(n, 0, &engine[n][i * FRAME..][..FRAME]));
            mixer.done();
            while at + 480 <= RING.got() {
                motor.hears(at, true);
                all.extend((0..480).map(|_| 10.0 * motor.next()));
                at += 480;
            }
        }
        all
    }

    fn mean(of: &[f32]) -> f32 {
        of.iter().sum::<f32>() / of.len() as f32
    }

    const V8: [f32; 8] = [1.0, 0.7, 0.9, 0.6, 1.0, 0.75, 0.55, 0.9];
    const FOUR: [f32; 4] = [1.0, 0.93, 0.97, 0.9];
    const TWIN: [f32; 2] = [1.0, 0.6];

    #[test]
    fn the_groups_are_those_of_the_vehicle() {
        const LONG: usize = 0x190;
        let _one = super::super::tests::one();
        let now = || GROUPS.each_ref().map(|g| g.load(Relaxed));
        let mut t = Title::new();
        let (players, others) = (t.lump(0x100), t.lump(0x100));
        of(t.base(), players, 1000);
        assert_eq!(now(), [0; 4], "there are no such sounds");
        let (pool, all, words) = (t.lump(0x40), t.lump(4 * LONG), t.lump(16));
        (t.at(ENGINES, pool), t.put(pool, all), t.put(pool + 8, [LONG as u32, 4]), t.put(pool + 0x28, words), t.put(pool + 0x30, 0x8000_0000u32));
        // An entry of the title's list of groups, which leads to a group at this address.
        let entry = |t: &mut Title, group: usize| { let one = t.lump(0x28); t.put(one, group); one };
        // The first entry is not in use; the second one belongs to another vehicle; the third one to that of the player.
        for (i, (whose, used, many)) in [(players, false, 1u32), (others, true, 1), (players, true, 2)].into_iter().enumerate() {
            let (one, owner, engines) = (all + i * LONG, t.lump(0x100), [t.lump(0x200), t.lump(0x200)]);
            (t.put(words + 4 * i, if used { 0x8000_0003u32 } else { 3 }), t.put(one, t.base() + OF_AN_ENGINE), t.put(one + WHOSE, owner), t.put(owner + VEHICLE, whose));
            (t.put(one + EACH, engines), t.put(one + super::COUNT, many));
            for (k, at) in APART.into_iter().enumerate() {
                let to = entry(&mut t, 0x1000 * (i + 1) + 0x100 * k);
                t.put(engines[0] + at, to);
            }
            let to = entry(&mut t, 0x1000 * (i + 1) + 0x800);
            t.put(engines[1] + AS_ONE, to);
        }
        // Searched for again only after a while, but at once for another vehicle.
        of(t.base(), players, 1100);
        assert_eq!(now(), [0; 4]);
        t.at(ENGINES, 0usize);
        of(t.base(), players, 1260);
        t.at(ENGINES, pool);
        of(t.base(), players, 1600);
        assert_eq!(now(), [0; 4], "the interval has doubled");
        of(t.base(), players, 1780);
        assert_eq!(now(), [0x3000, 0x3100, 0x3800, 0], "two groups of the first engine, and one of the second");
        of(t.base(), others, 1790);
        assert_eq!(now(), [0x2000, 0x2100, 0, 0]);
        of(t.base(), 0, 1800);
        assert_eq!(now(), [0; 4]);
        of(t.base(), players, 1810);
        assert_eq!(now(), [0x3000, 0x3100, 0x3800, 0]);
        // The engine is switched off: the title has taken its groups back. Then another object is in that place.
        let engines = peek::<[usize; 2]>(all + 2 * LONG + EACH).unwrap();
        (t.put(engines[0] + APART[0], 0usize), t.put(engines[1] + AS_ONE, 0usize));
        of(t.base(), players, 1820);
        assert_eq!(now(), [0, 0x3100, 0, 0]);
        t.put(all + 2 * LONG, t.base() + OF_AN_ENGINE + 8);
        of(t.base(), players, 1830);
        assert_eq!(now(), [0; 4]);
    }

    #[test]
    fn only_its_own_groups_are_heard() {
        // The groups 0 and 1 of one vehicle, 2 of another one, and 3 with four channels.
        let mut mixer = Mixer::new(&[1, 1, 1, 4]);
        WANTED.store(true, Relaxed);
        let frame = |mixer: &mut Mixer, on: bool| {
            let from = RING.got() / 4;
            if on {
                [(0, 0, 0.1), (1, 0, 0.02), (2, 0, 5.0), (3, 0, 0.3), (3, 1, 0.04), (3, 2, 7.0), (3, 3, 9.0)].into_iter().for_each(|(g, c, x)| {
                    mixer.plays(g, c, &std::array::from_fn::<f32, FRAME, _>(|i| x * (1.0 + 0.1 * (0.02 * (i as f32 + from as f32)).sin())))
                });
            }
            mixer.done();
            (0..PART as u64).map(|i| sample(from + i)).sum::<f32>() / PART as f32
        };
        let is = |x: f32, to: f32| assert!((x - to).abs() < 0.11 * to + 1e-6, "{x} {to}");
        mixer.has(&[0, 1]);
        is(frame(&mut mixer, true), 0.12);
        // Not mixed in this frame: the buffers are those of the previous one.
        is(frame(&mut mixer, false), 0.0);
        is(frame(&mut mixer, true), 0.12);
        mixer.has(&[3]);
        is(frame(&mut mixer, true), 0.34);
        mixer.has(&[]);
        is(frame(&mut mixer, true), 0.0);
        // Addresses that are not those of a group of the mixer are ignored.
        [mixer.group(1) + 8, mixer.group(COUNT), mixer.group(0) - GROUP, 1].iter().zip(&GROUPS).for_each(|(at, to)| to.store(*at, Relaxed));
        is(frame(&mut mixer, true), 0.0);
        // Nothing is stored while it is not needed.
        mixer.has(&[0]);
        WANTED.store(false, Relaxed);
        is(frame(&mut mixer, true), 0.0);
    }

    /// The compensation results in the same strength at each frequency.
    #[test]
    fn each_frequency_is_as_strong() {
        for hz in [40.0f32, 45.0, 57.0, 80.0, 110.0, 150.0] {
            let mut feels = Feels::new();
            let wave: Vec<f32> = (0..24_000).map(|i| 10.0 * feels.step(f64::from((TURN * hz * i as f32 / HERE as f32).sin()))[0] as f32).collect();
            let wave: Vec<f32> = wave.windows(2).flat_map(|w| (0..4).map(|k| w[0] + (w[1] - w[0]) * 0.25 * k as f32)).collect();
            let is = mean(&levels(&wave, 100)[800..1600]);
            assert!((is - 20.0).abs() < 1.8, "{hz} Hz: {is}");
        }
    }

    #[test]
    fn any_engine_has_the_intended_strength() {
        let mut fits = true;
        for (name, cylinders, hard) in [("V8", &V8[..], 0.8), ("four cylinders", &FOUR, 0.4), ("two cylinders", &TWIN, 0.8)] {
            for (rpm, loud) in [(1500.0, 0.05), (3000.0, 0.3), (5500.0, 1.2)] {
                let all = felt(&sounds(cylinders, 2.0, hard, |_| rpm, |_| loud));
                let level = levels(&all[48_000..], 100);
                let (is, most) = (mean(&level[100..800]), levels(&all[48_000..], 3)[100..800].iter().copied().fold(f32::MIN, f32::max));
                println!("{name} at {rpm} rpm, level {loud}: {is:.1} dB, {most:.1} at most");
                fits &= (15.5..21.0).contains(&is) && (21.0..28.0).contains(&most);
            }
        }
        assert!(fits);
    }

    /// The level of the title's sound rises with the revs, and an engine bangs as it runs down. The strength stays within
    /// its range, and what is short remains.
    #[test]
    fn fast_changes_remain_within_a_range() {
        let bang = |t: f32| if (1.60..1.62).contains(&t) { 6.0 } else { 1.0 };
        let loud = |t: f32| match t { ..1.0 => 0.1, 1.0..1.3 => 0.1 * (30.0f32.ln() * (t - 1.0) / 0.45).exp(), _ => (0.9 * (-(t - 1.3) / 0.2).exp()).max(0.1) } * bang(t);
        let all = felt(&sounds(&FOUR, 2.6, 0.5, |t| if t < 1.0 { 1000.0 } else { 3000.0 }, loud));
        let level = levels(&all, 20);
        let of = |from: usize, to: usize| level[from..to].iter().copied().fold([f32::MAX, f32::MIN], |[a, b], x| [a.min(x), b.max(x)]);
        let [idle, up, down, bang] = [of(500, 990), of(1000, 1350), of(1400, 1590), of(1600, 1640)];
        println!("at idle {idle:.1?}, as it revs up {up:.1?}, as it runs down {down:.1?}, a bang {bang:.1?} dB");
        assert!(up[1] < 26.0 && down[0] > 10.0 && bang[1] > down[1] + 3.0 && bang[1] < 28.0);
        // Without a sound there is no engine, and the gain does not rise.
        let mut quiet = Motor::new();
        (0..12_000).for_each(|_| _ = quiet.step(0.0005));
        assert!(!quiet.there() && quiet.gain <= 1.0);
        (0..1200).for_each(|i| _ = quiet.step(0.1 * f64::from((0.05 * i as f32).sin())));
        assert!(quiet.there());
        (0..3600).for_each(|_| _ = quiet.step(0.0));
        assert!(!quiet.there());
    }
}
