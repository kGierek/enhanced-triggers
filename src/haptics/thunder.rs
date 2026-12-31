//! Thunder with the feel "clear" (soft.rs): only high, sharp claps are played, not deep, rolling ones. A sharp clap
//! consists of two to five hard, dry strokes within an eighth of a second, at irregular intervals; the first one is the
//! highest and the strongest, and nothing follows the last one. A deep clap has no effect. The title's own thunder for
//! the controller is a push at 27 Hz and the rumble itself, and is therefore not played (level.rs).
//!
//! The title does not report which type a clap is; it has about twenty of them, near and distant. The type is detected
//! from the signal: deep claps have hardly any content above 3 kHz, while in sharp ones it sets in abruptly, 3 to 70
//! times as strong as immediately before, and is a considerable part of the signal at that moment. Each voice of the
//! thunder is therefore analysed on the title's mixer thread in its original form, before the title processes it for
//! its distance. The strokes start at the moment at which a clap is sharp for the first time. By the thresholds below,
//! ten of 17 of the title's claps are sharp.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};

use super::grain::{Grains, Shape::Crisp};
use super::heard::What;
use super::listen::{Begun, Tap, Wants};
use super::rain::{RATE, mix};
use super::scenes::SIDES;
use super::{FRAME, LOUDER};

/// The title's sound bank of the thunder. Each clap consists of two waves, one per ear.
pub(super) const CLAPS: What = What::Bank(269);
static THUNDER: Wants = Wants(&[CLAPS]);

// ---- Detection, on the mixer thread ----------------------------------------

/// Samples per analysis window: 1.33 ms.
const LOOK: usize = 64;
/// Lower limit of the high part (Hz), and the Q factors of the two stages of the fourth-order high-pass filter.
const HIGH: f32 = 3000.0;
const HALVES: [f32; 2] = [0.5412, 1.3066];
/// Criteria for a sharp clap within a window: minimum level of the high part (RMS; full scale is 1), its minimum ratio
/// to the level just before, and its minimum share of the whole signal; and the latest time after the start (s). A clap
/// that snaps only once in the middle of its rumble counts as deep.
const LEAST: f32 = 0.011;
const JUMPS: f32 = 3.0;
const PART: f32 = 0.09;
const LATEST: f32 = 0.4;
/// Time constants (s) for the previous level of the high part, and for the level of the whole signal.
const BEFORE: f32 = 0.025;
const ALL: f32 = 0.012;

/// One filter stage: coefficients and state.
#[derive(Clone, Copy)]
struct Half([f32; 3], [f32; 2]);

impl Half {
    fn new(sharp: f32) -> Self {
        let g = (std::f32::consts::PI * HIGH / RATE).tan();
        let a = 1.0 / (1.0 + g * (g + 1.0 / sharp));
        Self([a, g, 1.0 / sharp], [0.0; 2])
    }

    /// Filters one sample; returns the high-pass output.
    fn step(&mut self, x: f32) -> f32 {
        let ([a, g, damps], [band, low]) = (self.0, self.1);
        let high = a * (x - (g + damps) * band - low);
        let now = band + g * high;
        self.1 = [now + g * high, low + 2.0 * g * now];
        high
    }
}

/// Analysis state of one voice of the thunder.
struct Ear {
    id: u16,
    wave: u16,
    /// Its last frame, as a position in the ring plus 1; 0: none.
    last: u64,
    halves: [Half; 2],
    /// Previous level of the high part (smoothed), its level in the last two windows, and the mean square of the whole
    /// signal (smoothed).
    before: f32,
    lately: [f32; 2],
    all: f32,
    /// Windows since the start.
    since: u32,
    /// Whether the clap was already sharp: it is reported only once.
    torn: bool,
}

impl Ear {
    fn new(id: u16, wave: u16) -> Self {
        Self { id, wave, last: 0, halves: HALVES.map(Half::new), before: 0.0, lately: [0.0; 2], all: 0.0, since: 0, torn: false }
    }

    /// Processes the next frame. If the clap is sharp for the first time: the window in which it is, the level of the
    /// high part there, and its share of the whole signal.
    fn hears(&mut self, samples: &[f32; FRAME]) -> Option<(usize, f32, f32)> {
        let mut found = None;
        let follows = |seconds: f32| LOOK as f32 / (RATE * seconds);
        for (n, look) in samples.as_chunks::<LOOK>().0.iter().enumerate() {
            let (mut high, mut all) = (0.0, 0.0);
            for &x in look {
                let y = self.halves.iter_mut().fold(x, |x, half| half.step(x));
                (high, all) = (high + y * y, all + x * x);
            }
            let high = (high / LOOK as f32).sqrt();
            self.all += (all / LOOK as f32 - self.all) * follows(ALL);
            let part = high / self.all.sqrt().max(1e-6);
            let soon = (self.since as f32) < LATEST * RATE / LOOK as f32;
            if soon && !self.torn && high > LEAST && high > JUMPS * self.before && part > PART {
                (self.torn, found) = (true, Some((n, high, part)));
            }
            self.since = self.since.saturating_add(1);
            self.before += (self.lately[1] - self.before) * follows(BEFORE);
            self.lately = [high, self.lately[0]];
        }
        found
    }
}

/// Maximum number of voices analysed at once: claps overlap, and each has two voices.
const EARS: usize = 16;
static EARS_ARE: Mutex<Vec<Ear>> = Mutex::new(Vec::new());

/// A sharp clap: its position in the ring, its level left and right in the title's mix, the level of its high part, the
/// share of that in the whole signal, and the number of the wave.
struct Kept {
    at: AtomicU64,
    loud: [AtomicU32; 2],
    high: AtomicU32,
    part: AtomicU32,
    wave: AtomicU32,
}
const KEEPS: usize = 32;
static SHARP: [Kept; KEEPS] =
    [const { Kept { at: AtomicU64::new(0), loud: [const { AtomicU32::new(0) }; 2], high: AtomicU32::new(0), part: AtomicU32::new(0), wave: AtomicU32::new(0) } }; KEEPS];
/// Total number of sharp claps.
static MANY: AtomicU64 = AtomicU64::new(0);

/// Called by listen.rs on the mixer thread, for a voice of the thunder in one of the title's groups for sound effects.
/// `samples`: the waveform before any gain; `gains`: its gain in each channel of the group; `at`: position of the first
/// sample in the ring.
pub(super) fn hears(id: u16, wave: u16, samples: &[f32; FRAME], gains: &[f32], at: u64) {
    // Apart from this thread, only `Thunder::new` takes the lock.
    let Ok(mut ears) = EARS_ARE.try_lock() else { return };
    let ears = ears.as_mut_slice();
    let Some(ear) = (match ears.iter().position(|e| e.last != 0 && e.id == id && e.wave == wave) {
        Some(i) => ears.get_mut(i),
        None => ears.iter_mut().min_by_key(|e| e.last),
    }) else { return };
    if ear.last == at + 1 && (ear.id, ear.wave) == (id, wave) {
        // Already processed for another group.
        return;
    }
    if (ear.id, ear.wave) != (id, wave) || ear.last == 0 || at + 1 > ear.last + FRAME as u64 {
        *ear = Ear::new(id, wave);
    }
    ear.last = at + 1;
    let Some((look, high, part)) = ear.hears(samples) else { return };
    // The louder side has the level of the loudest channel, regardless of the number of channels.
    let (mut both, mut top) = ([0.0f32; 2], 0.0f32);
    for (gain, sides) in gains.iter().zip(&SIDES) {
        (both, top) = ([0, 1].map(|i| both[i] + gain.abs() * sides[i]), top.max(gain.abs()));
    }
    let loud = both.map(|side| top * side / both[0].max(both[1]).max(1e-9));
    let n = MANY.load(Relaxed);
    let to = &SHARP[n as usize % KEEPS];
    to.at.store(at + (look * LOOK) as u64, Relaxed);
    to.loud.iter().zip(loud).for_each(|(to, l)| to.store(l.to_bits(), Relaxed));
    [(&to.high, high.to_bits()), (&to.part, part.to_bits()), (&to.wave, wave.into())].iter().for_each(|(to, x)| to.store(*x, Relaxed));
    MANY.store(n + 1, Release);
}

// ---- Output, on the audio thread --------------------------------------------

/// Level of a clap, by its level in the title's mix: from `AS_LOUD` on it is `NEAR` (1: full scale of the actuators).
/// Below that, it decreases with the power `POWER` of the ratio, but not below `FAR`; up to `NOTHING` there is no
/// effect. Measured levels in the title's mix: 0.05 for the loudest claps, 0.002 to 0.025 for the others.
const NEAR: f32 = 1.0;
const AS_LOUD: f32 = 0.045;
const POWER: f32 = 0.5;
const FAR: f32 = 0.30;
const NOTHING: f32 = 0.002;

/// Sharp onsets within this many frames (40 ms) are one clap, which has two waves. For this many frames after a clap
/// (350 ms), no other one is played.
const ONE: u64 = 1920;
const RESTS: u64 = 16_800;

/// Frequency of the first stroke, and of its low-frequency pulse (Hz). `WEIGHT` and `LIGHTER`: level of this pulse
/// relative to its stroke, for the first stroke and for the others; `LATE`: its delay after the stroke (s).
const HZ: [f32; 2] = [210.0, 105.0];
const WEIGHT: f32 = 0.95;
const LIGHTER: f32 = 0.45;
const LATE: f32 = 0.003;
/// Number of strokes: 2 to 5, all equally likely. The time within which all of them start (s); with only two, it is
/// multiplied by `TWO`.
const STROKES: [f32; 2] = [2.0, 6.0];
const LONG: [f32; 2] = [0.055, 0.125];
const TWO: f32 = 0.75;
/// Minimum interval between two strokes (s); and the fixed part of an interval relative to the mean of its random part.
const APART: f32 = 0.011;
const EVEN: f32 = 0.35;
/// Level and frequency of a stroke relative to the one before it, minimum and maximum.
const FALLS: [f32; 2] = [0.55, 0.88];
const LOWER: [f32; 2] = [0.88, 0.98];
/// Random variation of the frequency of a clap, and of its low-frequency pulses.
const UNLIKE: f32 = 0.10;
/// A clap is felt in both hands: its maximum shift to one side, and the random shift of each stroke.
const ASIDE: f32 = 0.35;
const STRAYS: f32 = 0.15;

/// A pending clap: its position in the ring, and its level left and right.
#[derive(Clone, Copy)]
struct Clap {
    at: u64,
    loud: [f32; 2],
}

/// Maximum number of waves per log line. A thunderstorm has about one wave per second.
const TOLD: usize = 32;

pub(super) struct Thunder {
    grains: Grains,
    /// While present, the title's voices are observed (listen.rs); and the voices of the thunder that have started,
    /// with the maximum level of each.
    tap: Option<Tap>,
    begun: [Option<(Begun, f32)>; TOLD],
    next: u64,
    waits: Option<Clap>,
    last: u64,
    /// For the log output: the sharp waves, with the level and the share of their high part; the number of claps
    /// played, and the level of the strongest.
    sharp: [Option<(u32, f32, f32)>; TOLD],
    felt: u32,
    top: f32,
}

impl Thunder {
    pub(super) fn new(seed: u64) -> Self {
        // Allocated here, before the mixer thread needs it.
        *EARS_ARE.lock().unwrap_or_else(|e| e.into_inner()) = (0..EARS).map(|_| Ear::new(0, 0)).collect();
        Self {
            grains: Grains::new(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)), tap: None, begun: [None; TOLD], next: MANY.load(Acquire), waits: None, last: 0, sharp: [None; TOLD], felt: 0, top: 0.0,
        }
    }

    /// Called before each block, which contains `frames` frames of the title's mix from position `from` on: schedules
    /// the claps in it. `share`: strength as configured; 0: no effect.
    pub(super) fn hears(&mut self, from: u64, frames: usize, share: f32) {
        if !(share > 0.0) {
            (self.tap, self.waits, self.next) = (None, None, MANY.load(Acquire));
            return;
        }
        for b in self.tap.get_or_insert_with(|| Tap::new(&THUNDER)) {
            if let Some(to) = self.begun.iter_mut().find(|b| b.is_none()) {
                *to = Some((b, 0.0));
            }
        }
        self.begun.iter_mut().flatten().for_each(|(b, loud)| *loud = loud.max(b.loud()));
        let all = MANY.load(Acquire);
        for n in self.next.max(all.saturating_sub(KEEPS as u64))..all {
            let is = &SHARP[n as usize % KEEPS];
            let (at, loud) = (is.at.load(Relaxed), is.loud.each_ref().map(|l| f32::from_bits(l.load(Relaxed))));
            if let Some(to) = self.sharp.iter_mut().find(|s| s.is_none()) {
                *to = Some((is.wave.load(Relaxed), f32::from_bits(is.high.load(Relaxed)), f32::from_bits(is.part.load(Relaxed))));
            }
            match &mut self.waits {
                // The other wave of the same clap.
                Some(clap) if at.abs_diff(clap.at) < ONE => {
                    clap.at = clap.at.min(at);
                    clap.loud = [0, 1].map(|i| clap.loud[i].max(loud[i]));
                }
                Some(_) => {}
                None if self.last != 0 && at < self.last + RESTS => {}
                waits => *waits = Some(Clap { at, loud }),
            }
        }
        self.next = all;
        // As late as possible, so that the other wave has arrived as well.
        if let Some(clap) = self.waits.take_if(|clap| clap.at < from + frames as u64) {
            self.last = clap.at.max(1);
            let loud = clap.loud[0].max(clap.loud[1]);
            if loud > NOTHING {
                let side = (clap.loud[1] - clap.loud[0]) / (clap.loud[0] + clap.loud[1]);
                self.tears(clap.at.saturating_sub(from) as f32 / RATE, share * (NEAR * (loud / AS_LOUD).powf(POWER)).clamp(FAR, NEAR), side.clamp(-ASIDE, ASIDE));
            }
        }
    }

    /// Schedules one clap, `after` seconds from now, with this level and on this side. No two are identical.
    fn tears(&mut self, after: f32, loud: f32, side: f32) {
        (self.felt, self.top) = (self.felt + 1, self.top.max(loud));
        let dice = &mut self.grains.dice;
        let many = (mix(STROKES, dice.roll()) as usize).min(5);
        let long = mix(LONG, dice.roll()) * if many == 2 { TWO } else { 1.0 };
        let mut gaps = [0.0f32; 4];
        gaps[..many - 1].iter_mut().for_each(|gap| *gap = EVEN + dice.gap());
        let whole: f32 = gaps.iter().sum();
        let (mut then, mut loud, mut high) = (after, loud, self.grains.unlike(UNLIKE));
        for n in 0..many {
            let low = self.grains.unlike(UNLIKE);
            let stray = STRAYS * (2.0 * self.grains.dice.roll() - 1.0);
            self.grains.strike(then, (HZ[0] * high, Crisp, loud), (HZ[1] * low, Crisp, loud * if n == 0 { WEIGHT } else { LIGHTER }), LATE, side + stray);
            let [falls, lower] = [FALLS, LOWER].map(|of| mix(of, self.grains.dice.roll()));
            (loud, high) = (loud * falls, high * lower);
            then += gaps.get(n).map_or(0.0, |gap| (long * gap / whole).max(APART));
        }
    }

    /// Adds the effect to the block.
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) {
        self.grains.add(to, 1.0 / LOUDER);
    }

    /// For the log output: each clap since the last call, and how it was classified. None: no thunder.
    pub(super) fn told(&mut self) -> Option<String> {
        let (begun, sharp) = (std::mem::take(&mut self.begun), std::mem::take(&mut self.sharp));
        let (felt, top) = (std::mem::take(&mut self.felt), std::mem::take(&mut self.top));
        let each: Vec<String> = begun.iter().flatten().map(|(b, loud)| {
            let is = sharp.iter().flatten().find(|s| s.0 == u32::from(b.wave));
            let how = is.map_or("deep".into(), |(_, high, part)| format!("sharp ({high:.3}, {:.0}%)", 100.0 * part));
            format!("no {} {loud:.3} {how}", b.wave)
        }).collect();
        (!each.is_empty() || felt > 0).then(|| format!("thunder: {felt} felt, up to {top:.2}; {}", each.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{felt, listen};
    use super::super::rain::Dice;
    use super::*;

    /// Source numbers that no other test uses.
    const ID: u16 = 3300;

    /// A synthetic clap of one second, similar to the title's, that starts after `after` seconds. A sharp one starts
    /// abruptly and has content at all frequencies; a deep one swells and has no high frequencies.
    fn wave(sharp: bool, after: f32, seed: u64) -> Vec<f32> {
        let (mut dice, mut low, mut out) = (Dice(seed | 1), [0.0f32; 4], Vec::new());
        for i in 0..48_000 {
            let t = i as f32 / RATE - after;
            let noise = 2.0 * dice.roll() - 1.0;
            let mut x = noise;
            for l in &mut low {
                *l += (x - *l) * 0.02;
                x = *l;
            }
            let rumbles = if t > 0.0 { (t / 0.25).min(1.0) * (-t / 0.6).exp() } else { 0.0 };
            // Three cracks, the first one at the start.
            let cracks: f32 = [(0.0, 0.5), (0.05, 0.3), (0.31, 0.35)].iter().map(|(at, loud)| if t > *at { loud * (-(t - at) / 0.012).exp() } else { 0.0 }).sum();
            out.push((5.0 * x * rumbles + if sharp { noise * cracks } else { 0.0 }).clamp(-1.0, 1.0));
        }
        out
    }

    /// A voice of the thunder: its waveform, the mixer frame in which it starts, and its gain in the left and in the
    /// right channel.
    type Voice<'a> = (&'a [f32], usize, [f32; 2]);

    /// The signal at the actuators for `frames` frames of the title's mixer with these voices, without its delay of two
    /// frames.
    fn made(thunder: &mut Thunder, voices: &[Voice], frames: usize, share: f32) -> Vec<[f32; 2]> {
        let mut all = Vec::new();
        // The mixer has already been running for some time.
        (0..8).for_each(|_| super::super::RING.push(&[0.0; FRAME], &[0.0; FRAME]));
        for n in 0..frames {
            let at = super::super::RING.got();
            for (id, (wave, from, gains)) in (ID..).zip(voices) {
                let Some(samples) = n.checked_sub(*from).and_then(|n| wave.as_chunks::<FRAME>().0.get(n)) else { continue };
                let mut channels = [0.0; 16];
                (channels[0], channels[2]) = (gains[0], gains[1]);
                listen::heard_in_tests(id, CLAPS, id.into(), 0.5 * gains[0].max(gains[1]), at);
                // The title plays the voice in more than one of its groups.
                (0..2).for_each(|_| hears(id, id, samples, &channels, at));
            }
            super::super::RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            listen::frame();
            let mut block = [[0.0; 2]; FRAME];
            thunder.hears(super::super::RING.got() - 3 * FRAME as u64, FRAME, share);
            thunder.add(&mut block);
            all.extend(block.map(|x| x.map(|x| x * LOUDER)));
        }
        all.split_off(2 * FRAME)
    }

    /// Start and end of the signal (ms). None: no signal.
    fn from_to(of: &[[f32; 2]]) -> Option<[f32; 2]> {
        let there = |x: &[f32; 2]| x[0].abs().max(x[1].abs()) > 0.005;
        Some([of.iter().position(there)?, of.iter().rposition(there)?].map(|i| i as f32 / 48.0))
    }

    #[test]
    fn a_sharp_one_tears_where_it_is_heard_and_a_deep_one_is_nothing() {
        let _one = super::super::tests::one();
        for seed in 1..9 {
            let after = 0.02 + 0.03 * seed as f32;
            let waves = [wave(true, after, seed), wave(true, after, seed + 50)];
            let of = made(&mut Thunder::new(seed), &[(&waves[0], 3, [0.05, 0.01]), (&waves[1], 3, [0.01, 0.05])], 240, 1.0);
            let [from, to] = from_to(&of).expect("felt");
            let meant = after * 1000.0 + 3.0 * 256.0 / 48.0;
            assert!((from - meant).abs() < 3.0, "{seed}: at {from} ms, not {meant}");
            assert!((40.0..160.0).contains(&(to - from)), "{seed}: {} ms, and then nothing", to - from);
            let deep = [wave(false, after, seed), wave(false, after, seed + 50)];
            assert_eq!(from_to(&made(&mut Thunder::new(seed), &[(&deep[0], 3, [0.05, 0.01]), (&deep[1], 3, [0.01, 0.05])], 240, 1.0)), None, "{seed}");
            // A rumble with a single snap after more than half a second counts as deep, too.
            let mut snaps = wave(false, after, seed);
            snaps[28_800..].iter_mut().zip(wave(true, 0.0, seed)).take(1200).for_each(|(to, x)| *to = 0.5 * (*to + x));
            assert_eq!(from_to(&made(&mut Thunder::new(seed), &[(&snaps, 3, [0.05; 2])], 240, 1.0)), None, "{seed}");
        }
    }

    /// The nearer the clap, the stronger the effect. Every clap is as strong as a shot or an impact, and no two are
    /// identical.
    #[test]
    fn a_near_one_is_strong_and_none_is_like_another() {
        let _one = super::super::tests::one();
        let clap = wave(true, 0.05, 7);
        let mut thunder = Thunder::new(3);
        let mut ways = std::collections::HashSet::new();
        let [near, far, faint] = [0.05, 0.008, 0.0015].map(|gain| {
            let each = (0..20).map(|_| {
                let of = made(&mut thunder, &[(&clap, 0, [gain; 2])], 280, 1.0);
                if let Some([from, to]) = from_to(&of) {
                    ways.insert(((to - from) * 10.0) as i32);
                }
                felt::best(&of)
            });
            each.sum::<f32>() / 20.0
        });
        println!("near {near:.1}, far {far:.1}, further {faint:.1} dB; {} ways", ways.len());
        assert!((38.0..44.0).contains(&near) && far > 28.0 && far < near - 5.0 && faint < -60.0, "{near} {far} {faint}");
        assert!(ways.len() > 30);
        // The configured strength applies. At 0, which is also used for the other feels, there is no effect.
        let mut top = |share: f32| made(&mut thunder, &[(&clap, 0, [0.05; 2])], 280, share).as_flattened().iter().fold(0.0f32, |a, x| a.max(x.abs()));
        let [whole, half, off] = [1.0, 0.5, 0.0].map(&mut top);
        assert!((half / whole - 0.5).abs() < 0.08 && off == 0.0, "{whole} {half}");
    }

    /// Felt in both hands, more strongly on the side from which the clap comes. The strokes are separate, and the first
    /// one is the strongest.
    #[test]
    fn it_is_a_tear_of_a_few_strokes() {
        let mut strokes = [0; 6];
        for seed in 1..60 {
            let mut thunder = Thunder::new(seed);
            thunder.tears(0.01, 1.0, if seed % 2 == 0 { 0.3 } else { -0.3 });
            let mut all = vec![[0.0; 2]; 12_000];
            all.chunks_mut(480).for_each(|block| thunder.grains.add(block, 1.0));
            let [left, right] = [0, 1].map(|i| all.iter().map(|x| x[i] * x[i]).sum::<f32>());
            assert!(if seed % 2 == 0 { right > left && right < 3.5 * left } else { left > right && left < 3.5 * right }, "{seed}: {left} {right}");
            // Level of both hands per millisecond. Every onset after at least 2 ms of silence counts as a stroke.
            let hull: Vec<f32> = all.chunks(48).map(|ms| ms.iter().fold(0.0, |a: f32, x| a.max(x[0].abs() + x[1].abs()))).collect();
            let top = hull.iter().fold(0.0f32, |a, x| a.max(*x));
            assert!(hull[..25].contains(&top) && top < 2.1, "{seed}: the first is the strongest");
            assert!(all[(0.17 * RATE) as usize..].iter().all(|x| *x == [0.0; 2]), "{seed}: it is over");
            let mut many = 0;
            let mut quiet = 9;
            for ms in &hull {
                if *ms > 0.06 {
                    many += usize::from(quiet > 1);
                    quiet = 0;
                } else {
                    quiet += 1;
                }
            }
            strokes[many.min(5)] += 1;
        }
        println!("{strokes:?}");
        assert!(strokes[0] == 0 && strokes[2..].iter().sum::<i32>() > 45, "{strokes:?}");
    }

    #[test]
    fn one_clap_is_one_and_the_next_one_is_another() {
        let _one = super::super::tests::one();
        let clap = wave(true, 0.02, 11);
        let mut thunder = Thunder::new(5);
        // Two waves at once, another one 100 ms later, and one after half a second.
        made(&mut thunder, &[(&clap, 0, [0.05; 2]), (&clap, 1, [0.04; 2]), (&clap, 19, [0.05; 2]), (&clap, 100, [0.01; 2])], 300, 1.0);
        let told = thunder.told().unwrap();
        assert!(told.starts_with("thunder: 2 felt, up to 1.00; no 3300 0.025 sharp (0."), "{told}");
        // The log line contains deep claps as well.
        let deep = wave(false, 0.02, 12);
        made(&mut thunder, &[(&deep, 0, [0.02; 2])], 100, 1.0);
        assert_eq!(thunder.told().as_deref(), Some("thunder: 0 felt, up to 0.00; no 3300 0.010 deep"));
        assert_eq!(thunder.told(), None);
    }

    /// A clap in many channels is no louder than in one. It is stronger on the side with the louder channels, by about
    /// 5 dB, as [`SIDES`] adds half of each side to the other one.
    #[test]
    fn it_is_as_loud_as_its_loudest_channel() {
        let _one = super::super::tests::one();
        let clap = wave(true, 0.02, 11);
        let felt = |channels: &[f32]| {
            (0..8).for_each(|_| super::super::RING.push(&[0.0; FRAME], &[0.0; FRAME]));
            let mut own = Thunder::new(9);
            own.hears(0, 0, 1.0);
            clap.as_chunks::<FRAME>().0.iter().take(8).for_each(|samples| {
                hears(ID + 9, 9, samples, channels, super::super::RING.got());
                super::super::RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            });
            own.hears(0, 0, 1.0);
            own.waits.expect("sharp").loud
        };
        assert!(felt(&[0.02; 8]).iter().all(|loud| (loud - 0.02).abs() < 1e-6));
        let [left, right] = felt(&[0.004, 0.02, 0.002, 0.0, 0.0, 0.02, 0.0, 0.02]);
        assert!((right - 0.02).abs() < 1e-6 && (0.5..0.65).contains(&(left / right)), "{left} {right}");
    }

    /// Processing time per frame on the mixer thread.
    #[test]
    fn it_costs_next_to_nothing() {
        let _one = super::super::tests::one();
        let (_thunder, clap) = (Thunder::new(1), wave(true, 0.02, 11));
        let began = std::time::Instant::now();
        for n in 0..20_000u64 {
            hears(ID + 50, 1, std::hint::black_box(&clap.as_chunks::<FRAME>().0[n as usize % 180]), &[0.05; 8], (1 << 40) + n * FRAME as u64);
        }
        let us = began.elapsed().as_secs_f32() * 1e6 / 20_000.0;
        println!("{us:.2} us for a voice's 5333 us");
        assert!(us < 100.0);
    }
}
