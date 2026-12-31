//! Haptics for the player's footsteps. The title provides haptics for a jump and a landing, but none for a step.
//! steps.rs detects each footfall in the script and queues it here, where it becomes one soft pulse in the hand of the
//! same side: about one period, never a continuous tone, with random variation from step to step. In snow the pulse is
//! softer and accompanied by crunching (crunch.rs). In the feel "clear" the steps are generated per ground material
//! instead (tread.rs).

use std::f32::consts::{PI, TAU};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::*};

use super::crunch::Crunch;
use super::tread::Tread;
use super::wet::{Way, Wet};

/// Samples per second.
const RATE: f32 = 48_000.0;

/// Gait of the player.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Gait {
    Sneak,
    Walk,
    Jog,
    Sprint,
}
use Gait::*;

/// Ground under a foot, grouped by its haptic properties (determined in ground.rs, implemented in tread.rs).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub(crate) enum Ground {
    /// All hard, solid surfaces: tarmac, concrete, tiles, brick.
    #[default]
    Stone,
    Wood,
    /// Thin metal and glass, which resonate.
    Metal,
    /// Grass, leaves, bushes.
    Grass,
    /// Earth and clay, compacted or dry.
    Earth,
    Sand,
    Gravel,
    Mud,
    /// Carpets, cushions, cloth.
    Cloth,
    Ice,
}
use Ground::*;
const GROUNDS: [Ground; 10] = [Stone, Wood, Metal, Grass, Earth, Sand, Gravel, Mud, Cloth, Ice];

/// Whether a step is on stairs, and in which direction (steps.rs).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub(crate) enum Stair {
    #[default]
    None,
    Up,
    Down,
}

/// Nominal strength of a step per gait at 100%: peak level as a share of the actuators' range.
pub(crate) const SNEAK: f32 = 0.04;
pub(crate) const WALK: f32 = 0.125;
pub(crate) const JOG: f32 = 0.20;
pub(crate) const SPRINT: f32 = 0.30;

/// Pulse of a step: frequency (Hz), duration and rise time (s); and the second pulse of the same foot, the ball after
/// the heel: level relative to the first, and delay (s).
struct Feel {
    hz: f32,
    long: f32,
    edge: f32,
    ball: f32,
    later: f32,
}

const fn feel(gait: Gait) -> Feel {
    match gait {
        Sneak => Feel { hz: 48.0, long: 0.090, edge: 0.0050, ball: 0.60, later: 0.090 },
        Walk => Feel { hz: 51.0, long: 0.085, edge: 0.0045, ball: 0.45, later: 0.078 },
        Jog => Feel { hz: 57.0, long: 0.078, edge: 0.0038, ball: 0.0, later: 0.0 },
        Sprint => Feel { hz: 64.0, long: 0.070, edge: 0.0030, ball: 0.0, later: 0.0 },
    }
}

/// Decrease of the frequency over the pulse, as a share: a falling frequency corresponds to yielding material, a
/// constant one to a motor.
const GIVES: f32 = 0.22;
/// Random variation of frequency, duration and level per step.
const UNLIKE: f32 = 0.10;
/// Share of the level that the other hand receives, minimum and maximum.
const ACROSS: [f32; 2] = [0.15, 0.25];
/// In deep snow, relative to hard ground: level of the pulse, its rise time, and its frequency.
const SOFTER: f32 = 0.60;
const ROUNDER: f32 = 1.70;
const LOWER: f32 = 0.92;

/// Level of a splash relative to the pulse of the same step; the same in the feel "clear" for the wettest snow; and the
/// share of the ground that trodden snow covers.
const WATER: f32 = 0.8;
const SLUSHES: f32 = 0.40;
const FIRM: f32 = 0.55;

/// One footfall.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Step {
    pub right: bool,
    pub gait: Gait,
    /// Peak level at 100%, 0 to 1.
    pub hard: f32,
    /// Time until the contact (s, up to 0.1), as predicted by the script.
    pub after: f32,
    /// Into water (ground.rs).
    pub wet: bool,
    pub on: Ground,
    pub stair: Stair,
    /// Depth of the snow (snow.rs): 0 none, 2/3 the usual depth (10 cm), 1 above the ankles; and whether it has been
    /// trodden by feet or wheels.
    pub deep: f32,
    pub trodden: bool,
}
/// Depth from which the snow covers the ground completely.
pub(super) const USUAL: f32 = 0.66;

/// Queue from the script to the audio thread. Each step is packed into one number, 0 is empty; a late reader or writer
/// therefore never sees an incomplete entry.
static QUEUE: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
static PUT: AtomicUsize = AtomicUsize::new(0);

/// From the script. Dropped if the queue is full.
pub(crate) fn step(step: Step) {
    let after = (step.after.clamp(0.0, 0.1) * RATE) as u64;
    let snow = (step.stair as u64) << 30 | u64::from(step.trodden) << 29 | ((step.deep.clamp(0.0, 1.0) * 15.0).round() as u64) << 4;
    let is = u64::from(step.hard.clamp(0.0, 1.0).to_bits()) << 32 | snow | (step.on as u64) << 25 | u64::from(step.wet) << 24 | after << 8 | (step.gait as u64) << 2 | u64::from(step.right) << 1 | 1;
    let at = PUT.load(Relaxed);
    if QUEUE[at % QUEUE.len()].compare_exchange(0, is, Release, Relaxed).is_ok() {
        PUT.store(at.wrapping_add(1), Relaxed);
    }
}

fn read(is: u64) -> Step {
    let gait = [Sneak, Walk, Jog, Sprint][(is >> 2 & 3) as usize];
    let on = GROUNDS.get((is >> 25 & 15) as usize).copied().unwrap_or_default();
    let stair = [Stair::None, Stair::Up, Stair::Down, Stair::None][(is >> 30 & 3) as usize];
    Step { right: is & 2 != 0, gait, hard: f32::from_bits((is >> 32) as u32), after: (is >> 8 & 0xFFFF) as f32 / RATE, wet: is >> 24 & 1 != 0, on, stair, deep: (is >> 4 & 15) as f32 / 15.0, trodden: is >> 29 & 1 != 0 }
}

/// A leg that moves forward through water.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Wade {
    pub right: bool,
    /// Share of the player's body in the water, 0 to 1.
    pub deep: f32,
    /// Speed of the player (m/s).
    pub pace: f32,
    /// Time until the leg begins to move (s, up to 0.1).
    pub after: f32,
}
/// Share of the body in the water from which on a leg pushes the water aside. Below that, the foot comes down through the
/// surface with each step ([`Step::wet`]).
pub(crate) const WADES: f32 = 0.15;

/// The last one of each leg that has not been played yet, packed into one number; 0: none.
static WADED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// From the script.
pub(crate) fn wades(is: Wade) {
    let part = |x: f32, most: f32, by: f32| (x.clamp(0.0, most) * by) as u64;
    WADED[usize::from(is.right)].store(1 | part(is.after, 0.1, RATE) << 8 | part(is.deep, 1.0, 255.0) << 24 | part(is.pace, 20.0, 100.0) << 32, Release);
}

fn waded(right: bool) -> Option<Wade> {
    let of = &WADED[usize::from(right)];
    let is = Some(of.load(Relaxed)).filter(|is| *is != 0).map(|_| of.swap(0, Acquire))?;
    Some(Wade { right, deep: (is >> 24 & 0xFF) as f32 / 255.0, pace: (is >> 32) as f32 / 100.0, after: (is >> 8 & 0xFFFF) as f32 / RATE })
}

/// One active pulse.
#[derive(Clone, Copy)]
struct Push {
    /// Position (samples; negative: not started yet), duration and rise time.
    at: i32,
    long: f32,
    edge: f32,
    /// Frequency (periods per sample), and gain for each hand.
    pace: f32,
    sides: [f32; 2],
}

/// The pulse at sample `t` without its gain, starting and ending at zero.
fn wave(t: f32, long: f32, edge: f32, pace: f32) -> f32 {
    let x = t / long;
    if !(0.0..1.0).contains(&x) {
        return 0.0;
    }
    let up = if t < edge { 0.5 - 0.5 * (PI * t / edge).cos() } else { 1.0 };
    let down = 0.5 + 0.5 * (PI * x).cos();
    // Integral of the decreasing frequency up to this point.
    let turn = pace * t * (1.0 + GIVES * (1.0 - x));
    // Little remains after one period.
    up * down.powi(8) * (TAU * turn).sin()
}

/// Maximum number of simultaneous pulses: heel and ball of both feet, plus reserve.
const MOST: usize = 6;

/// All active steps, on the audio thread.
pub(super) struct Feet {
    pushes: [Option<Push>; MOST],
    next: usize,
    dice: u32,
    crunch: Crunch,
    /// Splashes. They also occur in puddles without snow.
    water: Crunch,
    /// The steps of the feel "clear", by ground; and whether that feel is selected (soft.rs).
    tread: Tread,
    /// The title's own sounds of water around the feet and the legs, for the same feel.
    pub wet: Wet,
    /// Its highest level in the last block.
    flows: f32,
    pub anew: bool,
    /// Wetness of the snow, 0 to 1.
    pub slush: f32,
    /// Strengths in addition to `gain`: of each gait on level ground, in the order of `Gait`; of any gait in deep snow;
    /// in puddles and deeper water; and on stairs, which are only distinguished with the feel "clear". All are
    /// independent: a gait that is off has no effect on the others.
    pub gaits: [f32; 4],
    pub in_snow: f32,
    pub in_water: f32,
    pub stairs: f32,
}

impl Feet {
    pub(super) fn new() -> Self {
        let mut feet = Self::quiet();
        // Discards steps that were queued while no output was active.
        while feet.next().is_some() {}
        let _ = [false, true].map(waded);
        feet
    }

    fn quiet() -> Self {
        Self { pushes: [None; MOST], next: 0, dice: 0x9E37_79B9, crunch: Crunch::new(0x9E37_79B9_7F4A_7C15), water: Crunch::new(0xD1B5_4A32_D192_ED03), tread: Tread::new(0x94D0_49BB_1331_11EB), wet: Wet::new(), flows: 0.0, anew: false, slush: 0.0, gaits: [1.0; 4], in_snow: 1.0, in_water: 1.0, stairs: 1.0 }
    }

    /// Takes the next entry of the queue, in the order in which the script added them.
    fn next(&mut self) -> Option<Step> {
        // Another instance may have taken entries before (the controller was unplugged): continues at the script's
        // position.
        let is = (0..QUEUE.len()).find_map(|i| {
            let at = (self.next + i) % QUEUE.len();
            let is = if QUEUE[at].load(Relaxed) != 0 { QUEUE[at].swap(0, Acquire) } else { 0 };
            (is != 0).then_some((at, is))
        });
        is.map(|(at, is)| {
            self.next = (at + 1) % QUEUE.len();
            read(is)
        })
    }

    /// Random number from -1 to 1.
    fn die(&mut self) -> f32 {
        self.dice ^= self.dice << 13;
        self.dice ^= self.dice >> 17;
        self.dice ^= self.dice << 5;
        (self.dice >> 8) as f32 / 8_388_608.0 - 1.0
    }

    /// `snow`: coverage of the ground under the foot, 0 to 1.
    fn begin(&mut self, step: Step, snow: f32, crunches: f32) {
        if crunches > 0.0 && !step.wet {
            if self.anew { self.crunch.breaks(&step, self.slush) } else { self.crunch.begin(&step, snow) }
        }
        let feel = feel(step.gait);
        let snow = if snow > 0.0 { snow.min(1.0) } else { 0.0 };
        // The strength for water, or that for snow as far as it covers the ground, otherwise that of the gait.
        let gait = self.gaits[step.gait as usize];
        let strength = if step.wet { self.in_water } else { gait + (self.in_snow - gait) * snow };
        if self.anew {
            if step.wet {
                self.wet.meets(Way::Step, step.right, (step.after * RATE) as u64);
                self.tread.into_water(&step, strength, !self.wet.found(Way::Step));
            } else if snow > 0.0 && self.slush > 0.0 {
                self.tread.splash(&step, step.hard * strength * SLUSHES * self.slush);
            }
            let on_stairs = step.stair != Stair::None;
            let strength = if on_stairs { self.stairs } else { strength };
            // Trodden snow is compact: the ground remains partly perceptible.
            return if on_stairs || !step.wet { self.tread.begin(&step, step.hard * strength, if step.trodden { FIRM * snow } else { snow }) };
        }
        if step.wet && strength > 0.0 {
            self.water.splash(&step, strength);
        }
        // Water yields like snow.
        let snow = if step.wet { 1.0 } else { snow };
        let less = |deep: f32| 1.0 + (deep - 1.0) * snow;
        let feel = Feel { hz: feel.hz * less(LOWER), edge: feel.edge * less(ROUNDER), ..feel };
        let step = Step { hard: step.hard * less(SOFTER) * strength, ..step };
        if step.hard <= 0.0 {
            return;
        }
        self.push(step, step.after, step.hard, &feel, 1.0);
        if feel.ball > 0.0 {
            let later = step.after + feel.later * (1.0 + UNLIKE * self.die());
            // The ball of the foot is softer and lower in frequency than the heel.
            self.push(step, later, step.hard * feel.ball, &feel, 0.9);
        }
    }

    fn push(&mut self, step: Step, after: f32, hard: f32, feel: &Feel, lower: f32) {
        let [pitch, length, strength, across] = [0; 4].map(|_| self.die());
        let long = feel.long * RATE * (1.0 + UNLIKE * length);
        let (edge, pace) = (feel.edge * RATE, feel.hz * lower / RATE * (1.0 + UNLIKE * pitch));
        // The peak is determined once per pulse, so that the requested level is reached regardless of the shape.
        let top = (1..64).fold(0.0f32, |top, i| top.max(wave(long * i as f32 / 192.0, long, edge, pace).abs()));
        let hard = hard * (1.0 + UNLIKE * strength) / top.max(0.1);
        let over = hard * (ACROSS[0] + (ACROSS[1] - ACROSS[0]) * (0.5 + 0.5 * across));
        let sides = if step.right { [over, hard] } else { [hard, over] };
        let push = Push { at: -((after * RATE) as i32), long, edge, pace, sides };
        // Dropped if six pulses are active; no active pulse is cut off.
        if let Some(to) = self.pushes.iter_mut().find(|p| p.is_none()) {
            *to = Some(push);
        }
    }

    /// Highest level of what is active or starts within `frames` samples, with the same two gains as in `add`
    /// (order.rs).
    pub(super) fn soon(&self, frames: i32, gain: f32, crunches: f32) -> f32 {
        let near = self.pushes.iter().flatten().filter(|p| p.at > -frames && (p.at as f32) < 0.3 * p.long);
        (near.fold(self.tread.soon(frames), |l, p| l.max(p.sides[0]).max(p.sides[1])) * gain).max(self.crunch.soon(frames) * crunches).max(self.flows)
    }

    /// Adds the steps to `block` with the overall gain `gain`, and the crunching of snow with the gain `crunches`. The
    /// two are independent. Without steps the block is not modified.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], gain: f32, crunches: f32) {
        while let Some(step) = self.next() {
            self.begin(step, (step.deep / USUAL).min(1.0), crunches);
        }
        // The older feels do not distinguish deeper water.
        for wade in [false, true].into_iter().filter_map(waded).filter(|_| self.anew && self.in_water > 0.0) {
            self.wet.meets(Way::Wade, wade.right, (wade.after * RATE) as u64);
            if !self.wet.found(Way::Wade) {
                self.tread.wades(&wade, self.in_water);
            }
        }
        self.crunch.add(block, crunches);
        self.water.add(block, gain * WATER);
        self.tread.add(block, gain);
        self.flows = self.wet.add(block, gain / crate::settings::FOOTSTEPS_ARE);
        for slot in &mut self.pushes {
            let Some(push) = slot else { continue };
            let from = push.at;
            push.at += block.len() as i32;
            for (i, frame) in (from..).zip(block.iter_mut()).skip(usize::try_from(-from).unwrap_or(0)) {
                if i as f32 >= push.long {
                    break;
                }
                let x = wave(i as f32, push.long, push.edge, push.pace) * gain;
                *frame = [frame[0] + x * push.sides[0], frame[1] + x * push.sides[1]];
            }
            if push.at as f32 >= push.long {
                *slot = None;
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    /// Serializes the tests that use the queue.
    pub(crate) fn one() -> MutexGuard<'static, ()> {
        static ONE: Mutex<()> = Mutex::new(());
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        taken();
        one
    }

    /// All entries of the queue.
    pub(crate) fn taken() -> Vec<Step> {
        let mut feet = Feet::quiet();
        // Starts at the oldest entry.
        feet.next = PUT.load(Relaxed) % QUEUE.len();
        std::iter::from_fn(|| feet.next()).collect()
    }

    /// Output over `seconds` for steps at the given times, in blocks of the sizes that a sound card requests.
    fn made(seconds: f32, steps: &[(f32, Step)]) -> Vec<[f32; 2]> {
        made_in([1.0, 0.0, 0.0], seconds, steps)
    }

    /// The same with explicit gain, snow coverage and gain of the crunching.
    pub(crate) fn made_in([gain, snow, crunches]: [f32; 3], seconds: f32, steps: &[(f32, Step)]) -> Vec<[f32; 2]> {
        let mut feet = Feet::quiet();
        let mut all = vec![[0.0; 2]; (seconds * RATE) as usize];
        let (mut at, mut next) = (0, 0);
        for n in [480, 441, 1056, 7].into_iter().cycle() {
            let end = all.len().min(at + n);
            // Queued as by the script: in the block before the contact.
            while let Some((when, one)) = steps.get(next).filter(|s| (s.0 * RATE) as usize <= end) {
                feet.begin(Step { after: (when - at as f32 / RATE).max(0.0), ..*one }, snow, crunches);
                next += 1;
            }
            for frame in &mut all[at..end] {
                *frame = [0.0; 2];
            }
            feet.add(&mut all[at..end], gain, crunches);
            at = end;
            if at == all.len() {
                return all;
            }
        }
        unreachable!()
    }

    pub(crate) fn top(of: &[[f32; 2]], side: usize) -> f32 {
        of.iter().fold(0.0, |t, f| t.max(f[side].abs()))
    }

    /// Share of the energy above `hz`, by a Fourier sum over the whole signal (short sounds only).
    pub(crate) fn above(of: &[f32], hz: f32) -> f32 {
        // Every 12th sample (4 kHz) is sufficient.
        let of: Vec<f32> = of.chunks(12).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
        let n = 4096;
        let power = |k: usize| {
            let (re, im) = of.iter().enumerate().fold((0.0f64, 0.0f64), |(re, im), (i, &x)| {
                let a = std::f64::consts::TAU * (k * i % n) as f64 / n as f64;
                (re + f64::from(x) * a.cos(), im - f64::from(x) * a.sin())
            });
            re * re + im * im
        };
        let all: Vec<f64> = (0..n / 2).map(power).collect();
        let from = (hz * n as f32 / 4000.0) as usize;
        (all[from..].iter().sum::<f64>() / all.iter().sum::<f64>()) as f32
    }

    const ALL: [(Gait, f32); 4] = [(Sneak, SNEAK), (Walk, WALK), (Jog, JOG), (Sprint, SPRINT)];

    #[test]
    fn a_step_is_one_soft_push() {
        for (gait, hard) in ALL {
            for right in [false, true] {
                let step = Step { right, gait, hard, after: 0.0, wet: false, on: Stone, stair: Stair::None, deep: 0.0, trodden: false };
                let all = made(0.3, &[(0.01, step)]);
                let (own, other) = (usize::from(right), usize::from(!right));
                let (loud, faint) = (top(&all, own), top(&all, other));
                assert!((hard * 0.89..hard * 1.11).contains(&loud), "{gait:?}: {loud}");
                assert!((0.14..0.26).contains(&(faint / loud)), "{gait:?}: {faint} in the other");
                let mono: Vec<f32> = all.iter().map(|f| f[own]).collect();
                let high = above(&mono, 200.0);
                assert!(high < 0.03, "{gait:?}: {high} above 200 Hz");
                // Rise time: from 10% to 90% of the first peak.
                let first = |x: f32| mono.iter().position(|m| m.abs() >= loud * x).unwrap() as f32 / 48.0;
                let edge = first(0.9) - first(0.1);
                assert!((1.5..5.0).contains(&edge), "{gait:?}: up in {edge} ms");
                // Duration above 2% of the peak, heel and ball together.
                let end = mono.iter().rposition(|m| m.abs() > loud * 0.02).unwrap() as f32 / 48.0 - 10.0;
                let most = if feel(gait).ball > 0.0 { 185.0 } else { 85.0 };
                assert!((25.0..most).contains(&end), "{gait:?}: {end} ms");
                assert_eq!(*mono.last().unwrap(), 0.0);
            }
        }
    }

    #[test]
    fn no_two_steps_are_alike() {
        let mut feet = Feet::quiet();
        let mut kinds = std::collections::HashSet::new();
        for _ in 0..200 {
            let mut one = [[0.0; 2]; 4800];
            feet.begin(Step { right: false, gait: Jog, hard: JOG, after: 0.0, wet: false, on: Stone, stair: Stair::None, deep: 0.0, trodden: false }, 0.0, 0.0);
            feet.add(&mut one, 1.0, 0.0);
            let top = top(&one, 0);
            assert!((JOG * 0.89..JOG * 1.11).contains(&top), "{top}");
            kinds.insert(top.to_bits());
        }
        assert!(kinds.len() > 190, "{}", kinds.len());
        assert!(feet.pushes.iter().all(|p| p.is_none()));
    }

    /// The change from one sample to the next never exceeds that of a single soft pulse of the same level.
    #[test]
    fn steps_on_top_of_each_other_do_not_click() {
        let of = |right, gait, hard| Step { right, gait, hard, after: 0.0, wet: false, on: Stone, stair: Stair::None, deep: 0.0, trodden: false };
        let steps: Vec<_> = (0..40).map(|i| (0.05 + i as f32 * 0.021, of(i % 2 == 1, ALL[i % 4].0, SPRINT))).collect();
        let all = made(1.2, &steps);
        let jump = all.windows(2).map(|w| (w[1][0] - w[0][0]).abs().max((w[1][1] - w[0][1]).abs())).fold(0.0, f32::max);
        // Maximum slope: about three periods of 80 Hz with a rounded edge.
        assert!(jump < 0.03, "{jump}");
        assert!(all.iter().flatten().all(|x| x.is_finite()));
        assert_eq!(all.last(), Some(&[0.0; 2]));
    }

    #[test]
    fn they_come_through_the_queue_in_order_and_when_they_are_due() {
        let _one = one();
        let sent: Vec<_> = (0..11).map(|i| Step { right: i % 2 == 1, gait: ALL[i % 4].0, hard: 0.01 * i as f32 + 0.05, after: 0.002 * i as f32, wet: i % 3 == 0, on: GROUNDS[i % 10], stair: [Stair::None, Stair::Up, Stair::Down][i % 3], deep: i as f32 / 15.0, trodden: i % 5 == 0 }).collect();
        sent.iter().for_each(|&s| step(s));
        let got = taken();
        assert_eq!(got.len(), QUEUE.len(), "no room for more");
        for (got, sent) in got.iter().zip(&sent) {
            assert!((got.right, got.gait, got.hard, got.wet, got.on, got.deep, got.trodden) == (sent.right, sent.gait, sent.hard, sent.wet, sent.on, sent.deep, sent.trodden) && (got.after - sent.after).abs() < 1e-4, "{got:?} {sent:?}");
        }
        // A new instance does not play old entries, but plays a new one after 10 ms.
        step(sent[1]);
        let mut feet = Feet::new();
        let mut block = [[0.0; 2]; 960];
        feet.add(&mut block, 1.0, 0.0);
        assert_eq!(block, [[0.0; 2]; 960]);
        step(Step { right: true, gait: Sprint, hard: SPRINT, after: 0.01, wet: false, on: Stone, stair: Stair::None, deep: 0.0, trodden: false });
        feet.add(&mut block, 0.1, 0.0);
        assert!(block[..480] == [[0.0; 2]; 480] && top(&block, 1) > 0.02, "in time and a tenth as strong");
        assert!(taken().is_empty());
    }

    /// Without steps nothing is added to the block, not even a zero.
    #[test]
    fn standing_costs_nothing() {
        let _one = one();
        let mut feet = Feet::new();
        let mut block = [[-0.0f32; 2]; 480];
        feet.add(&mut block, 1.0, 0.0);
        assert!(block.iter().flatten().all(|x| x.is_sign_negative()));
    }

    /// While the title's mixer has not produced any output yet, a step still reaches the output with its nominal
    /// strength.
    #[test]
    fn it_is_felt_where_the_game_is_silent() {
        use super::super::{LOUDER, shape::{Feed, Ring, Set, Shape}};
        static SILENT: Ring = Ring::new();
        for (gait, hard) in ALL {
            let (mut feed, mut shape, mut feet) = (Feed::new(), Shape::new(), Feet::quiet());
            let mut out = Vec::new();
            for n in 0..30 {
                let mut block = [[0.0; 2]; 480];
                feed.take(&SILENT, &mut block);
                if n == 3 {
                    feet.begin(Step { right: true, gait, hard, after: 0.0, wet: false, on: Stone, stair: Stair::None, deep: 0.0, trodden: false }, 0.0, 0.0);
                }
                feet.add(&mut block, 1.0 / LOUDER, 0.0);
                shape.step(&mut block, [0.0; 2], Set { gain: LOUDER, rumble: 1.0 });
                out.extend(block);
            }
            let is = top(&out, 1);
            assert!((hard * 0.85..hard * 1.13).contains(&is), "{gait:?}: {is}");
            assert!(out[..1440].iter().chain(&out[14_000..]).flatten().all(|x| *x == 0.0));
        }
    }

    /// In snow, the strength for snow replaces that of the gait, also if the gait is off.
    #[test]
    fn any_step_in_snow_goes_by_the_one_strength_there() {
        let loud = |gaits: [f32; 4], in_snow: f32, snow: f32, gait: Gait| {
            let mut feet = Feet { gaits, in_snow, in_water: in_snow, ..Feet::quiet() };
            let mut out = vec![[0.0f32; 2]; 24_000];
            // Pulse only; the crunching uses the same strength (settings.rs).
            feet.begin(Step { right: true, gait, hard: 0.3, after: 0.0, wet: false, on: Stone, stair: Stair::None, deep: 0.0, trodden: false }, snow, 0.0);
            feet.add(&mut out, 1.0, 0.0);
            out.iter().fold(0.0f32, |l, f| l.max(f[0].abs()).max(f[1].abs()))
        };
        for gait in [Gait::Walk, Gait::Jog, Gait::Sprint] {
            let [plain, deep] = [0.0, 1.0].map(|snow| loud([1.0; 4], 1.0, snow, gait));
            // The strength for snow has no effect without snow; in snow, the strength of the gait has none.
            assert_eq!(loud([1.0; 4], 0.5, 0.0, gait), plain);
            assert!((loud([1.0; 4], 0.5, 1.0, gait) / deep - 0.5).abs() < 0.03);
            assert!((loud([2.0; 4], 1.0, 1.0, gait) / deep - 1.0).abs() < 0.03);
            // Each of the two can be off without an effect on the other one.
            assert_eq!((loud([0.0; 4], 1.0, 1.0, gait), loud([0.0; 4], 1.0, 0.0, gait)), (deep, 0.0));
            assert_eq!((loud([1.0; 4], 0.0, 1.0, gait), loud([1.0; 4], 0.0, 0.0, gait)), (0.0, plain));
        }
    }

    /// Peak level of a step with these strengths: of the gaits, for snow and puddles, for stairs; and with the feel
    /// "clear" or an older one.
    fn peak(anew: bool, [gait, in_snow, stairs]: [f32; 3], step: Step) -> f32 {
        let mut feet = Feet { anew, gaits: [gait; 4], in_snow, in_water: in_snow, stairs, ..Feet::quiet() };
        let mut out = vec![[0.0f32; 2]; 24_000];
        feet.begin(step, 0.0, 0.0);
        feet.add(&mut out, 1.0, 0.0);
        out.iter().fold(0.0f32, |l, f| l.max(f[0].abs()).max(f[1].abs()))
    }

    /// Steps in puddles use the strength for snow and puddles, those on stairs their own; both are independent of the
    /// strengths of the gaits.
    #[test]
    fn puddles_and_stairs_are_independent_of_the_gaits() {
        let _one = one();
        let level = Step { right: true, gait: Gait::Walk, hard: WALK, after: 0.0, wet: false, on: Stone, stair: Stair::None, deep: 0.0, trodden: false };
        let (puddle, up) = (Step { wet: true, ..level }, Step { stair: Stair::Up, ..level });
        for anew in [false, true] {
            assert_eq!([peak(anew, [0.0, 1.0, 1.0], level), peak(anew, [1.0, 0.0, 0.0], puddle)], [0.0; 2]);
            let [off, on, half] = [[0.0, 1.0, 0.0], [2.0, 1.0, 2.0], [0.0, 0.5, 0.0]].map(|strengths| peak(anew, strengths, puddle));
            assert!(off > 0.02 && off == on && (0.4..0.6).contains(&(half / off)), "{anew}: {off} {on} {half}");
        }
        let [alone, with] = [[0.0, 0.0, 1.0], [2.0, 2.0, 1.0]].map(|strengths| peak(true, strengths, up));
        assert!(alone > 0.1 && alone == with, "{alone} {with}");
        assert_eq!(peak(true, [1.0, 1.0, 0.0], up), 0.0);
        // The older feels do not distinguish stairs.
        assert_eq!((peak(false, [0.0, 1.0, 1.0], up), peak(false, [1.0, 1.0, 0.0], up) > 0.0), (0.0, true));
    }

    /// At 100% each, a step in snow has about the same perceived strength as on the ground.
    #[test]
    fn in_snow_they_are_as_strong_as_elsewhere() {
        for (gait, hard) in [(Gait::Walk, WALK), (Gait::Jog, JOG), (Gait::Sprint, SPRINT)] {
            let steps: Vec<_> = (0..20).map(|n| (0.1 + 0.5 * n as f32, Step { right: true, gait, hard, after: 0.0, wet: false, on: Stone, stair: Stair::None, deep: 0.0, trodden: false })).collect();
            let felt = |snow: f32| made_in([crate::settings::FOOTSTEPS_ARE, snow, crate::settings::CRUNCH_IS], 10.2, &steps).iter().map(|f| f[1] * f[1]).sum::<f32>().sqrt();
            let by = felt(1.0) / felt(0.0);
            assert!((0.8..1.25).contains(&by), "{gait:?}: {by}");
        }
    }

    /// In the feel "clear" each type of snow has its own pattern. All have about the strength of a step on hard ground
    /// without its factor, and use the one strength for snow.
    #[test]
    fn with_the_feel_clear_each_snow_is_as_strong_as_the_ground() {
        let felt = |gait: Gait, hard: f32, [deep, slush, in_snow]: [f32; 3], trodden: bool| {
            let mut feet = Feet { anew: true, slush, in_snow, ..Feet::quiet() };
            let mut out = vec![[0.0f32; 2]; 480_000];
            out.chunks_mut(24_000).for_each(|one| {
                feet.begin(Step { right: true, gait, hard, after: 0.0, wet: false, on: Stone, stair: Stair::None, deep, trodden }, (deep / USUAL).min(1.0), in_snow);
                one.chunks_mut(480).for_each(|block| feet.add(block, crate::settings::FOOTSTEPS_ARE, crate::settings::CRUNCH_IS * in_snow));
            });
            out.iter().map(|f| f[1] * f[1]).sum::<f32>().sqrt()
        };
        for (gait, hard) in [(Walk, WALK), (Jog, JOG), (Sprint, SPRINT)] {
            let ground = felt(gait, hard, [0.0, 0.0, 1.0], false);
            // The factor for hard ground does not apply in snow; the reference is a step without it.
            let bare = Step { right: true, gait, hard, after: 0.0, wet: false, on: Stone, stair: Stair::None, deep: 0.0, trodden: false };
            let factor = super::super::tread::on_hard_ground(&bare, 0.0);
            for (deep, trodden, slush) in [(0.67, false, 0.0), (0.3, false, 0.0), (0.45, true, 0.0), (0.67, false, 1.0), (0.45, true, 1.0), (1.0, false, 0.0)] {
                let by = felt(gait, hard, [deep, slush, 1.0], trodden) * factor / ground;
                println!("{gait:?} {deep} {trodden} {slush}: {by:.2}");
                assert!((0.75..1.7).contains(&by), "{gait:?} {deep} {trodden} {slush}: {by}");
            }
            // Off in snow has an effect in snow only.
            assert_eq!(felt(gait, hard, [0.67, 1.0, 0.0], false), 0.0, "{gait:?}");
            assert!((felt(gait, hard, [0.0, 0.0, 0.0], false) / ground - 1.0).abs() < 0.01);
        }
    }

    /// In a puddle there is no crunching: low frequencies only, over within one step, and about as strong as on the
    /// ground.
    #[test]
    fn in_a_puddle_it_splashes() {
        for (gait, hard) in [(Gait::Walk, WALK), (Gait::Jog, JOG), (Gait::Sprint, SPRINT)] {
            let made = |wet: bool, snow: f32| {
                let steps: Vec<_> = (0..20).map(|n| (0.1 + 0.5 * n as f32, Step { right: true, gait, hard, after: 0.0, wet, on: Stone, stair: Stair::None, deep: 0.0, trodden: false })).collect();
                made_in([crate::settings::FOOTSTEPS_ARE, snow, crate::settings::CRUNCH_IS], 10.2, &steps)
            };
            let loud = |of: &[[f32; 2]]| of.iter().map(|f| f[1] * f[1]).sum::<f32>().sqrt();
            // Spectral centre (Hz): the higher, the closer to crunching.
            let sharp = |of: &[[f32; 2]]| of.windows(2).map(|w| (w[1][1] - w[0][1]).powi(2)).sum::<f32>().sqrt() / loud(of) * RATE / TAU;
            let (plain, crunches, splashes) = (made(false, 0.0), made(false, 1.0), made(true, 1.0));
            let by = loud(&splashes) / loud(&plain);
            assert!((0.8..1.3).contains(&by), "{gait:?}: {by}");
            assert!(sharp(&splashes) < 85.0 && sharp(&splashes) < 0.75 * sharp(&crunches), "{gait:?}: {} Hz, {} Hz", sharp(&splashes), sharp(&crunches));
            // Without snow, after rain, the result is the same, regardless of the strength for snow.
            let rained = made(true, 0.0);
            assert!((loud(&rained) / loud(&splashes) - 1.0).abs() < 0.01, "{gait:?}");
            assert!(splashes.chunks(24_000).take(20).all(|c| c[4_800 + 17_000..].iter().all(|f| f[1].abs() < 1e-4)), "{gait:?}: it ends");
        }
    }

    #[test]
    fn snow_gives_way_and_crunches() {
        for (gait, hard) in ALL {
            let steps: Vec<_> = (0..8).map(|i| (0.02 + i as f32 * 0.4, Step { right: i % 2 == 1, gait, hard, after: 0.0, wet: false, on: Stone, stair: Stair::None, deep: 0.0, trodden: false })).collect();
            let of = |gain, snow, crunches| made_in([gain, snow, crunches], 3.4, &steps);
            let [ground, push, crunch, both] = [of(1.0, 0.0, 1.0), of(1.0, 1.0, 0.0), of(0.0, 1.0, 1.0), of(1.0, 1.0, 1.0)];
            assert!(ground == made(3.4, &steps) && of(0.0, 0.0, 1.0).as_flattened().iter().all(|x| *x == 0.0));
            assert!((0.58..0.62).contains(&(top(&push, 0) / top(&ground, 0))), "{gait:?}");
            // Rise time: from 10% to 90% of the first peak.
            let edge = |of: &[[f32; 2]]| {
                let one = &of[..9_600];
                let first = |x: f32| one.iter().position(|f| f[0].abs() >= top(one, 0) * x).unwrap() as f32 / 48.0;
                first(0.9) - first(0.1)
            };
            assert!(edge(&push) > edge(&ground) * 1.15, "{gait:?}: {} {}", edge(&push), edge(&ground));
            assert!(top(&crunch, 0) > 0.05);
            assert!(both.iter().zip(push.iter().zip(&crunch)).all(|(b, (p, c))| (0..2).all(|i| (b[i] - p[i] - c[i]).abs() < 1e-6)));
            assert!(top(&both, 0) < 0.6 && both.last() == Some(&[0.0; 2]));
        }
    }

    /// Writes a walk, a jog and a sprint on the ground and in snow to files in the working directory, and prints their
    /// properties. Run by name.
    #[test]
    #[ignore = "writes files"]
    fn write_the_gaits() {
        let gaits = [("sneak", Sneak, SNEAK, 1.5), ("walk", Walk, WALK, 1.8), ("jog", Jog, JOG, 2.7), ("sprint", Sprint, SPRINT, 3.7)];
        for (how, (name, gait, hard, pace)) in [("", [1.0, 0.0, 0.0]), ("snow_", [1.0, 1.0, 1.0])].into_iter().flat_map(|how| gaits.map(|gait| (how, gait))) {
            let steps: Vec<_> = (0..(pace * 5.5) as usize).map(|i| (0.1 + i as f32 / pace, Step { right: i % 2 == 1, gait, hard, after: 0.0, wet: false, on: Stone, stair: Stair::None, deep: 0.0, trodden: false })).collect();
            let all = made_in(how.1, 6.0, &steps);
            let bytes = all.len() as u32 * 4;
            let mut wav = Vec::new();
            for part in [&b"RIFF"[..], &(36 + bytes).to_le_bytes(), b"WAVEfmt ", &16u32.to_le_bytes(), &[1, 0, 2, 0], &48000u32.to_le_bytes(), &192_000u32.to_le_bytes(), &[4, 0, 16, 0], b"data", &bytes.to_le_bytes()] {
                wav.extend_from_slice(part);
            }
            all.iter().flatten().for_each(|x| wav.extend_from_slice(&((x * 32767.0) as i16).to_le_bytes()));
            std::fs::write(format!("steps_{}{name}.wav", how.0), wav).unwrap();
            println!("{}{name}: {} steps, up to {:.3} left, {:.3} right", how.0, steps.len(), top(&all, 0), top(&all, 1));
        }
    }
}
