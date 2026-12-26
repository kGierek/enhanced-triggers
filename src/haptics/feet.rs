//! The player's own feet on the ground, made here: the title has haptics for a jump and a landing, but
//! none for a step. steps.rs sees each one come and says so from the script; here it becomes one soft
//! push, in the foot's own side. As a foot is felt, not as a motor: about one wave, never a tone, and
//! no two alike. Where snow lies it gives way under the foot: the push is softer, and it crunches (crunch.rs).

use std::f32::consts::{PI, TAU};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::*};

use super::crunch::Crunch;

/// Frames a second.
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

/// How strong a step is where all is at 100%: its highest point, of what the actuators take.
pub(crate) const SNEAK: f32 = 0.04;
pub(crate) const WALK: f32 = 0.125;
pub(crate) const JOG: f32 = 0.20;
pub(crate) const SPRINT: f32 = 0.30;

/// A step as it feels: the push's wave (Hz), how long it is and how long its edge (s); and the second
/// push of the same foot, ball after heel: how strong beside the first, and how much later (s).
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

/// The wave begins this much faster than it ends (of its pace): what lands gives way, a motor does not.
const GIVES: f32 = 0.22;
/// Up to so much more or less, each step for itself: pitch, length and strength.
const UNLIKE: f32 = 0.10;
/// How much of it the other side gets, at least and at most.
const ACROSS: [f32; 2] = [0.15, 0.25];
/// In deep snow: how strong the push is beside one on hard ground, how much longer its edge, and how much lower it is.
const SOFTER: f32 = 0.60;
const ROUNDER: f32 = 1.70;
const LOWER: f32 = 0.92;

/// How strong a splash is beside the push of the same step.
const WATER: f32 = 0.8;

/// A foot that comes down.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Step {
    pub right: bool,
    pub gait: Gait,
    /// Its highest point at 100%, 0 to 1.
    pub hard: f32,
    /// In so many seconds from now: the script sees it coming (up to 0.1).
    pub after: f32,
    /// Into water (ground.rs).
    pub wet: bool,
}

/// From the script to the sound's thread. A step is one number, and 0 is none: whoever is late
/// leaves nothing half done.
static QUEUE: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
static PUT: AtomicUsize = AtomicUsize::new(0);

/// From the script. One too many is left out.
pub(crate) fn step(step: Step) {
    let after = (step.after.clamp(0.0, 0.1) * RATE) as u64;
    let is = u64::from(step.hard.clamp(0.0, 1.0).to_bits()) << 32 | u64::from(step.wet) << 24 | after << 8 | (step.gait as u64) << 2 | u64::from(step.right) << 1 | 1;
    let at = PUT.load(Relaxed);
    if QUEUE[at % QUEUE.len()].compare_exchange(0, is, Release, Relaxed).is_ok() {
        PUT.store(at.wrapping_add(1), Relaxed);
    }
}

fn read(is: u64) -> Step {
    let gait = [Sneak, Walk, Jog, Sprint][(is >> 2 & 3) as usize];
    Step { right: is & 2 != 0, gait, hard: f32::from_bits((is >> 32) as u32), after: (is >> 8 & 0xFFFF) as f32 / RATE, wet: is >> 24 & 1 != 0 }
}

/// One push on its way.
#[derive(Clone, Copy)]
struct Push {
    /// Where in it (frames; below 0: still to come), and how long it is and its edge.
    at: i32,
    long: f32,
    edge: f32,
    /// Its wave (turns a frame), and what it is multiplied by in each side.
    pace: f32,
    sides: [f32; 2],
}

/// The push at frame `t`, not yet made as strong as it is to be: from nothing to nothing.
fn wave(t: f32, long: f32, edge: f32, pace: f32) -> f32 {
    let x = t / long;
    if !(0.0..1.0).contains(&x) {
        return 0.0;
    }
    let up = if t < edge { 0.5 - 0.5 * (PI * t / edge).cos() } else { 1.0 };
    let down = 0.5 + 0.5 * (PI * x).cos();
    // Faster at first, slower at last: the sum of its pace up to here.
    let turn = pace * t * (1.0 + GIVES * (1.0 - x));
    // Little is left after one wave.
    up * down.powi(8) * (TAU * turn).sin()
}

/// Pushes at once: two feet, each heel and ball, and room.
const MOST: usize = 6;

/// All steps under way, on the sound's thread.
pub(super) struct Feet {
    pushes: [Option<Push>; MOST],
    next: usize,
    dice: u32,
    crunch: Crunch,
    /// The splashes: they come in puddles without snow too, and so go by the steps' own strength.
    water: Crunch,
    /// Strength of each gait, in addition to `gain`, in the order of `Gait`; and the strength used instead for any
    /// gait in deep snow. A gait that is off stays off in snow too.
    pub gaits: [f32; 4],
    pub in_snow: f32,
}

impl Feet {
    pub(super) fn new() -> Self {
        let mut feet = Self::quiet();
        // What was stepped while nothing played is over.
        while feet.next().is_some() {}
        feet
    }

    const fn quiet() -> Self {
        Self { pushes: [None; MOST], next: 0, dice: 0x9E37_79B9, crunch: Crunch::new(0x9E37_79B9_7F4A_7C15), water: Crunch::new(0xD1B5_4A32_D192_ED03), gaits: [1.0; 4], in_snow: 1.0 }
    }

    /// The next of the queue. The script puts them there one after another, and so are they taken.
    fn next(&mut self) -> Option<Step> {
        // Another one took them before this (the pad was unplugged): on from where the script is.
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

    /// -1 to 1, never the same twice in a row.
    fn die(&mut self) -> f32 {
        self.dice ^= self.dice << 13;
        self.dice ^= self.dice >> 17;
        self.dice ^= self.dice << 5;
        (self.dice >> 8) as f32 / 8_388_608.0 - 1.0
    }

    /// `snow`: how much of it is under the foot (0 to 1).
    fn begin(&mut self, step: Step, snow: f32, crunches: f32) {
        let gait = self.gaits[step.gait as usize];
        if gait <= 0.0 {
            return;
        }
        if crunches > 0.0 && !step.wet {
            self.crunch.begin(&step, snow);
        }
        let feel = feel(step.gait);
        let snow = if snow > 0.0 { snow.min(1.0) } else { 0.0 };
        let gait = gait + (self.in_snow - gait) * snow;
        if step.wet && gait > 0.0 {
            self.water.splash(&step, gait);
        }
        // Water gives way as snow does.
        let snow = if step.wet { 1.0 } else { snow };
        let less = |deep: f32| 1.0 + (deep - 1.0) * snow;
        let feel = Feel { hz: feel.hz * less(LOWER), edge: feel.edge * less(ROUNDER), ..feel };
        let step = Step { hard: step.hard * less(SOFTER) * gait, ..step };
        if step.hard <= 0.0 {
            return;
        }
        self.push(step, step.after, step.hard, &feel, 1.0);
        if feel.ball > 0.0 {
            let later = step.after + feel.later * (1.0 + UNLIKE * self.die());
            // The ball is softer than the heel, and lower.
            self.push(step, later, step.hard * feel.ball, &feel, 0.9);
        }
    }

    fn push(&mut self, step: Step, after: f32, hard: f32, feel: &Feel, lower: f32) {
        let [pitch, length, strength, across] = [0; 4].map(|_| self.die());
        let long = feel.long * RATE * (1.0 + UNLIKE * length);
        let (edge, pace) = (feel.edge * RATE, feel.hz * lower / RATE * (1.0 + UNLIKE * pitch));
        // Its highest point, looked for once: so it is as strong as it was asked for, whatever its wave.
        let top = (1..64).fold(0.0f32, |top, i| top.max(wave(long * i as f32 / 192.0, long, edge, pace).abs()));
        let hard = hard * (1.0 + UNLIKE * strength) / top.max(0.1);
        let over = hard * (ACROSS[0] + (ACROSS[1] - ACROSS[0]) * (0.5 + 0.5 * across));
        let sides = if step.right { [over, hard] } else { [hard, over] };
        let push = Push { at: -((after * RATE) as i32), long, edge, pace, sides };
        // Where there is no room (it takes six at once) it is left out: nothing is cut off for it.
        if let Some(to) = self.pushes.iter_mut().find(|p| p.is_none()) {
            *to = Some(push);
        }
    }

    /// How strong the strongest push is that is under way or comes within so many frames, at 100% (order.rs).
    pub(super) fn soon(&self, frames: i32) -> f32 {
        self.pushes.iter().flatten().filter(|p| p.at > -frames && (p.at as f32) < 0.3 * p.long).fold(0.0, |l, p| l.max(p.sides[0]).max(p.sides[1]))
    }

    /// Adds the steps to `block`, `gain` times as strong as they are at 100% at the very end; and where
    /// there is `snow` (0 to 1), its crunching, `crunches` times. Each of the two is there without the
    /// other. Nothing is done where nobody steps.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], gain: f32, snow: f32, crunches: f32) {
        while let Some(step) = self.next() {
            self.begin(step, snow, crunches);
        }
        self.crunch.add(block, crunches);
        self.water.add(block, gain * WATER);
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

    /// The tests that use the queue, one at a time.
    pub(crate) fn one() -> MutexGuard<'static, ()> {
        static ONE: Mutex<()> = Mutex::new(());
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        taken();
        one
    }

    /// All that waits in the queue.
    pub(crate) fn taken() -> Vec<Step> {
        let mut feet = Feet::quiet();
        // From where the script's oldest is.
        feet.next = PUT.load(Relaxed) % QUEUE.len();
        std::iter::from_fn(|| feet.next()).collect()
    }

    /// `seconds` of it, with the steps at their times, in blocks of the sizes a sound card asks for.
    fn made(seconds: f32, steps: &[(f32, Step)]) -> Vec<[f32; 2]> {
        made_in([1.0, 0.0, 0.0], seconds, steps)
    }

    /// The same with the gain, the snow and how much it crunches.
    pub(crate) fn made_in([gain, snow, crunches]: [f32; 3], seconds: f32, steps: &[(f32, Step)]) -> Vec<[f32; 2]> {
        let mut feet = Feet::quiet();
        let mut all = vec![[0.0; 2]; (seconds * RATE) as usize];
        let (mut at, mut next) = (0, 0);
        for n in [480, 441, 1056, 7].into_iter().cycle() {
            let end = all.len().min(at + n);
            // As the script would have it: in the block before.
            while let Some((when, one)) = steps.get(next).filter(|s| (s.0 * RATE) as usize <= end) {
                feet.begin(Step { after: (when - at as f32 / RATE).max(0.0), ..*one }, snow, crunches);
                next += 1;
            }
            for frame in &mut all[at..end] {
                *frame = [0.0; 2];
            }
            feet.add(&mut all[at..end], gain, snow, crunches);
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

    /// The part of the energy above `hz`, by Fourier over all of it (short sounds only).
    pub(crate) fn above(of: &[f32], hz: f32) -> f32 {
        // One in 12 is enough: 4 kHz.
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
                let step = Step { right, gait, hard, after: 0.0, wet: false };
                let all = made(0.3, &[(0.01, step)]);
                let (own, other) = (usize::from(right), usize::from(!right));
                let (loud, faint) = (top(&all, own), top(&all, other));
                assert!((hard * 0.89..hard * 1.11).contains(&loud), "{gait:?}: {loud}");
                assert!((0.14..0.26).contains(&(faint / loud)), "{gait:?}: {faint} in the other");
                let mono: Vec<f32> = all.iter().map(|f| f[own]).collect();
                let high = above(&mono, 200.0);
                assert!(high < 0.03, "{gait:?}: {high} above 200 Hz");
                // Its edge: from a tenth to nine tenths of its first top.
                let first = |x: f32| mono.iter().position(|m| m.abs() >= loud * x).unwrap() as f32 / 48.0;
                let edge = first(0.9) - first(0.1);
                assert!((1.5..5.0).contains(&edge), "{gait:?}: up in {edge} ms");
                // How long it is: what is over a fiftieth of it; a heel's and a ball's together.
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
            feet.begin(Step { right: false, gait: Jog, hard: JOG, after: 0.0, wet: false }, 0.0, 0.0);
            feet.add(&mut one, 1.0, 0.0, 0.0);
            let top = top(&one, 0);
            assert!((JOG * 0.89..JOG * 1.11).contains(&top), "{top}");
            kinds.insert(top.to_bits());
        }
        assert!(kinds.len() > 190, "{}", kinds.len());
        assert!(feet.pushes.iter().all(|p| p.is_none()));
    }

    /// From one frame to the next never more than a soft push of that strength does.
    #[test]
    fn steps_on_top_of_each_other_do_not_click() {
        let of = |right, gait, hard| Step { right, gait, hard, after: 0.0, wet: false };
        let steps: Vec<_> = (0..40).map(|i| (0.05 + i as f32 * 0.021, of(i % 2 == 1, ALL[i % 4].0, SPRINT))).collect();
        let all = made(1.2, &steps);
        let jump = all.windows(2).map(|w| (w[1][0] - w[0][0]).abs().max((w[1][1] - w[0][1]).abs())).fold(0.0, f32::max);
        // The steepest: some three waves at 80 Hz with a rounded edge.
        assert!(jump < 0.03, "{jump}");
        assert!(all.iter().flatten().all(|x| x.is_finite()));
        assert_eq!(all.last(), Some(&[0.0; 2]));
    }

    #[test]
    fn they_come_through_the_queue_in_order_and_when_they_are_due() {
        let _one = one();
        let sent: Vec<_> = (0..11).map(|i| Step { right: i % 2 == 1, gait: ALL[i % 4].0, hard: 0.01 * i as f32 + 0.05, after: 0.002 * i as f32, wet: i % 3 == 0 }).collect();
        sent.iter().for_each(|&s| step(s));
        let got = taken();
        assert_eq!(got.len(), QUEUE.len(), "no room for more");
        for (got, sent) in got.iter().zip(&sent) {
            assert!((got.right, got.gait, got.hard) == (sent.right, sent.gait, sent.hard) && (got.after - sent.after).abs() < 1e-4, "{got:?} {sent:?}");
        }
        // Old ones are not played by one that begins; a new one is, in 10 ms.
        step(sent[1]);
        let mut feet = Feet::new();
        let mut block = [[0.0; 2]; 960];
        feet.add(&mut block, 1.0, 0.0, 0.0);
        assert_eq!(block, [[0.0; 2]; 960]);
        step(Step { right: true, gait: Sprint, hard: SPRINT, after: 0.01, wet: false });
        feet.add(&mut block, 0.1, 0.0, 0.0);
        assert!(block[..480] == [[0.0; 2]; 480] && top(&block, 1) > 0.02, "in time and a tenth as strong");
        assert!(taken().is_empty());
    }

    /// Nothing is added to what the game made while nobody steps, not even a 0 to it.
    #[test]
    fn standing_costs_nothing() {
        let _one = one();
        let mut feet = Feet::new();
        let mut block = [[-0.0f32; 2]; 480];
        feet.add(&mut block, 1.0, 0.0, 0.0);
        assert!(block.iter().flatten().all(|x| x.is_sign_negative()));
    }

    /// The game mixes nothing, and has not begun to: a step comes out of the whole way to the pad all
    /// the same, as strong as it is called.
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
                    feet.begin(Step { right: true, gait, hard, after: 0.0, wet: false }, 0.0, 0.0);
                }
                feet.add(&mut block, 1.0 / LOUDER, 0.0, 0.0);
                shape.step(&mut block, [0.0; 2], Set { gain: LOUDER, rumble: 1.0 });
                out.extend(block);
            }
            let is = top(&out, 1);
            assert!((hard * 0.85..hard * 1.13).contains(&is), "{gait:?}: {is}");
            assert!(out[..1440].iter().chain(&out[14_000..]).flatten().all(|x| *x == 0.0));
        }
    }

    /// Where snow lies the push gives way: softer, lower, with a longer edge; and it crunches. Each of the two is there without
    /// the other, and without snow all is as on hard ground.
    #[test]
    fn any_step_in_snow_goes_by_the_one_strength_there() {
        let loud = |gaits: [f32; 4], in_snow: f32, snow: f32, gait: Gait| {
            let mut feet = Feet { gaits, in_snow, ..Feet::quiet() };
            let mut out = vec![[0.0f32; 2]; 24_000];
            // All at once: settings.rs has what crunches by the same strength.
            feet.begin(Step { right: true, gait, hard: 0.3, after: 0.0, wet: false }, snow, 0.0);
            feet.add(&mut out, 1.0, snow, 0.0);
            out.iter().fold(0.0f32, |l, f| l.max(f[0].abs()).max(f[1].abs()))
        };
        for gait in [Gait::Walk, Gait::Jog, Gait::Sprint] {
            let [plain, deep] = [0.0, 1.0].map(|snow| loud([1.0; 4], 1.0, snow, gait));
            // Down in snow only; and the ground's own strength does nothing there.
            assert_eq!(loud([1.0; 4], 0.5, 0.0, gait), plain);
            assert!((loud([1.0; 4], 0.5, 1.0, gait) / deep - 0.5).abs() < 0.03);
            assert!((loud([2.0; 4], 1.0, 1.0, gait) / deep - 1.0).abs() < 0.03);
            // Off is off everywhere.
            assert_eq!(loud([0.0; 4], 1.0, 1.0, gait), 0.0);
        }
    }

    /// At 100% each, a step in snow is felt about as strongly as on the ground (previously twice as strongly).
    #[test]
    fn in_snow_they_are_as_strong_as_elsewhere() {
        for (gait, hard) in [(Gait::Walk, WALK), (Gait::Jog, JOG), (Gait::Sprint, SPRINT)] {
            let steps: Vec<_> = (0..20).map(|n| (0.1 + 0.5 * n as f32, Step { right: true, gait, hard, after: 0.0, wet: false })).collect();
            let felt = |snow: f32| made_in([crate::settings::FOOTSTEPS_ARE, snow, crate::settings::CRUNCH_IS], 10.2, &steps).iter().map(|f| f[1] * f[1]).sum::<f32>().sqrt();
            let by = felt(1.0) / felt(0.0);
            assert!((0.8..1.25).contains(&by), "{gait:?}: {by}");
        }
    }

    /// In a puddle nothing crunches: low and round, over within a step's time, and about as strong as on the ground.
    #[test]
    fn in_a_puddle_it_splashes() {
        for (gait, hard) in [(Gait::Walk, WALK), (Gait::Jog, JOG), (Gait::Sprint, SPRINT)] {
            let made = |wet: bool, snow: f32| {
                let steps: Vec<_> = (0..20).map(|n| (0.1 + 0.5 * n as f32, Step { right: true, gait, hard, after: 0.0, wet })).collect();
                made_in([crate::settings::FOOTSTEPS_ARE, snow, crate::settings::CRUNCH_IS], 10.2, &steps)
            };
            let loud = |of: &[[f32; 2]]| of.iter().map(|f| f[1] * f[1]).sum::<f32>().sqrt();
            // How fast it goes for how strong it is: the higher, the more it has of a crunch.
            let sharp = |of: &[[f32; 2]]| of.windows(2).map(|w| (w[1][1] - w[0][1]).powi(2)).sum::<f32>().sqrt() / loud(of) * RATE / TAU;
            let (plain, crunches, splashes) = (made(false, 0.0), made(false, 1.0), made(true, 1.0));
            let by = loud(&splashes) / loud(&plain);
            assert!((0.8..1.3).contains(&by), "{gait:?}: {by}");
            assert!(sharp(&splashes) < 85.0 && sharp(&splashes) < 0.75 * sharp(&crunches), "{gait:?}: {} Hz, {} Hz", sharp(&splashes), sharp(&crunches));
            // After rain, with no snow at all, it is just the same, whatever is chosen for snow.
            let rained = made(true, 0.0);
            assert!((loud(&rained) / loud(&splashes) - 1.0).abs() < 0.01, "{gait:?}");
            assert!(splashes.chunks(24_000).take(20).all(|c| c[4_800 + 17_000..].iter().all(|f| f[1].abs() < 1e-4)), "{gait:?}: it ends");
        }
    }

    #[test]
    fn snow_gives_way_and_crunches() {
        for (gait, hard) in ALL {
            let steps: Vec<_> = (0..8).map(|i| (0.02 + i as f32 * 0.4, Step { right: i % 2 == 1, gait, hard, after: 0.0, wet: false })).collect();
            let of = |gain, snow, crunches| made_in([gain, snow, crunches], 3.4, &steps);
            let [ground, push, crunch, both] = [of(1.0, 0.0, 1.0), of(1.0, 1.0, 0.0), of(0.0, 1.0, 1.0), of(1.0, 1.0, 1.0)];
            assert!(ground == made(3.4, &steps) && of(0.0, 0.0, 1.0).as_flattened().iter().all(|x| *x == 0.0));
            assert!((0.58..0.62).contains(&(top(&push, 0) / top(&ground, 0))), "{gait:?}");
            // From a tenth to nine tenths of its first top.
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

    /// For the ear and the eye: a walk, a jog and a sprint, on the ground and in snow, as files in the folder the tests run in, with
    /// their numbers. Run by its name.
    #[test]
    #[ignore = "writes files"]
    fn write_the_gaits() {
        let gaits = [("sneak", Sneak, SNEAK, 1.5), ("walk", Walk, WALK, 1.8), ("jog", Jog, JOG, 2.7), ("sprint", Sprint, SPRINT, 3.7)];
        for (how, (name, gait, hard, pace)) in [("", [1.0, 0.0, 0.0]), ("snow_", [1.0, 1.0, 1.0])].into_iter().flat_map(|how| gaits.map(|gait| (how, gait))) {
            let steps: Vec<_> = (0..(pace * 5.5) as usize).map(|i| (0.1 + i as f32 / pace, Step { right: i % 2 == 1, gait, hard, after: 0.0, wet: false })).collect();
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
