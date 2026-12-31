//! Low health while the player aims a gun (src/frail.rs): the heart in the left grip, and a trembling hand in the right one.
//!
//! - The heart: the two soft pulses of the heart in Focus (heart.rs), slightly stronger, as one hand alone feels them. They
//!   follow the clock of the light bar: a beat every 1.2 s at the threshold of low health, every 0.7 s with no health left.
//! - The trembling hand: weak one-sided pushes of the shell (push.rs) in changing directions, six to nine per second at
//!   irregular intervals, so that they are felt as single movements and not as a vibration. They come in waves of 0.6 to
//!   1 s that swell and fade, with a rest of 1.5 to 3 s in between, which is shorter the less health there is.
//!
//! Nothing of the one is felt in the hand of the other. Both give way to every other effect, as the heart in Focus does,
//! whose place they take. They pause after a round and during a reload. Not a lane of order.rs, as a lane gives way only to
//! those before it.

use std::f32::consts::PI;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use super::LOUDER;
use super::grain::Grains;
use super::heart::{CHUNK, FOCUS_PULSES, FOCUS_STALE, Others, UNLIKE, enabled, latency};
use super::rain::{Dice, RATE, mix};
use super::push::{Push, Pushes};

// Levels are shares of the actuators' range at 100%; the values in dB are above the perception threshold (felt.rs).
/// The two pulses of [`FOCUS_PULSES`] here: offset (s) and level, 28 dB and 23 dB.
const HEART: [(f32, f32); 2] = [(0.0, 0.124), (0.28, 0.079)];
/// A beat that is due while another effect is felt begins after that effect, but at most this much later (s). Otherwise it
/// is omitted, as it would no longer match the light bar.
const WAITS: f32 = 0.100;
/// The pushes of the trembling hand and their level, 22.8 dB in the middle of a wave; its random variation, as a share; and
/// how often the second one takes the place of the first.
const PUSHES: [(Push, f32); 2] = [(Push::Heavy, 0.0563), (Push::First, 0.061)];
const UNEVEN: f32 = 0.14;
const SECOND: f32 = 0.35;
/// Time from one push to the next (s), and how often it has the opposite direction.
const EVERY: [f32; 2] = [1.0 / 9.0, 1.0 / 6.0];
const TURNS: f32 = 0.8;
/// Largest number of pushes in a wave. It lasts for 0.6 to 1 s: the last push is the first one after this time (s).
const MOST: usize = 12;
const LASTS: [f32; 2] = [0.6, 0.83];
/// The level swells from this share of that in the middle of the wave and fades to it, `EDGE` before the first push and after
/// the last one (s).
const FROM: f32 = 0.3;
const EDGE: f32 = 0.03;
/// The time from the last push of a wave to the next wave, with no health left and at the threshold (s), and its random variation as a factor.
const REST: [f32; 2] = [1.5, 2.6];
const VARIES: [f32; 2] = [1.0, 1.15];
/// Shortest time until the first wave after the player has begun to aim, and after the pause for a round or a reload (s). As it
/// varies, the trembling does not seem to be caused by the round.
const FIRST: [f32; 2] = [0.3, 0.7];

/// The script's last report that the player aims with low health: its time (ms), the health as a share of the threshold
/// (percent), and as the lowest bit whether something may begin. 0: nothing is felt.
static AIMS: AtomicU64 = AtomicU64::new(0);
/// The number of beats that have begun.
static BEATS: AtomicU32 = AtomicU32::new(0);

fn ticks() -> u64 {
    // SAFETY: only reads the clock.
    unsafe { GetTickCount64() }
}

/// Called by the script in every frame: the health as a share of the threshold while the player aims with low health and
/// nothing prevents the effect (None: otherwise), and whether something may begin (not during a reload, nor just after a
/// round).
pub(crate) fn aims(left: Option<f32>, may: bool) {
    AIMS.store(left.map_or(0, |left| ticks() << 8 | ((100.0 * left.clamp(0.0, 1.0)) as u64) << 1 | u64::from(may)), Relaxed);
}

/// Called by the script after [`aims`]: a beat of the heart begins.
pub(crate) fn beat() {
    BEATS.fetch_add(1, Relaxed);
}

/// The state last reported, if it is still valid: the health as a share of the threshold, and whether something may begin.
fn aimed() -> Option<(f32, bool)> {
    let is = AIMS.load(Relaxed);
    (is != 0 && ticks().saturating_sub(is >> 8) < FOCUS_STALE).then_some(((is >> 1 & 0x7F) as f32 / 100.0, is & 1 != 0))
}

/// Whether the two effects are switched on and have an output.
pub(crate) fn wanted() -> bool {
    enabled(crate::settings::haptics_heart())
}

/// Whether the heart currently beats in the left grip.
pub(crate) fn heart_beats() -> bool {
    wanted() && aimed().is_some()
}

/// Time from the beginning of a beat until it is felt (ms), for the light bar; 0 while the heart is not felt.
pub(crate) fn late() -> u64 {
    if heart_beats() { latency() } else { 0 }
}

/// A wave of the trembling hand.
struct Wave {
    /// The time since its beginning, and the time of each push (s); the number of pushes, and which one is next.
    at: f32,
    times: [f32; MOST],
    many: usize,
    next: usize,
    /// Whether the next push goes backwards.
    back: bool,
}

impl Wave {
    fn new(dice: &mut Dice) -> Self {
        let (mut times, mut many, long) = ([0.0; MOST], 1, mix(LASTS, dice.roll()));
        while many < MOST && times[many - 1] < long {
            times[many] = times[many - 1] + mix(EVERY, dice.roll());
            many += 1;
        }
        Self { at: 0.0, times, many, next: 0, back: dice.roll() < 0.5 }
    }

    /// The level of the next push, as a share of that in the middle of the wave.
    fn swells(&self) -> f32 {
        let part = (self.times[self.next] + EDGE) / (self.times[self.many - 1] + 2.0 * EDGE);
        FROM + (1.0 - FROM) * (PI * part).sin()
    }
}

/// Source of both effects. Audio thread only.
pub(super) struct Frail {
    others: Others,
    heart: Grains,
    /// The last value of [`BEATS`] that was processed, and for how long a beat that is due can still begin (frames).
    beat: u32,
    due: usize,
    shake: Pushes,
    dice: Dice,
    /// In the last block: whether something could begin; and whether the player aimed while the heart is switched on.
    may: bool,
    instead: bool,
    /// The current wave, and the time until the next one, which does not pass during a wave (s).
    wave: Option<Wave>,
    rest: f32,
    /// For the log: number of beats, waves and pushes.
    count: [u32; 3],
}

impl Frail {
    pub(super) fn new(seed: u64) -> Self {
        Self {
            others: Others::new(),
            heart: Grains::new(seed),
            beat: BEATS.load(Relaxed),
            due: 0,
            shake: Pushes::new(),
            dice: Dice(seed.rotate_left(23) | 1),
            may: false,
            instead: false,
            wave: None,
            rest: 0.0,
            count: [0; 3],
        }
    }

    /// Whether its heart takes the place of the one in Focus.
    pub(super) fn beats(&self) -> bool {
        self.instead
    }

    /// Adds both effects to a block that already contains all effects to which they give way. `strong`: the strength as
    /// configured, 0 = off; `on`: no other heart beats. A pulse or a push that has begun is always completed, within 45 ms.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], strong: f32, on: bool) {
        let aims = aimed().filter(|_| on && !crate::paused());
        self.step(block, [strong; 2], aims, BEATS.load(Relaxed));
    }

    /// `heart`, `shake`: the strengths of the heart and of the trembling hand.
    fn step(&mut self, block: &mut [[f32; 2]], [heart, shake]: [f32; 2], aims: Option<(f32, bool)>, beat: u32) {
        let left = aims.filter(|aims| aims.1).map(|aims| aims.0);
        if beat != std::mem::replace(&mut self.beat, beat) {
            self.due = (WAITS * RATE) as usize;
        }
        if left.is_none() || !(heart > 0.0) {
            self.due = 0;
            self.heart.call_off();
        }
        if left.is_some() && !self.may {
            self.rest = self.rest.max(mix(FIRST, self.dice.roll()));
        }
        (self.may, self.instead) = (left.is_some(), aims.is_some() && heart > 0.0);
        for chunk in block.chunks_mut(CHUNK) {
            let quiet = self.others.quiet(chunk);
            if !quiet {
                self.heart.call_off();
            } else if self.due > 0 {
                self.due = 0;
                self.begins(heart);
            }
            self.due = self.due.saturating_sub(chunk.len());
            self.trembles(chunk.len() as f32 / RATE, left.filter(|_| shake > 0.0), quiet, shake);
            let mut own = [[0.0f32; 2]; CHUNK];
            self.heart.add(&mut own[..chunk.len()], 1.0 / LOUDER);
            // A grain on one side has a small part in the other hand as well (grain.rs), which is left out here.
            chunk.iter_mut().zip(own).for_each(|(to, own)| to[0] += own[0]);
            self.shake.add(chunk, 1.0 / LOUDER);
        }
    }

    fn begins(&mut self, strong: f32) {
        for ((after, level), (_, hz, shape, _)) in HEART.into_iter().zip(FOCUS_PULSES) {
            let (hz, level) = (hz * self.heart.unlike(UNLIKE[0]), level * strong * self.heart.unlike(UNLIKE[1]));
            self.heart.hit(after, hz, shape, level, -1.0);
        }
        self.count[0] += 1;
    }

    /// The push of the trembling hand that begins in this part of a block, `long` seconds. `left`: the health as a share of
    /// the threshold (None: the hand must not tremble, which ends the wave); `quiet`: no other effect is felt.
    fn trembles(&mut self, long: f32, left: Option<f32>, quiet: bool, strong: f32) {
        let Some(wave) = self.wave.as_mut().filter(|_| left.is_some()) else {
            self.wave = None;
            self.rest = (self.rest - long).max(0.0);
            if let Some(left) = left.filter(|_| quiet && self.rest == 0.0) {
                self.rest = mix(REST, left) * mix(VARIES, self.dice.roll());
                self.wave = Some(Wave::new(&mut self.dice));
                self.count[1] += 1;
            }
            return;
        };
        if wave.at >= wave.times[wave.next] {
            let (push, level) = PUSHES[usize::from(self.dice.roll() < SECOND)];
            let level = level * strong * wave.swells() * (1.0 + UNEVEN * (2.0 * self.dice.roll() - 1.0));
            // A push that another effect would mask is omitted; the wave goes on.
            if quiet {
                self.shake.put(push, push.lead(), [0.0, if wave.back { level } else { -level }]);
                self.count[2] += 1;
            }
            wave.next += 1;
            wave.back ^= self.dice.roll() < TURNS;
        }
        wave.at += long;
        if wave.next == wave.many {
            self.wave = None;
        }
    }

    /// Log line for the period since the last call. None: nothing was felt.
    pub(super) fn told(&mut self) -> Option<String> {
        let [beats, waves, pushes] = std::mem::take(&mut self.count);
        (beats + waves > 0).then(|| format!("low health: {beats} heartbeats, {waves} waves of trembling with {pushes} pushes"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{felt, tests::one};
    use super::*;

    /// Length of a block (s).
    const BLOCK: f32 = 0.01;

    /// Actuator signal at 100% in blocks of 10 ms. By the time of each block (s), `state`: what the script reports, and
    /// `strong`: the strengths. `every`: the time from one beat to the next (s), the first one at 0. `others`: the signal of all
    /// other effects by time (s); it is not part of the result.
    fn signal(seed: u64, seconds: f32, every: f32, strong: impl Fn(f32) -> [f32; 2], state: impl Fn(f32) -> Option<(f32, bool)>, others: impl Fn(f32) -> f32) -> (Vec<[f32; 2]>, Frail) {
        let (mut frail, mut all) = (Frail::new(seed), vec![]);
        frail.beat = 0;
        for n in 0..(seconds / BLOCK) as usize {
            let t = n as f32 * BLOCK;
            let before: Vec<[f32; 2]> = (0..480).map(|i| [others((n * 480 + i) as f32 / RATE) / LOUDER; 2]).collect();
            let mut block = before.clone();
            frail.step(&mut block, strong(t), state(t), ((t + 0.001) / every) as u32 + 1);
            all.extend(block.iter().zip(&before).map(|(x, b)| [0, 1].map(|i| (x[i] - b[i]) * LOUDER)));
        }
        (all, frail)
    }

    fn hand(of: &[[f32; 2]], hand: usize) -> Vec<f32> {
        of.iter().map(|x| x[hand]).collect()
    }

    /// Each pulse or push in one hand: its beginning and its end (s), its level (dB), and whether it begins backwards.
    fn pulses(of: &[[f32; 2]], i: usize) -> Vec<(f32, f32, f32, bool)> {
        let (x, mut runs): (Vec<f32>, Vec<[usize; 2]>) = (hand(of, i), vec![]);
        for at in (0..x.len()).filter(|&at| x[at].abs() > 1e-4) {
            match runs.last_mut() {
                // Less than 5 ms: a slow part of the same waveform.
                Some(run) if at - run[1] < 240 => run[1] = at,
                _ => runs.push([at, at]),
            }
        }
        let level = |[from, to]: [usize; 2]| felt::over(&x[from.saturating_sub(48)..(to + 480).min(x.len())]);
        runs.into_iter().map(|run| (run[0] as f32 / RATE, run[1] as f32 / RATE, level(run), x[run[0]..(run[0] + 720).min(x.len())].iter().sum::<f32>() > 0.0)).collect()
    }

    /// Two pulses with each beat, 0.28 s apart: 27 to 29 dB, and 4 to 6 dB less; nothing in the right hand.
    #[test]
    fn the_heart_beats_in_the_left_hand_only() {
        let _one = one();
        for (seed, every) in (1..7).zip([1.2, 0.95, 0.7].into_iter().cycle()) {
            let (of, mut frail) = signal(seed * 7919, 12.0, every, |_| [1.0, 0.0], |_| Some((1.0, true)), |_| 0.0);
            let is = pulses(&of, 0);
            let levels: Vec<[f32; 2]> = is.chunks_exact(2).map(|pair| [pair[0].2, pair[1].2]).collect();
            println!("every {every} s: {:.1?} ... dB, {:.0} and {:.0} ms", &levels[..3], 1000.0 * (is[0].1 - is[0].0), 1000.0 * (is[1].1 - is[1].0));
            // The last beat may lack its second pulse.
            assert_eq!(is.len().div_ceil(2), (12.0 / every).ceil() as usize);
            for (n, pair) in is.chunks_exact(2).enumerate() {
                assert!((0.0..0.012).contains(&(pair[0].0 - n as f32 * every)) && (0.278..0.283).contains(&(pair[1].0 - pair[0].0)), "{pair:?}");
            }
            assert!(levels.iter().all(|[one, two]| (26.8..29.2).contains(one) && (3.7..6.3).contains(&(one - two))), "{levels:?}");
            assert!(hand(&of, 1).iter().all(|x| *x == 0.0) && is.iter().all(|p| p.1 - p.0 < 0.045));
            assert!(frail.told().unwrap().starts_with(&format!("low health: {} heartbeats, 0 waves", is.len().div_ceil(2))) && frail.told().is_none());
        }
    }

    /// Waves of 0.6 to 1 s with 1.5 to 3 s of rest in between, longer with more health. Each wave: five to ten pushes at
    /// irregular intervals of 110 to 170 ms that swell to 21 to 24 dB and fade, in changing directions, and with silence after each
    /// of them. Nothing in the left hand.
    #[test]
    fn the_right_hand_trembles_in_waves() {
        let _one = one();
        let mut rests = vec![];
        for (seed, left) in (1..7).zip([0.0, 0.5, 1.0].into_iter().cycle()) {
            let (of, _) = signal(seed * 104_729, 40.0, 1.0, |_| [0.0, 1.0], |_| Some((left, true)), |_| 0.0);
            assert!(hand(&of, 0).iter().all(|x| *x == 0.0));
            let is = pulses(&of, 1);
            let waves: Vec<&[(f32, f32, f32, bool)]> = is.chunk_by(|a, b| b.0 - a.0 < 1.0).collect();
            let rest: Vec<f32> = waves.windows(2).map(|w| w[1][0].0 - w[0][w[0].len() - 1].0).collect();
            let [short, long] = [rest.iter().copied().fold(9.0, f32::min), rest.iter().copied().fold(0.0, f32::max)];
            let expected = [(1.5, 1.75), (2.0, 2.4), (2.55, 3.05)][(2.0 * left) as usize];
            assert!((0.29..0.72).contains(&is[0].0) && short > expected.0 && long < expected.1, "{left}: {short} {long}");
            rests.push(short);
            let levels = felt::levels(&hand(&of, 1), 3);
            let (mut turns, mut many, mut every) = (0, 0, vec![]);
            for wave in &waves[..waves.len() - 1] {
                let (first, last) = (wave[0], wave[wave.len() - 1]);
                let top = wave.iter().map(|p| p.2).fold(0.0, f32::max);
                let apart: Vec<f32> = wave.windows(2).map(|w| w[1].0 - w[0].0).collect();
                assert!((0.59..1.01).contains(&(last.0 - first.0)) && (5..=10).contains(&wave.len()), "{wave:?}");
                assert!((21.0..24.1).contains(&top) && top - first.2 > 5.0 && top - last.2 > 5.0, "{wave:?}");
                assert!(apart.iter().all(|s| (0.107..0.171).contains(s)));
                // It swells and fades: at most one step up or down against the course of the wave exceeds the random variation.
                let peak = wave.iter().position(|p| p.2 == top).unwrap();
                assert!(wave[..=peak].windows(2).chain(wave[peak..].windows(2)).enumerate().all(|(n, w)| if n < peak { w[1].2 > w[0].2 - 2.5 } else { w[1].2 < w[0].2 + 2.5 }), "{wave:?}");
                // Between two pushes the shell comes to rest.
                assert!(wave.windows(2).all(|w| levels[(1000.0 * w[0].1) as usize + 20..(1000.0 * w[1].0) as usize].iter().all(|l| *l < 6.0)));
                (turns, many) = (turns + wave.windows(2).filter(|w| w[0].3 != w[1].3).count(), many + apart.len());
                every.extend(apart);
            }
            let mean = every.iter().sum::<f32>() / every.len() as f32;
            let varies = (every.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / every.len() as f32).sqrt() / mean;
            let tops: Vec<f32> = waves.iter().map(|w| w.iter().map(|p| p.2).fold(0.0, f32::max)).collect();
            println!("{left}: {} waves, {short:.2} to {long:.2} s apart, {:.1} pushes a second, varies {varies:.2}, turns {:.2}; {:.1?} dB; the first: {:.1?}", waves.len(), 1.0 / mean, turns as f32 / many as f32, &tops[..5], waves[0].iter().map(|p| p.2).collect::<Vec<_>>());
            assert!((6.0..9.0).contains(&(1.0 / mean)) && varies > 0.08 && (0.65..0.92).contains(&(turns as f32 / many as f32)));
        }
        assert!(rests[0] < rests[1] && rests[1] < rests[2]);
    }

    /// After a round and during a reload nothing begins; what has begun is completed within 45 ms. The wave ends, and its rest
    /// follows.
    #[test]
    fn both_pause_after_a_round_and_during_a_reload() {
        let _one = one();
        for (seed, at) in (1..14).map(|n| (n * 15_485_863, 2.0 + 0.111 * n as f32)) {
            let pauses = at..at + 0.45;
            let state = |t: f32| Some((0.0f32, !pauses.contains(&t)));
            let [with, without] = [&state as &dyn Fn(f32) -> Option<(f32, bool)>, &|_| Some((0.0, true))].map(|state| signal(seed, 8.0, 0.7, |_| [1.0; 2], state, |_| 0.0).0);
            let end = ((at + 0.045 + BLOCK) * RATE) as usize;
            assert!(with[end..((at + 0.45) * RATE) as usize].iter().all(|x| *x == [0.0; 2]), "{at}");
            assert!(with[..(at * RATE) as usize] == without[..(at * RATE) as usize]);
            let [left, right] = [0, 1].map(|i| pulses(&with, i));
            // The next beat is that of the clock, and has both pulses.
            let next = left.iter().position(|p| p.0 > at + 0.45).unwrap();
            assert!((left[next].0 / 0.7).fract().min(1.0 - (left[next].0 / 0.7).fract()) < 0.02 && left[next + 1].0 - left[next].0 < 0.29, "{at}: {left:?}");
            // An interrupted wave does not go on, and no wave begins right after the pause.
            let was = right.iter().rev().find(|p| p.0 < at).unwrap().0;
            let then = right.iter().find(|p| p.0 > at + 0.45).unwrap().0;
            let interrupted = pulses(&without, 1).iter().any(|p| p.0 >= at + BLOCK && p.0 - was < 0.18);
            assert!(then - at > 0.74 && if interrupted { then - at > 1.4 } else { then - was > 1.4 }, "{at}: {was} {then} {interrupted}");
        }
    }

    /// A strong effect delays a beat by at most 0.1 s, or omits it, and omits the pushes that it would mask.
    #[test]
    fn both_give_way_to_every_other_effect() {
        let _one = one();
        let tone = |hz: f32, level: f32, s: f32| level * (std::f32::consts::TAU * hz * s).sin();
        let whole = |others: &dyn Fn(f32) -> f32| signal(77, 12.0, 0.8, |_| [1.0; 2], |_| Some((0.0, true)), others).0;
        let alone = whole(&|_| 0.0);
        // Nothing at all beside a continuous effect that is felt; no difference beside one that is not.
        assert!(whole(&|s| tone(57.0, 0.12, s)).iter().skip(4800).all(|x| x[0].abs() < 1e-5 && x[1].abs() < 1e-5));
        assert!(whole(&|s| tone(57.0, 0.03, s)).iter().zip(&alone).all(|(a, b)| (0..2).all(|i| (a[i] - b[i]).abs() < 1e-4)));
        // Steps, every 0.55 s.
        let steps = |s: f32| tone(57.0, 0.10 * (-(s % 0.55) / 0.03).exp(), s % 0.55);
        let beside = whole(&steps);
        let [left, right] = [0, 1].map(|i| pulses(&beside, i));
        let firsts: Vec<f32> = left.iter().map(|p| p.0).filter(|s| !left.iter().any(|p| (0.15..0.3).contains(&(s - p.0)))).collect();
        println!("beside steps: {} of 15 beats, {} of {} pushes", firsts.len(), right.len(), pulses(&alone, 1).len());
        assert!((7..=15).contains(&firsts.len()) && firsts.iter().all(|s| (s % 0.8) < 0.115), "{firsts:?}");
        assert!(left.iter().chain(&right).all(|p| (p.0 % 0.55) > 0.05), "none begins during a step");
        assert!(right.len() * 2 > pulses(&alone, 1).len());
    }

    /// The effect ends when the player no longer aims, when an option is switched off and while another heart beats; it is off as
    /// well without a recent report of the script. A pulse that has begun is completed, and nothing is left behind.
    #[test]
    fn both_end_without_a_remainder() {
        let _one = one();
        for n in 0..20 {
            let at = 2.0 + 0.067 * n as f32;
            let ends = |of: &[[f32; 2]], i: usize| of[((at + 0.045 + BLOCK) * RATE) as usize..].iter().all(|x| x[i] == 0.0);
            let (not_aimed, frail) = signal(n + 5, 4.0, 0.7, |_| [1.0; 2], |t| (t < at).then_some((0.0, true)), |_| 0.0);
            assert!(ends(&not_aimed, 0) && ends(&not_aimed, 1) && frail.heart.rests() && frail.shake.rests() && frail.wave.is_none() && !frail.beats(), "{at}");
            let (off, frail) = signal(n + 5, 4.0, 0.7, |t| if t < at { [1.0; 2] } else { [0.0; 2] }, |_| Some((0.0, true)), |_| 0.0);
            assert!(off == not_aimed && !frail.beats());
            // Each of the two alone.
            let (heart, frail) = signal(n + 5, 4.0, 0.7, |t| if t < at { [1.0; 2] } else { [1.0, 0.0] }, |_| Some((0.0, true)), |_| 0.0);
            assert!(ends(&heart, 1) && !ends(&heart, 0) && frail.beats());
            // No jump: neither in the signal nor at its end.
            assert!(not_aimed.windows(2).all(|w| (0..2).all(|i| (w[1][i] - w[0][i]).abs() < 0.004)));
        }
        let mut frail = Frail::new(3);
        let mut turn = |on: bool| {
            let mut block = vec![[0.0; 2]; 480];
            frail.add(&mut block, 1.0, on);
            (frail.beats(), block.iter().any(|x| x[0] != 0.0))
        };
        aims(Some(0.42), true);
        assert_eq!(aimed(), Some((0.42, true)));
        assert_eq!(turn(true), (true, false), "no beat yet");
        beat();
        assert_eq!(turn(false), (false, false), "another heart beats");
        assert_eq!(turn(true), (true, false), "a beat that has passed is not made up for");
        beat();
        assert_eq!(turn(true), (true, true));
        aims(Some(0.42), false);
        assert_eq!((aimed(), turn(true).0), (Some((0.42, false)), true));
        aims(None, false);
        assert_eq!((aimed(), turn(true).0), (None, false));
        aims(Some(1.0), true);
        AIMS.store((ticks().saturating_sub(FOCUS_STALE + 20).max(1)) << 8 | 1, Relaxed);
        assert_eq!(aimed(), None, "the script has stopped");
        aims(None, false);
        assert_eq!(late(), 0, "no output");
    }

    /// The strengths apply, and the highest ones stay within the range.
    #[test]
    fn the_configured_strengths_apply() {
        let _one = one();
        let of = [0.5, 1.0, 3.0].map(|strong| signal(9, 6.0, 1.0, |_| [strong; 2], |_| Some((0.0, true)), |_| 0.0).0);
        let [half, whole, most] = of.each_ref().map(|of| [0, 1].map(|i| felt::over(&hand(of, i))));
        assert!((0..2).all(|i| (5.9..6.1).contains(&(whole[i] - half[i])) && (9.4..9.7).contains(&(most[i] - whole[i]))), "{half:?} {whole:?} {most:?}");
        assert!(of[2].iter().flatten().all(|x| x.abs() < 0.5));
    }
}
