//! Crunch of snow under the player's feet. Packed snow yields under a foot not in one impact but in many small
//! breaks that are felt individually: each is a single round wave, no interval equals the previous one, a few
//! are strong and most are weak. They swell as the weight shifts onto the foot and end in some late ones, first
//! the heel, then the ball. Evenly spaced or evenly strong, they would be a hum, as from a phone speaker.

use super::feet::{Gait, Gait::*, JOG, SNEAK, SPRINT, Step, WALK};
use super::rain::{Dice, RATE, mix};
use std::f32::consts::{PI, TAU};

/// How strong the strongest breaks of a step are in deep snow: of what the actuators get at 100%, 1 is all they can.
const SNEAKS: f32 = 0.064;
const WALKS: f32 = 0.146;
const JOGS: f32 = 0.215;
const SPRINTS: f32 = 0.275;
/// The same of a splash.
const SPLASHES: [f32; 4] = [0.055, 0.125, 0.155, 0.215];
/// A step harder or softer than is usual in its gait is so here too, within this.
const HARDER: [f32; 2] = [0.5, 1.12];

/// A foot in snow: how strong, how long the heel's press is (s), how strong it is beside the ball's; when the ball's comes
/// after it, at least and at most, and how long that is; and how close the breaks are, beside [`LIKE`]. Without a heel (0)
/// there is one press.
struct Feel {
    loud: f32,
    heel: f32,
    part: f32,
    later: [f32; 2],
    ball: f32,
    close: f32,
}

const fn feel(gait: Gait) -> Feel {
    match gait {
        Sneak => Feel { loud: SNEAKS, heel: 0.082, part: 0.75, later: [0.095, 0.130], ball: 0.118, close: 1.0 },
        Walk => Feel { loud: WALKS, heel: 0.075, part: 0.80, later: [0.080, 0.115], ball: 0.115, close: 1.0 },
        Jog => Feel { loud: JOGS, heel: 0.062, part: 0.85, later: [0.042, 0.060], ball: 0.095, close: 1.0 },
        Sprint => Feel { loud: SPRINTS, heel: 0.0, part: 0.0, later: [0.0; 2], ball: 0.122, close: 0.75 },
    }
}

/// How the breaks are: the wave of the weakest and of the strongest (Hz), and how long it is from one to the next (s) on
/// average as a press begins, where the most weight comes on, and at its end.
#[derive(Clone, Copy)]
struct Like {
    hz: [f32; 2],
    gaps: [f32; 3],
    /// The greater, the fewer of them are strong. With too few a press is one knock and some dust.
    few: f32,
}
const LIKE: Like = Like { hz: [160.0, 108.0], gaps: [0.0120, 0.0085, 0.0150], few: 0.9 };

/// No break is sooner after the last one than this, and none later (s).
const GAPS: [f32; 2] = [0.005, 0.022];
/// Where in a press the most weight comes on; what of the strength there is at its beginning and at its end.
const MIDDLE: f32 = 0.42;
const SWELLS: [f32; 2] = [0.40, 0.45];
/// The weakest breaks beside the strongest. What is over `STRONG` stands alone: within `ALONE` (s) of it there are only
/// weak ones, or the hand could not tell them apart.
const WEAKEST: f32 = 0.12;
const STRONG: f32 = 0.42;
const ALONE: f32 = 0.012;
const WEAK: f32 = 0.36;
/// The ball's breaks are drier than the heel's: that much higher, and further apart.
const DRIER: f32 = 1.10;
/// Up to so much more or less, each for itself: the pitch of a break, the length and the strength of a press.
const UNLIKE: f32 = 0.10;
/// How much of it the other hand feels, at least and at most.
const ACROSS: [f32; 2] = [0.15, 0.25];
/// How long the presses are in the thinnest snow, beside those in deep snow.
const THIN: f32 = 0.55;

/// A break: so many waves long, with an edge of so many (1 to 2 ms), and the highest point that comes of it.
const WAVES: f32 = 1.45;
const EDGE: f32 = 0.25;
const TOP: f32 = 0.922;
/// Breaks at once: those of two feet, and room.
const MOST: usize = 64;

/// One break on its way.
#[derive(Clone, Copy)]
struct Grain {
    /// Frames since it began (below 0: still to come), and how much of a wave a frame is.
    at: i32,
    pace: f32,
    sides: [f32; 2],
}

/// A break after so many waves of it: up at once but softly, and away.
fn wave(turns: f32) -> f32 {
    let up = if turns < EDGE { 0.5 - 0.5 * (PI * turns / EDGE).cos() } else { 1.0 };
    up * (0.5 + 0.5 * (PI * turns / WAVES).cos()) * (TAU * turns).sin() / TOP
}

/// All that crunches, on the sound's thread.
pub(super) struct Crunch {
    dice: Dice,
    like: Like,
    grains: [Option<Grain>; MOST],
    /// How many of them there are.
    left: usize,
}

impl Crunch {
    pub(super) const fn new(seed: u64) -> Self {
        Self { dice: Dice(seed | 1), like: LIKE, grains: [None; MOST], left: 0 }
    }

    /// A foot comes down where so much snow lies (0 to 1).
    pub(super) fn begin(&mut self, step: &Step, snow: f32) {
        if !(snow > 0.0 && step.hard > 0.0) {
            return;
        }
        let snow = snow.min(1.0);
        let feel = feel(step.gait);
        let usual = [SNEAK, WALK, JOG, SPRINT][step.gait as usize];
        // Less snow, less to break: softer, and sooner through it.
        let loud = feel.loud * (step.hard / usual).clamp(HARDER[0], HARDER[1]) * snow.sqrt();
        let deep = mix([THIN, 1.0], snow);
        let mut after = step.after;
        if feel.heel > 0.0 {
            self.press(step.right, after, feel.heel * deep, loud * feel.part, 1.0, feel.close);
            after += mix(feel.later, self.dice.roll());
        }
        self.press(step.right, after, feel.ball * deep, loud, DRIER, DRIER * feel.close);
    }

    /// A foot comes down in a puddle, so many times as strong as at 100%: nothing breaks. The sole slaps on the water, that
    /// swells aside and falls back, all of it low and round; and a few drops after it.
    pub(super) fn splash(&mut self, step: &Step, gain: f32) {
        let i = step.gait as usize;
        let loud = SPLASHES[i] * (step.hard / [SNEAK, WALK, JOG, SPRINT][i]).clamp(HARDER[0], HARDER[1]) * gain;
        let quick = [1.15, 1.0, 0.85, 0.75][i];
        // The slap; the water aside; and back.
        for (after, hz, part) in [(0.0, 74.0, 1.0), (0.034, 58.0, 0.55), (0.105, 50.0, 0.80), (0.138, 60.0, 0.35)] {
            let (at, hz, is) = (after * quick * self.unlike(), hz * self.unlike(), loud * part * self.unlike());
            self.touch(step.after + at, hz, is, step.right);
        }
        let mut at = 0.150 * quick;
        for part in [0.30, 0.20, 0.13] {
            at += 0.020 + 0.035 * self.dice.roll();
            let (hz, is) = (120.0 + 30.0 * self.dice.roll(), loud * part * self.unlike());
            self.touch(step.after + at, hz, is, step.right);
        }
    }

    /// The breaks of one press, all of them at once: so it is the same however the blocks are cut.
    fn press(&mut self, right: bool, after: f32, long: f32, loud: f32, higher: f32, apart: f32) {
        let long = long * self.unlike();
        let loud = loud * self.unlike();
        // One is the strongest, about where the most weight comes on; and when the last strong one was.
        let mut most = Some(long * mix([0.28, 0.50], self.dice.roll()));
        let (mut at, mut last) = (0.003 * self.dice.roll(), -1.0);
        loop {
            let x = at / long;
            let luck = if most.is_some_and(|most| at >= most) {
                most = None;
                1.0
            } else {
                // Few strong ones, many weak ones.
                let luck = WEAKEST + (0.95 - WEAKEST) * self.dice.roll().powf(self.like.few);
                // The strongest is still to come, and is to stand alone too.
                let near = at - last < ALONE || most.is_some_and(|most| most - at < ALONE);
                if near { luck.min(WEAK * (0.6 + 0.4 * self.dice.roll())) } else { luck }
            };
            if luck > STRONG {
                last = at;
            }
            // The stronger, the lower: a larger piece breaks.
            let hz = (mix(self.like.hz, luck.sqrt()) * higher * self.unlike()).clamp(90.0, 190.0);
            if at + WAVES / hz > long {
                return;
            }
            let is = if luck == 1.0 { loud } else { loud * luck * swell(x) };
            self.touch(after + at, hz, is, right);
            at += self.gap(x, apart);
        }
    }

    /// Seconds to the next break from the place `x` in a press (0 to 1), where they are so many times as far `apart`.
    fn gap(&mut self, x: f32, apart: f32) -> f32 {
        let [first, thick, last] = self.like.gaps;
        let mean = if x < MIDDLE { mix([first, thick], x / MIDDLE) } else { mix([thick, last], (x - MIDDLE) / (1.0 - MIDDLE)) };
        (GAPS[0] + self.dice.gap() * (mean * apart - GAPS[0]).max(0.0)).min(GAPS[1])
    }

    /// About 1.
    fn unlike(&mut self) -> f32 {
        1.0 + UNLIKE * (2.0 * self.dice.roll() - 1.0)
    }

    /// One break in so many seconds. Up or down as it comes: so no two of them add up to a longer wave.
    fn touch(&mut self, after: f32, hz: f32, loud: f32, right: bool) {
        let loud = if self.dice.roll() < 0.5 { loud } else { -loud };
        let over = loud * mix(ACROSS, self.dice.roll());
        let sides = if right { [over, loud] } else { [loud, over] };
        // Where there is no room it is left out: nothing is cut off for it.
        if let Some(to) = self.grains.iter_mut().find(|g| g.is_none()) {
            *to = Some(Grain { at: -((after * RATE) as i32), pace: hz / RATE, sides });
            self.left += 1;
        }
    }

    /// Adds it to `block`, `gain` times as strong as at 100% at the very end. Nothing is done where nothing breaks.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], gain: f32) {
        if self.left == 0 {
            return;
        }
        for slot in &mut self.grains {
            let Some(grain) = slot else { continue };
            let from = grain.at;
            grain.at += block.len() as i32;
            let long = (WAVES / grain.pace) as i32;
            for (i, frame) in (from..long).zip(block.iter_mut()).skip(usize::try_from(-from).unwrap_or(0)) {
                let x = wave(i as f32 * grain.pace) * gain;
                *frame = [frame[0] + x * grain.sides[0], frame[1] + x * grain.sides[1]];
            }
            if grain.at >= long {
                *slot = None;
                self.left -= 1;
            }
        }
    }
}

/// Share of the player's weight on the foot at position `x` of a press (0 to 1).
fn swell(x: f32) -> f32 {
    let of = |part: f32| 0.5 - 0.5 * (PI * part).cos();
    if x < MIDDLE { mix([SWELLS[0], 1.0], of(x / MIDDLE)) } else { mix([1.0, SWELLS[1]], of((x - MIDDLE) / (1.0 - MIDDLE))) }
}

#[cfg(test)]
mod tests {
    use super::super::feet::tests::above;
    use super::*;

    const ALL: [(Gait, f32); 4] = [(Sneak, SNEAK), (Walk, WALK), (Jog, JOG), (Sprint, SPRINT)];

    fn step(gait: Gait) -> Step {
        Step { right: false, gait, hard: ALL[gait as usize].1, after: 0.0, wet: false }
    }

    /// One step after another of the left foot, half a second each.
    fn steps(like: Like, gait: Gait, snow: f32, n: usize) -> Vec<Vec<[f32; 2]>> {
        let mut crunch = Crunch { like, ..Crunch::new(77) };
        let one = |_| {
            let mut all = vec![[0.0; 2]; 24_000];
            crunch.begin(&step(gait), snow);
            crunch.add(&mut all, 1.0);
            assert_eq!(crunch.left, 0);
            all
        };
        (0..n).map(one).collect()
    }

    fn own(of: &[[f32; 2]]) -> Vec<f32> {
        of.iter().map(|f| f[0]).collect()
    }

    /// The value that so large a part is below.
    fn of(mut all: Vec<f32>, part: f32) -> f32 {
        all.sort_by(f32::total_cmp);
        all[((all.len() - 1) as f32 * part) as usize]
    }

    /// From the first to the last that is over a twentieth of its highest point (ms).
    fn length(of: &[f32]) -> f32 {
        let least = of.iter().fold(0.0f32, |a, x| a.max(x.abs())) / 20.0;
        let at = |x: &f32| x.abs() > least;
        (of.iter().rposition(at).unwrap() - of.iter().position(at).unwrap()) as f32 / 48.0
    }

    /// How loud it is by the millisecond, over 6 ms.
    fn hull(of: &[f32]) -> Vec<f32> {
        let window: Vec<f32> = (0..288).map(|i| 0.5 - 0.5 * (TAU * i as f32 / 288.0).cos()).collect();
        of.windows(288).step_by(48).map(|w| (w.iter().zip(&window).map(|(x, w)| x * x * w).sum::<f32>() / 144.0).sqrt()).collect()
    }

    /// How alike `of` is to itself, by how much later.
    fn alike(of: &[f32], later: usize) -> f32 {
        let same: f32 = of.iter().map(|x| x * x).sum();
        of.iter().zip(&of[later..]).map(|(a, b)| a * b).sum::<f32>() / same
    }

    /// The same for the loudness, at 6 to 40 ms: with the player's weight, which varies far more slowly, removed.
    fn rhythm(of: &[f32]) -> Vec<f32> {
        let hull = hull(of);
        let from = hull.iter().position(|x| *x > 1e-4).unwrap();
        let to = hull.iter().rposition(|x| *x > 1e-4).unwrap();
        let hull = &hull[from..=to];
        let quick: Vec<f32> = (0..hull.len()).map(|i| {
            let by = &hull[i.saturating_sub(15)..hull.len().min(i + 16)];
            hull[i] - by.iter().sum::<f32>() / by.len() as f32
        }).collect();
        (6..=40.min(quick.len() - 10)).map(|later| alike(&quick, later)).collect()
    }

    /// Breaks as a machine would make them: one every `gap`, all as strong.
    fn machine(gap: f32) -> Vec<f32> {
        let mut crunch = Crunch::new(3);
        (0..20).for_each(|i| crunch.touch(i as f32 * gap, 130.0, 0.15, false));
        let mut all = vec![[0.0; 2]; 24_000];
        crunch.add(&mut all, 1.0);
        own(&all)
    }

    /// All that is told of one kind of step.
    #[derive(Debug)]
    struct Told {
        breaks: f32,
        /// A tenth, half, nine tenths of the steps are below.
        long: [f32; 3],
        peak: [f32; 3],
        high: [f32; 2],
        /// Distances between breaks (ms): on average, and how unlike they are (of that).
        gap: f32,
        unlike: f32,
        /// The most alike it is to itself later: half and nine tenths of the steps; and all of them together.
        rhythm: [f32; 2],
        together: f32,
        /// The wave itself, a wave of 90 to 190 Hz later: 1 is a tone.
        tone: f32,
        /// How many breaks are a third as strong as the strongest or more; and that one's part of all the energy.
        strong: f32,
        knock: f32,
        /// How far it goes down between the breaks: the quiet tenth of the middle beside the loud one.
        between: f32,
    }

    fn told(like: Like, gait: Gait, snow: f32) -> Told {
        const N: usize = 120;
        let mut crunch = Crunch { like, ..Crunch::new(77) };
        let mut gaps = Vec::new();
        for _ in 0..N {
            // One press, as its breaks come after each other.
            crunch.press(false, 0.0, feel(gait).ball, 1.0, DRIER, DRIER * feel(gait).close);
            let mut at: Vec<f32> = crunch.grains.iter().flatten().map(|g| -g.at as f32 / 48.0).collect();
            at.sort_by(f32::total_cmp);
            gaps.extend(at.windows(2).map(|w| w[1] - w[0]));
            (crunch.grains, crunch.left) = ([None; MOST], 0);
        }
        let mean = gaps.iter().sum::<f32>() / gaps.len() as f32;
        let unlike = (gaps.iter().map(|g| (g - mean).powi(2)).sum::<f32>() / gaps.len() as f32).sqrt() / mean;
        let (mut breaks, mut strong, mut knock) = (0, 0, 0.0);
        for _ in 0..N {
            crunch.begin(&step(gait), snow);
            breaks += crunch.left;
            let loud: Vec<f32> = crunch.grains.iter().flatten().map(|g| g.sides[0].abs()).collect();
            let most = loud.iter().fold(0.0, |a: f32, x| a.max(*x));
            strong += loud.iter().filter(|x| **x > most / 3.0).count();
            knock += most * most / loud.iter().map(|x| x * x).sum::<f32>() / N as f32;
            (crunch.grains, crunch.left) = ([None; MOST], 0);
        }
        let all: Vec<_> = steps(like, gait, snow, N).iter().map(|s| own(s)).collect();
        let by = |f: &dyn Fn(&[f32]) -> f32| all.iter().map(|s| f(s)).collect::<Vec<f32>>();
        let three = |x: Vec<f32>| [of(x.clone(), 0.1), of(x.clone(), 0.5), of(x, 0.9)];
        let rhythms: Vec<_> = all.iter().map(|s| rhythm(s)).collect();
        let most = |r: &[f32]| r.iter().fold(-1.0f32, |a, x| a.max(*x));
        let least = rhythms.iter().map(|r| r.len()).min().unwrap();
        let mean_of: Vec<f32> = (0..least).map(|i| rhythms.iter().map(|r| r[i]).sum::<f32>() / N as f32).collect();
        // That takes long: of some.
        let high = |hz| all[..12].iter().map(|s| above(&s[..14_400], hz)).sum::<f32>() / 12.0;
        Told {
            breaks: breaks as f32 / N as f32,
            long: three(by(&length)),
            peak: three(by(&|s| s.iter().fold(0.0, |a: f32, x| a.max(x.abs())))),
            high: [high(250.0), high(400.0)],
            strong: strong as f32 / N as f32,
            knock,
            gap: mean,
            unlike,
            rhythm: [0.5, 0.9].map(|part| of(rhythms.iter().map(|r| most(r)).collect(), part)),
            together: most(&mean_of),
            tone: of(by(&|s| (253..533).step_by(8).map(|later| alike(s, later)).fold(-1.0, f32::max)), 0.5),
            between: of(by(&|s| {
                let hull: Vec<f32> = hull(s).into_iter().filter(|x| *x > 1e-4).collect();
                let middle = hull[hull.len() / 5..hull.len() * 4 / 5].to_vec();
                of(middle.clone(), 0.1) / of(middle, 0.9)
            }), 0.5),
        }
    }

    #[test]
    #[ignore = "only numbers"]
    fn numbers() {
        let gaps = LIKE.gaps;
        for (name, like) in [
            ("chosen", LIKE),
            ("lower", Like { hz: [120.0, 92.0], ..LIKE }),
            ("higher", Like { hz: [190.0, 140.0], ..LIKE }),
            ("thicker", Like { gaps: gaps.map(|g| g * 0.72), ..LIKE }),
            ("thinner", Like { gaps: gaps.map(|g| g * 1.45), ..LIKE }),
            ("fewer strong", Like { few: 3.0, ..LIKE }),
        ] {
            for (gait, _) in ALL {
                println!("{name} {gait:?}: {:.3?}", told(like, gait, 1.0));
            }
        }
        for gap in [0.007, 0.010, 0.014] {
            let one = machine(gap);
            println!("machine {gap}: {:.2} {:.2}", rhythm(&one).iter().fold(0.0f32, |a, x| a.max(*x)), (253..533).map(|l| alike(&one, l)).fold(0.0, f32::max));
        }
    }

    /// A walk 160 to 260 ms, a sprint 80 to 140 (all over a twentieth of its strength), and then nothing at all: long before
    /// the same foot comes again. In thin snow it is over sooner, and softer.
    #[test]
    fn it_lasts_as_long_as_the_foot_presses() {
        for (gait, long, peak) in [
            (Sneak, 160.0..260.0, 0.05..0.08),
            (Walk, 160.0..260.0, 0.12..0.18),
            (Jog, 100.0..175.0, 0.185..0.255),
            (Sprint, 80.0..140.0, 0.235..0.325),
        ] {
            let of = |snow| {
                let all: Vec<_> = steps(LIKE, gait, snow, 200).iter().map(|s| own(s)).collect();
                assert!(all.iter().all(|s| s[270 * 48..].iter().all(|x| *x == 0.0)));
                let long: Vec<f32> = all.iter().map(|s| length(s)).collect();
                let peak: Vec<f32> = all.iter().map(|s| s.iter().fold(0.0, |a: f32, x| a.max(x.abs()))).collect();
                [long, peak].map(|x| [of(x.clone(), 0.05), of(x.clone(), 0.5), of(x, 0.95)])
            };
            let (deep, thin) = (of(1.0), of(0.2));
            println!("{gait:?}: {:.0?} ms, up to {:.3?}; in thin snow {:.0?}, {:.3?}", deep[0], deep[1], thin[0], thin[1]);
            assert!(long.contains(&deep[0][0]) && long.contains(&deep[0][2]), "{gait:?}: {deep:?}");
            assert!(peak.contains(&deep[1][0]) && peak.contains(&deep[1][2]), "{gait:?}: {deep:?}");
            assert!(thin[0][1] < deep[0][1] * 0.85 && (0.35..0.6).contains(&(thin[1][1] / deep[1][1])));
        }
    }

    /// Many breaks, each by itself, and neither a tone nor a knock. A machine's are seen by the same measure.
    #[test]
    fn it_crunches_and_does_not_buzz() {
        for (gait, _) in ALL {
            let is = told(LIKE, gait, 1.0);
            println!("{gait:?}: {is:.3?}");
            assert!(is.high[0] < 0.08 && is.high[1] < 0.02, "{gait:?}: it is heard");
            assert!((6.0..14.0).contains(&is.gap) && is.unlike > 0.33, "{gait:?}: as evenly as a machine");
            assert!(is.together < 0.25 && is.rhythm[0] < 0.45 && is.tone < 0.25, "{gait:?}: a rhythm");
            assert!(is.between < 0.25, "{gait:?}: they run into one another");
            assert!(is.strong > 3.5 && is.strong < is.breaks * 0.5 && is.knock < 0.5, "{gait:?}: a knock");
        }
        for gap in [0.010, 0.014] {
            assert!(rhythm(&machine(gap)).iter().any(|x| *x > 0.7), "{gap}");
        }
    }

    /// One push and a smaller one back: what comes after them is next to nothing.
    #[test]
    fn a_break_is_one_round_wave() {
        for hz in [90.0f32, 130.0, 190.0] {
            let x: Vec<f32> = (0..=(WAVES / hz * RATE) as usize).map(|i| wave(i as f32 * hz / RATE)).collect();
            let mut pushes = vec![0.0f32];
            for w in x.windows(2) {
                if w[0] * w[1] < 0.0 {
                    pushes.push(0.0);
                }
                let last = pushes.last_mut().unwrap();
                *last = last.max(w[1].abs());
            }
            println!("{hz}: {pushes:.2?}, {:.1} ms", x.len() as f32 / 48.0);
            assert!((pushes[0] - 1.0).abs() < 0.01 && pushes[1] < 0.6 && pushes[2..].iter().all(|p| *p < 0.15));
            // Up softly, and gone at its end.
            let up = x.iter().position(|x| *x > 0.9).unwrap() as f32 / 48.0;
            assert!((0.8..2.5).contains(&up) && x[1] < 0.001 && x.last().unwrap().abs() < 0.001, "{up}");
        }
    }

    #[test]
    fn it_is_felt_on_the_foots_own_side() {
        for right in [false, true] {
            let (mut crunch, mut kinds) = (Crunch::new(5), std::collections::HashSet::new());
            for _ in 0..100 {
                let mut all = [[0.0f32; 2]; 14_400];
                crunch.begin(&Step { right, ..step(Walk) }, 1.0);
                crunch.add(&mut all, 1.0);
                let rms = [0, 1].map(|side| all.iter().map(|f| f[side] * f[side]).sum::<f32>().sqrt());
                let far = rms[usize::from(!right)] / rms[usize::from(right)];
                assert!((0.15..0.25).contains(&far), "{far}");
                kinds.insert(rms[0].to_bits());
            }
            assert!(kinds.len() == 100, "no two alike");
        }
    }

    /// Far sooner after each other than anybody runs: still room for all, no click, within what the actuators can.
    #[test]
    fn feet_on_top_of_each_other_do_not_click() {
        let steepest = |of: &[[f32; 2]]| of.windows(2).fold(0.0, |a: f32, w| a.max((w[1][0] - w[0][0]).abs()).max((w[1][1] - w[0][1]).abs()));
        let one = steps(LIKE, Sprint, 1.0, 100).iter().map(|s| steepest(s)).fold(0.0, f32::max);
        for (every, room) in [(270, 26), (90, 50)] {
            let (mut crunch, mut all, mut most) = (Crunch::new(9), Vec::new(), 0);
            for i in 0..200 {
                let mut block = vec![[0.0; 2]; every * 48];
                crunch.begin(&Step { right: i % 2 == 1, ..step(Sprint) }, 1.0);
                most = most.max(crunch.left);
                crunch.add(&mut block, 1.0);
                all.extend(block);
            }
            let peak = all.as_flattened().iter().fold(0.0, |a: f32, x| a.max(x.abs()));
            println!("one every {every} ms: {most} breaks at once, up to {peak:.3}, steepest {:.4} a frame, one alone {one:.4}", steepest(&all));
            assert!(most < room && peak < 0.5 && steepest(&all) < one * 1.6 && one < 0.03);
        }
    }

    #[test]
    fn it_does_not_go_by_the_blocks() {
        let make = |sizes: &[usize]| {
            let (mut crunch, mut all) = (Crunch::new(21), vec![[0.0f32; 2]; 14_400]);
            crunch.begin(&Step { after: 0.0131, ..step(Walk) }, 0.8);
            let (mut rest, mut sizes) = (&mut all[..], sizes.iter().cycle());
            while !rest.is_empty() {
                let (now, more) = rest.split_at_mut(rest.len().min(*sizes.next().unwrap()));
                crunch.add(now, 1.0);
                rest = more;
            }
            all
        };
        let one = make(&[14_400]);
        assert!(one[..629].iter().all(|f| *f == [0.0; 2]) && one.iter().any(|f| f[0].abs() > 0.05));
        for sizes in [&[1][..], &[441, 7, 64, 1000], &[480]] {
            assert!(make(sizes) == one, "{sizes:?}");
        }
    }

    #[test]
    fn where_no_snow_lies_nothing_is_done() {
        let mut crunch = Crunch::new(1);
        let mut block = [[-0.0f32; 2]; 480];
        for snow in [0.0, -1.0, f32::NAN] {
            crunch.begin(&step(Walk), snow);
            crunch.add(&mut block, 1.0);
        }
        assert!(crunch.left == 0 && block.as_flattened().iter().all(|x| x.is_sign_negative()));
        // And no more than all of it.
        crunch.begin(&step(Walk), f32::INFINITY);
        crunch.add(&mut block, 1.0);
        assert!(crunch.left > 5 && block.as_flattened().iter().all(|x| x.abs() < 0.2));
    }
}
