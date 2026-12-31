//! Effect in the grips when a flashbang goes off near the player. It is detected in src/dazed.rs; its duration and its
//! strength depend on the nearness.
//!
//! - The bang: the title's own haptic sound, unchanged as with the feel "raw", or an impact made here if there is none.
//! - Silence: all other effects are faded out for a moment. Then they return gradually, at first weak and through a
//!   low-pass filter, so that they are dull; their sharp part returns last.
//! - A ringing in three waves of decreasing strength, together with a few weaker heartbeats.
//!
//! The ringing consists of single grains at irregular intervals, whose frequency and strength vary slightly from one to
//! the next, so that it flutters and is not perceived as a tone.

use std::sync::atomic::{AtomicU64, Ordering::*};

use super::LOUDER;
use super::grain::{Grains, Shape::*};
use super::rain::RATE;

/// Number of flashbangs so far (upper 32 bits), and the nearness of the last one (lower 32 bits, `f32`, 0 to 1; 0: no
/// effect).
static WENT: AtomicU64 = AtomicU64::new(0);

/// Called by the script only: a flashbang goes off now. `near`: its nearness, 1: next to the player.
pub(crate) fn goes_off(near: f32) {
    let times = (WENT.load(Relaxed) >> 32).wrapping_add(1) << 32;
    WENT.store(times | u64::from(near.clamp(0.0, 1.0).to_bits()), Release);
}

/// Called by the script only: raises the nearness of the last flashbang, if it was lower.
pub(crate) fn was_nearer(near: f32) {
    let is = WENT.load(Relaxed);
    if near > f32::from_bits(is as u32) {
        WENT.store(is >> 32 << 32 | u64::from(near.min(1.0).to_bits()), Release);
    }
}

/// Duration of the whole effect (s).
pub(crate) fn lasts(near: f32) -> f32 {
    between(LASTS, near)
}

/// Whether the effect is enabled and has an output, so that flashbangs have to be detected.
pub(crate) fn wanted() -> bool {
    super::plays() && super::is_new() && crate::settings::haptics_strength() > 0.0 && crate::settings::haptics_flashbang() > 0.0
}

// Times in seconds after the report of the script.
/// Delay of the audible bang. If the title has not played a haptic sound by then, the impact made here is played.
const HEARD: f32 = 0.070;
/// Until when the title's own bang can come at the latest; once the impact made here is played, only for another
/// [`WHOLE`]. The bang is recognized by its level at the actuators: at least [`LOUD`], and [`LOUDER_THAN`] times the
/// previous level of all other effects, for example of an engine. That level decays with the time constant [`FORGETS`]
/// (s).
const LATEST: f32 = 0.250;
const LOUD: f32 = 0.35;
const LOUDER_THAN: f32 = 2.0;
const FORGETS: f32 = 0.15;

// Times in seconds after the bang.
/// How long the bang itself is left unchanged; the time in which everything is then faded out; and the duration of the
/// silence, far away and next to the player.
const WHOLE: f32 = 0.080;
const DOWN: f32 = 0.030;
const NOTHING: [f32; 2] = [0.16, 0.42];
/// Time in which all other effects return after the silence, far away and next to the player; and the shortest time for
/// a complete return.
const BACK: [f32; 2] = [1.00, 4.50];
const RETURNS: f32 = 0.20;
/// They return in two steps, at these shares of that time: up to the level `WEAK` by the first one, and from the second one
/// on to their full level. From the third one on their sharp part returns, that is, what the filter with the cutoff
/// frequency `DULL` (Hz) removes.
const WEAK: f32 = 0.42;
const STEPS: [f32; 3] = [0.12, 0.25, 0.45];
const DULL: f32 = 95.0;
/// From this nearness on the silence is complete; further away a part of the other effects remains.
const DEAF: f32 = 0.30;
/// Duration of the whole effect, far away and next to the player; and the beginning of the ringing.
const LASTS: [f32; 2] = [2.0, 4.0];
const RINGS_FROM: f32 = 0.28;

/// The impact made here: frequencies of the click and of the low-frequency pulse (Hz); and their level, far away and
/// next to the player.
const CRACK: [f32; 2] = [180.0, 58.0];
const BANG: [f32; 2] = [0.50, 1.0];
/// The waves of the ringing: for each, the position of its peak and the length of its rise and decay, both as a share
/// of the duration of the ringing, and its height.
const WAVES: [[f32; 3]; 3] = [[0.12, 0.15, 1.0], [0.46, 0.17, 0.74], [0.78, 0.17, 0.54]];
/// Peak level of the ringing, far away and next to the player. In the absence of other effects, the first wave reaches
/// 20 to 22 dB above the perception threshold, and the last one 13 to 15 dB (felt.rs). Frequency (Hz); extent (Hz) and
/// period (s) of its variation; and shortest and longest interval between two grains (s).
const RING: [f32; 2] = [0.066, 0.086];
const HIGH: f32 = 168.0;
const WANDERS: [f32; 2] = [15.0, 0.90];
const APART: [f32; 2] = [0.012, 0.030];
/// The heartbeats: their times (s), the delay of the second pulse of each (s), and frequency (Hz) and level of the two
/// pulses.
const HEART: [f32; 4] = [0.52, 1.16, 1.86, 2.64];
const DUB: f32 = 0.19;
const BEATS: [(f32, f32); 2] = [(58.0, 0.060), (66.0, 0.042)];

fn between([from, to]: [f32; 2], part: f32) -> f32 {
    from + (to - from) * part.clamp(0.0, 1.0)
}

/// Smooth transition from 0 to 1.
fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Envelope of the ringing after the share `part` of its duration.
fn waves(part: f32) -> f32 {
    WAVES.iter().map(|[at, long, high]| high * ease(1.0 - (part - at).abs() / long)).sum()
}

/// Time after the bang at which the silence ends (s).
fn holds(near: f32) -> f32 {
    WHOLE + DOWN + between(NOTHING, near)
}

/// Share of all other effects that remains at the time `after` the bang (s), and the share of them that passes through the
/// filter.
fn left(after: f32, near: f32) -> [f32; 2] {
    let takes = ease(near / DEAF);
    if after < holds(near) {
        return [1.0 - takes * ease((after - WHOLE) / DOWN), takes * ease((after - WHOLE) / DOWN)];
    }
    let part = (after - holds(near)) / between(BACK, near);
    let [first, then, sharp] = STEPS;
    let back = WEAK * ease(part / first) + (1.0 - WEAK) * ease((part - then) / (1.0 - then));
    [1.0 - takes * (1.0 - back), takes * (1.0 - ease((part - sharp) / (1.0 - sharp)))]
}

/// A low-pass filter of the second order for both hands, with the cutoff frequency [`DULL`].
#[derive(Default)]
struct Dull {
    kept: [[f32; 2]; 2],
}

impl Dull {
    fn step(&mut self, x: [f32; 2]) -> [f32; 2] {
        const K: f32 = std::f32::consts::PI * DULL / RATE;
        const ALL: f32 = 1.0 / (1.0 + std::f32::consts::SQRT_2 * K + K * K);
        const B: f32 = K * K * ALL;
        const A: [f32; 2] = [2.0 * (K * K - 1.0) * ALL, (1.0 - std::f32::consts::SQRT_2 * K + K * K) * ALL];
        std::array::from_fn(|hand| {
            let (x, [one, two]) = (x[hand], &mut self.kept[hand]);
            let y = B * x + *one;
            *one = 2.0 * B * x - A[0] * y + *two;
            *two = B * x - A[1] * y;
            y
        })
    }
}

/// Used on the audio thread.
pub(super) struct Dazed {
    grains: Grains,
    /// The value of [`WENT`] last read; the time since the report of the script (s), as long as the title's bang may
    /// still come; and the time since the bang (s; None: it is still to come, or the effect is over).
    went: u64,
    told: Option<f32>,
    bang: Option<f32>,
    /// Level of all other effects before the bang; the share of them that remains now, and the share of that which passes
    /// through the filter.
    usual: f32,
    left: f32,
    dull: f32,
    filter: Dull,
    /// Time of the next grain of the ringing (s after the bang), and index of the next heartbeat.
    next: f32,
    beat: usize,
}

impl Dazed {
    pub(super) fn new(seed: u64) -> Self {
        // A flashbang from before the audio thread was started is ignored.
        Self { grains: Grains::new(seed), went: WENT.load(Acquire), told: None, bang: None, usual: 0.0, left: 1.0, dull: 0.0, filter: Dull::default(), next: 0.0, beat: 0 }
    }

    /// Adds the effect to a block that already contains all other effects, and attenuates these. `strong`: as
    /// configured, 0 = off.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], strong: f32) {
        let went = WENT.load(Acquire);
        let another = went >> 32 != self.went >> 32;
        self.went = went;
        let near = f32::from_bits(went as u32);
        if another && near > 0.0 {
            // Another flashbang during the effect starts it again from the beginning.
            (self.told, self.bang, self.next, self.beat) = (Some(0.0), None, RINGS_FROM, 0);
        }
        if !(strong > 0.0) {
            (self.told, self.bang) = (None, None);
        }
        let long = block.len() as f32 / RATE;
        if self.told.is_none() {
            let top = block.as_flattened().iter().fold(0.0f32, |t, x| t.max(x.abs())) * LOUDER;
            self.usual = top.max(self.usual * (-long / FORGETS).exp());
        }
        if let Some(told) = self.told {
            self.told = self.waits(block, told, near).then_some(told + long);
        }
        if self.bang.is_some() || self.left < 1.0 || self.dull > 0.0 {
            // Below 100%, the attenuation is reduced as well.
            let takes = strong.min(1.0);
            for (i, x) in block.iter_mut().enumerate() {
                let [left, dull] = self.bang.map_or([1.0, 0.0], |bang| left(bang + i as f32 / RATE, near));
                // Neither gain jumps, not even if another flashbang goes off or the effect is switched off.
                let [quick, slow] = [0.5 * DOWN, RETURNS].map(|s| 1.0 / (s * RATE));
                self.left = (1.0 - takes * (1.0 - left)).clamp(self.left - quick, self.left + slow);
                self.dull = (takes * dull).clamp(self.dull - slow, self.dull + quick);
                let low = self.filter.step(*x);
                *x = [0, 1].map(|hand| (x[hand] + self.dull * (low[hand] - x[hand])) * self.left);
            }
        } else {
            self.filter = Dull::default();
        }
        if let Some(bang) = self.bang {
            let lasts = between(LASTS, near);
            self.rings(bang, bang + long, lasts, near);
            self.beats(bang, bang + long, lasts, near);
            self.bang = Some(bang + long).filter(|b| *b < lasts.max(holds(near) + between(BACK, near)));
        }
        self.grains.add(block, strong / LOUDER);
    }

    /// Searches a block that begins `told` seconds after the report of the script for the title's bang; if there is
    /// none by [`HEARD`], the impact made here is played. Returns whether the title's bang may still come.
    fn waits(&mut self, block: &[[f32; 2]], told: f32, near: f32) -> bool {
        let long = block.len() as f32 / RATE;
        let least = LOUD.max(LOUDER_THAN * self.usual);
        let loud = block.iter().position(|x| x[0].abs().max(x[1].abs()) * LOUDER >= least);
        if let Some(i) = loud {
            // The title's bang, or a shot that the player fires at this moment: either is sufficient.
            self.bang = Some(-(i as f32) / RATE);
            return false;
        }
        if self.bang.is_none() && told + long > HEARD {
            let after = (HEARD - told).max(0.0);
            let loud = between(BANG, near);
            self.grains.strike(after, (CRACK[0], Crisp, loud), (CRACK[1], Heavy, loud), 0.004, 0.0);
            self.bang = Some(-after);
        }
        // The title's bang may come after the impact made here; the effect is then timed by the title's.
        told + long < LATEST && self.bang.is_none_or(|b| b < WHOLE)
    }

    /// Schedules the grains of the ringing between `from` and `to` (s after the bang).
    fn rings(&mut self, from: f32, to: f32, lasts: f32, near: f32) {
        while self.next < to {
            let loud = between(RING, near) * waves((self.next - RINGS_FROM) / (lasts - RINGS_FROM)) * (0.45 + 0.55 * self.grains.dice.roll());
            let hz = (HIGH + WANDERS[0] * (std::f32::consts::TAU * self.next / WANDERS[1]).sin()) * self.grains.unlike(0.05);
            // Each grain is at a different position between left and right.
            let side = 0.9 * (2.0 * self.grains.dice.roll() - 1.0);
            self.grains.hit((self.next - from).max(0.0), hz, Long, loud, side);
            self.next += between(APART, self.grains.dice.roll());
        }
    }

    fn beats(&mut self, from: f32, to: f32, lasts: f32, near: f32) {
        while let Some(at) = HEART.get(self.beat).copied().filter(|at| *at < to) {
            self.beat += 1;
            let less = 1.0 - ease(at / lasts);
            for (after, (hz, loud)) in [0.0, DUB].into_iter().zip(BEATS) {
                let (hz, loud) = (hz * self.grains.unlike(0.03), loud * between([0.7, 1.0], near) * less * self.grains.unlike(0.06));
                self.grains.hit((at + after - from).max(0.0), hz, if after == 0.0 { Long } else { Round }, loud, -0.25);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt;
    use super::*;

    const BLOCK: usize = 480;

    /// Signal at the actuators at 100%, in blocks of 10 ms from the report of the script on. `hum`: level of all other
    /// effects; `own`: time of the title's own bang (ms); `again`: time at which another flashbang goes off (ms).
    fn goes(near: f32, strong: f32, hum: f32, own: Option<usize>, again: Option<usize>) -> Vec<[f32; 2]> {
        goes_at(90.0, near, strong, hum, own, again)
    }

    /// The same with the frequency of all other effects (Hz).
    fn goes_at(hz: f32, near: f32, strong: f32, hum: f32, own: Option<usize>, again: Option<usize>) -> Vec<[f32; 2]> {
        let (mut dazed, mut all) = (Dazed::new(11), vec![]);
        for _ in 0..20 {
            dazed.add(&mut vec![[hum / LOUDER; 2]; BLOCK], strong);
        }
        goes_off(near);
        for n in 0..600 {
            if again == Some(10 * n) {
                goes_off(near);
            }
            let mut block: Vec<[f32; 2]> = (0..BLOCK).map(|i| {
                let t = (n * BLOCK + i) as f32 / RATE;
                let bang = own.map_or(0.0, |ms| { let t = t - ms as f32 / 1000.0; if t < 0.0 { 0.0 } else { 0.9 * (-t / 0.03).exp() * (440.0 * t).cos() } });
                [(hum * (std::f32::consts::TAU * hz * t).sin() + bang) / LOUDER; 2]
            }).collect();
            dazed.add(&mut block, strong);
            all.extend(block.iter().map(|x| x.map(|x| x * LOUDER)));
        }
        all
    }

    fn top(of: &[[f32; 2]]) -> f32 {
        of.iter().flatten().fold(0.0, |t, x| t.max(x.abs()))
    }

    fn ms(of: &[[f32; 2]], from: usize, to: usize) -> &[[f32; 2]] {
        &of[from * 48..to * 48]
    }

    /// Time at which the signal ends (s).
    fn over(of: &[[f32; 2]]) -> f32 {
        of.iter().rposition(|x| x[0].abs().max(x[1].abs()) > 0.002).map_or(0.0, |i| i as f32 / RATE)
    }

    #[test]
    fn a_bang_then_nothing_and_a_ringing_that_dies_away() {
        let all = goes(1.0, 1.0, 0.0, None, None);
        // The impact made here comes at the time of the audible bang and is as strong as a shot. It is followed by
        // silence.
        assert!(top(ms(&all, 0, 69)) == 0.0 && top(ms(&all, 70, 95)) > 0.8 && top(ms(&all, 200, 262)) < 0.002, "{} {}", top(ms(&all, 70, 95)), top(ms(&all, 200, 262)));
        let felt: Vec<f32> = (270..4200).step_by(10).map(|at| felt::best(ms(&all, at, at + 10))).collect();
        // Three waves, each weaker than the one before, and all of them perceptible. The ringing flutters: its level is
        // never constant for long.
        let wave = |from: usize, to: usize| felt[(from - 270) / 10..(to - 270) / 10].iter().fold(f32::MIN, |a, b| a.max(*b));
        let [one, two, three] = [wave(600, 1100), wave(1700, 2300), wave(2900, 3400)];
        println!("{one:.1} {two:.1} {three:.1}, between {:.1} {:.1}", wave(1330, 1430), wave(2560, 2640));
        assert!((16.0..22.0).contains(&one) && two < one - 0.5 && three < two - 1.0 && three > 11.0, "{one} {two} {three}");
        assert!(felt[30..90].windows(8).all(|w| w.iter().fold(f32::MIN, |a, b| a.max(*b)) - w.iter().fold(f32::MAX, |a, b| a.min(*b)) > 1.5), "{felt:.0?}");
        let end = over(&all);
        assert!((3.4..4.2).contains(&end), "{end}");
        let far = over(&goes(0.05, 1.0, 0.0, None, None));
        assert!((1.6..2.4).contains(&far), "{far}");
    }

    /// The title's own bang is used, and no impact is added to it.
    #[test]
    fn the_titles_own_bang_stays_as_it_is() {
        let own = goes(1.0, 1.0, 0.0, Some(40), None);
        let alone: Vec<f32> = (0..70 * 48).map(|i| { let t = i as f32 / RATE; 0.9 * (-t / 0.03).exp() * (440.0 * t).cos() }).collect();
        assert!(ms(&own, 40, 110).iter().zip(&alone).all(|(x, a)| (x[0] - a).abs() < 0.001));
        // In a car whose engine is as loud as a distant bang: the engine is not mistaken for the bang, and the impact
        // made here is played.
        let (car, still) = (goes(1.0, 1.0, 0.45, None, None), goes(0.0, 1.0, 0.45, None, None));
        assert!(ms(&car, 0, 69).iter().zip(&still).all(|(a, b)| a == b) && top(ms(&car, 70, 95)) > 0.9);
        // A bang of the title that comes after the impact made here: both are played.
        let late = goes(1.0, 1.0, 0.0, Some(130), None);
        assert!(top(ms(&late, 70, 90)) > 0.8 && top(ms(&late, 130, 135)) > 0.8);
    }

    /// All other effects are silent for a moment and return gradually, without any jump: first weak and dull, then complete.
    #[test]
    fn all_else_gives_way_and_comes_back() {
        let of = |hz, near, strong, again| {
            let (with, without) = (goes_at(hz, near, strong, 0.3, None, again), goes(near, strong, 0.0, None, again));
            with.iter().zip(&without).map(|(a, b)| a[0] - b[0]).collect::<Vec<f32>>()
        };
        let hum = |near, strong, again| of(90.0, near, strong, again);
        let part = |of: &[f32], from: usize, to: usize| of[from * 48..to * 48].iter().fold(0.0f32, |t, x| t.max(x.abs())) / 0.3;
        let near = hum(1.0, 1.0, None);
        assert!(part(&near, 0, 145) > 0.99 && part(&near, 190, 590) < 0.01, "{} {}", part(&near, 0, 145), part(&near, 190, 590));
        assert!((0.25..0.40).contains(&part(&near, 1300, 1600)) && (0.45..0.95).contains(&part(&near, 3300, 3500)) && part(&near, 5300, 6000) > 0.99, "{} {}", part(&near, 1300, 1600), part(&near, 3300, 3500));
        // A click is weaker than a slow pulse at first, and is complete at the end as well.
        let sharp = of(200.0, 1.0, 1.0, None);
        assert!(part(&sharp, 1300, 2600) < 0.15 && part(&sharp, 3300, 3500) < 0.6 && part(&sharp, 5300, 6000) > 0.99, "{} {}", part(&sharp, 1300, 2600), part(&sharp, 3300, 3500));
        // Further away, for a shorter time, and a part of them remains.
        let far = hum(0.1, 1.0, None);
        assert!((0.3..0.9).contains(&part(&far, 220, 280)) && part(&far, 2000, 4000) > 0.99, "{}", part(&far, 220, 280));
        let half = part(&hum(1.0, 0.5, None), 300, 500);
        assert!((0.28..0.38).contains(&half), "at 50% half of it, half of that through the filter: {half}");
        for of in [hum(1.0, 1.0, Some(300)), hum(1.0, 1.0, Some(900)), near] {
            let most = of.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
            assert!(most < 1.05 * 0.3 * std::f32::consts::TAU * 90.0 / RATE + 0.0006, "{most}");
        }
    }

    #[test]
    fn there_is_no_effect_when_disabled_or_far_away() {
        for (near, strong) in [(0.0, 1.0), (1.0, 0.0)] {
            let all = goes(near, strong, 0.3, Some(40), None);
            let meant = goes(0.0, 0.0, 0.3, Some(40), None);
            assert!(all == meant && top(&all) > 0.6);
        }
        // The nearness can be raised afterwards, but not lowered.
        goes_off(0.2);
        was_nearer(0.9);
        was_nearer(0.5);
        assert_eq!(f32::from_bits(WENT.load(Relaxed) as u32), 0.9);
    }
}
