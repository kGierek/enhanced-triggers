//! The title's own sounds in the actuators, for events that are known best by their sound, such as the collision of two vehicles or a
//! step into water: the waveform itself is rendered, instead of pulses that are generated for it.
//!
//! - The title decodes each wave up to 200 ms before it is mixed (ahead.rs). [`tells`] keeps the samples on the mixer's thread, at
//!   12 kHz. [`Sounds`] reads them on the sound thread, and mixes them at the levels that the title gives to them.
//! - Up to about 350 Hz the waveform is rendered as it is. The hand does not feel what is above: its course becomes a series of
//!   short pushes ([`Tone`]).
//! - A noise that is even is perceived as a buzz, and single hits as an object that is struck. Each onset is therefore raised above
//!   what surrounds it.
//! - The shell of the controller has a resonance at 57 Hz, which adds a hum to any sound. It is mostly compensated.
//! - A sound is not known before it begins, but the output needs a lead over the title's. It therefore begins late, and is played at
//!   one and a half times its speed until it has caught up.

use std::f32::consts::{PI, TAU};
use std::sync::atomic::{AtomicU64, Ordering::*, fence};

use super::ahead;
use super::heard::What;
use super::rain::RATE;
use super::{LOUDER, bang, debris, exhaust, flames, leaves, splash, wet, wires};

// ---- On the title's mixer thread -------------------------------------------

/// Number of samples of a piece, each of which is the mean of [`FOURTH`] of the wave: 11 ms.
pub(super) const SAMPLES: usize = 128;
pub(super) const FOURTH: usize = 4;

/// Consecutive samples of one sound.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Piece {
    pub(super) what: What,
    pub(super) wave: u16,
    /// Its source, and the number of this sound among those of the source.
    pub(super) id: u16,
    pub(super) run: u16,
    /// Time of the sound's first sample (0: it began before the analysis) and of the first of these samples, and the interval between
    /// two of them (frames of the ring).
    pub(super) began: u64,
    pub(super) at: u64,
    pub(super) step: f32,
    pub(super) n: usize,
    pub(super) x: [i16; SAMPLES],
}

const HEAD: usize = 4;
const WORDS: usize = HEAD + SAMPLES / 4;

impl Piece {
    fn pack(&self) -> [u64; WORDS] {
        let mut to = [0; WORDS];
        to[0] = self.what.number() | u64::from(self.run) << 48;
        to[1] = u64::from(self.id) | u64::from(self.wave) << 16 | u64::from(self.step.to_bits()) << 32;
        to[2] = self.at & (1 << 56) - 1 | (self.n as u64) << 56;
        to[3] = self.began;
        for (to, four) in to[HEAD..].iter_mut().zip(self.x.as_chunks::<4>().0) {
            *to = four.iter().rev().fold(0, |all, x| all << 16 | u64::from(*x as u16));
        }
        to
    }

    fn unpack(is: [u64; WORDS]) -> Self {
        Self {
            what: What::of(is[0] & (1 << 48) - 1),
            run: (is[0] >> 48) as u16,
            id: is[1] as u16,
            wave: (is[1] >> 16) as u16,
            step: f32::from_bits((is[1] >> 32) as u32),
            at: is[2] & (1 << 56) - 1,
            n: ((is[2] >> 56) as usize).min(SAMPLES),
            began: is[3],
            x: std::array::from_fn(|i| (is[HEAD + i / 4] >> (16 * (i % 4))) as i16),
        }
    }
}

/// Number of pieces that are kept: those of a hard collision with 40 sounds, whose first 200 ms come at once, twice.
const MOST: usize = 2048;
/// One piece. `n`: its number, from 1 on; 0 while it is written.
struct Kept {
    n: AtomicU64,
    is: [AtomicU64; WORDS],
}
static KEPT: [Kept; MOST] = [const { Kept { n: AtomicU64::new(0), is: [const { AtomicU64::new(0) }; WORDS] } }; MOST];
/// Number of pieces written, and the number of those that are available, up to the end of the last frame.
static NEXT: AtomicU64 = AtomicU64::new(0);
static ALL: AtomicU64 = AtomicU64::new(0);

/// Whether the samples of this sound are kept.
pub(super) fn wants(what: What) -> bool {
    debris::wants(what) || wet::wants(what) || wires::wants(what) || bang::wants(what) || exhaust::wants(what) || flames::wants(what) || splash::wants(what) || leaves::wants(what)
}

/// Called by ahead.rs: keeps a piece.
pub(super) fn tells(piece: &Piece) {
    let number = NEXT.load(Relaxed);
    let to = &KEPT[number as usize % MOST];
    to.n.store(0, Relaxed);
    // A reader that sees any part of the new piece also sees that the old one is invalid.
    fence(Release);
    to.is.iter().zip(piece.pack()).for_each(|(to, x)| to.store(x, Relaxed));
    to.n.store(number + 1, Release);
    NEXT.store(number + 1, Relaxed);
}

/// Called by ahead.rs at the end of the mixer's frame: makes its pieces available.
pub(super) fn frame() {
    ALL.store(NEXT.load(Relaxed), Release);
}

/// Reads the pieces in order, starting with those after its creation. If it is too late, it misses the oldest ones.
pub(super) struct Reader {
    next: u64,
}

impl Reader {
    pub(super) fn new() -> Self {
        Self { next: ALL.load(Acquire) }
    }
}

impl Iterator for Reader {
    type Item = Piece;

    fn next(&mut self) -> Option<Piece> {
        loop {
            let all = ALL.load(Acquire);
            if self.next >= all {
                return None;
            }
            let n = self.next.max(all.saturating_sub(MOST as u64));
            self.next = n + 1;
            let of = &KEPT[n as usize % MOST];
            let whole = of.n.load(Acquire) == n + 1;
            let is = of.is.each_ref().map(|w| w.load(Relaxed));
            fence(Acquire);
            if whole && of.n.load(Relaxed) == n + 1 {
                return Some(Piece::unpack(is));
            }
        }
    }
}

// ---- Filters ---------------------------------------------------------------

/// Sampling rates of the pieces and of the mix (Hz), the number of samples of the former in one of the latter, and the number of
/// frames of the output in one of the latter.
const FINE: f32 = RATE / FOURTH as f32;
const COARSE: f32 = FINE / THREE as f32;
const THREE: usize = 3;
const TICK: usize = FOURTH * THREE;

/// A second-order filter.
#[derive(Clone, Copy)]
struct Two {
    b: [f32; 3],
    a: [f32; 2],
    kept: [f32; 2],
}

impl Two {
    /// `b`: the numerator's coefficients, as a function of the prewarped frequency.
    fn new([hz, sharp]: [f32; 2], rate: f32, b: impl Fn(f32) -> [f32; 3]) -> Self {
        let k = (PI * hz / rate).tan();
        let all = 1.0 / (1.0 + k / sharp + k * k);
        Self { b: b(k).map(|b| b * all), a: [2.0 * (k * k - 1.0) * all, (1.0 - k / sharp + k * k) * all], kept: [0.0; 2] }
    }

    fn below(of: [f32; 2], rate: f32) -> Self {
        Self::new(of, rate, |k| [k * k, 2.0 * k * k, k * k])
    }

    fn above(of: [f32; 2], rate: f32) -> Self {
        Self::new(of, rate, |_| [1.0, -2.0, 1.0])
    }

    /// Replaces the sharpness of a resonance by another one.
    fn eases(hz: f32, [was, is]: [f32; 2], rate: f32) -> Self {
        Self::new([hz, is], rate, |k| [1.0 + k / was + k * k, 2.0 * (k * k - 1.0), 1.0 - k / was + k * k])
    }

    /// Raises what is around a frequency by this factor.
    fn hill([hz, sharp]: [f32; 2], by: f32, rate: f32) -> Self {
        Self::eases(hz, [sharp / by.sqrt(), sharp * by.sqrt()], rate)
    }

    fn step(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.kept[0];
        self.kept = [self.b[1] * x - self.a[0] * y + self.kept[1], self.b[2] * x - self.a[1] * y];
        y
    }
}

/// Resonance of the shell: frequency (Hz) and Q factor (felt.rs).
const RINGS: [f32; 2] = [57.0, 2.6];
/// Range up to which the wave is rendered as it is (Hz), and the part of it that is raised, as the hand is less sensitive there: from
/// this frequency on (Hz), by this factor.
const UNTIL: f32 = 350.0;
const LIFTS: (f32, f32) = (220.0, 1.58);
/// What is sharp in a sound: frequency (Hz) and Q factor of the filter that raises it.
const SHARP: [f32; 2] = [210.0, 0.8];
/// Sharpness of a filter of the second order without a peak, and those of the two halves of one of the fourth.
const FLAT: f32 = 0.707;
const HALVES: [f32; 2] = [0.541, 1.307];
/// The part of the sound above this frequency (Hz) is rendered by its course, whose changes are in this range (Hz).
const COURSE: f32 = 500.0;
const CHANGES: [f32; 2] = [70.0, 300.0];
/// Onsets: time in which the level of a hit decays, time over which that of its surroundings is taken (s), and the limits of the factor
/// by which the signal is raised or lowered.
const HITS: [f32; 2] = [0.008, 0.070];
const BY: [f32; 2] = [0.35, 2.2];

/// How a group of sounds is rendered.
#[derive(Clone, Copy)]
pub(super) struct Kind {
    /// The lowest and the highest frequency (Hz).
    from: f32,
    until: f32,
    /// Level of the course of the high part.
    pushes: f32,
    /// How far onsets are raised: the exponent of the ratio of a hit to its surroundings.
    stands: f32,
    /// Q factor of the shell's resonance that remains ([`RINGS`]): the lower it is, the less the shell hums; the higher, the heavier
    /// a hit is.
    rings: f32,
    /// Level of the surroundings, at that of the title's mix, that a signal without a pause does not exceed: it is felt much more
    /// strongly than single hits of the same level.
    steady: f32,
    /// Factor for what is sharp ([`SHARP`]); 1: none.
    sharp: f32,
}
/// Metal, glass and wood that are struck; and water, which is soft and has no weight.
pub(super) const CRASH: Kind = Kind { from: 30.0, until: UNTIL, pushes: 1.6, stands: 0.8, rings: 1.2, steady: f32::INFINITY, sharp: 1.0 };
pub(super) const WATER: Kind = Kind { from: 80.0, until: UNTIL, pushes: 3.0, stands: 0.4, rings: 1.2, steady: f32::INFINITY, sharp: 1.0 };
/// The water at the hull of a boat (splash.rs): heavier than that at a foot.
pub(super) const SPLASH: Kind = Kind { from: 60.0, until: 250.0, pushes: 3.0, stands: 0.4, rings: 1.2, steady: f32::INFINITY, sharp: 1.0 };
/// The shot of a gun: without the resonance of the shell, and with what is sharp raised, as with an engine that starts (starter.rs).
pub(super) const SHOT: Kind = Kind { from: 45.0, until: UNTIL, pushes: 1.5, stands: 0.0, rings: 0.70, steady: f32::INFINITY, sharp: 3.35 };
/// The blast of a nitrous injection, which is heavier; and its flame, whose pops stand out from each other (flames.rs).
pub(super) const BLAST: Kind = Kind { from: 40.0, until: UNTIL, pushes: 1.5, stands: 0.0, rings: 1.0, steady: f32::INFINITY, sharp: 2.5 };
pub(super) const FLAME: Kind = Kind { from: 60.0, until: UNTIL, pushes: 1.5, stands: 1.6, rings: 0.70, steady: f32::INFINITY, sharp: 3.35 };
/// The wires of an ignition (wires.rs): the title's track for a hand, whose knocks are complete and whose hum is lowered; and the
/// sparks, without the low part, which the tracks for the hands have as well.
pub(super) const WIRE: Kind = Kind { from: 45.0, until: UNTIL, pushes: 0.0, stands: 1.0, rings: 1.2, steady: 0.0156, sharp: 1.0 };
pub(super) const SPARK: Kind = Kind { from: 150.0, until: UNTIL, pushes: 1.6, stands: 0.8, rings: 1.2, steady: f32::INFINITY, sharp: 1.0 };
/// Leaves (leaves.rs), which are soft and have no weight.
pub(super) const LEAVES: Kind = Kind { from: 95.0, until: 240.0, pushes: 3.0, stands: 0.8, rings: 1.0, steady: f32::INFINITY, sharp: 1.0 };

/// Makes the signal of an actuator from the sum of the sounds: from the part below [`Kind::until`], and from the course of the other one.
#[derive(Clone, Copy)]
struct Tone {
    of: Kind,
    low: [Two; 5],
    lifts: (f32, f32),
    high: [Two; 2],
    /// The level of a hit and that of its surroundings.
    near: f32,
    far: f32,
}

impl Tone {
    fn new(of: Kind) -> Self {
        Self {
            of,
            low: [Two::above([of.from, FLAT], COARSE), Two::eases(RINGS[0], [RINGS[1], of.rings], COARSE), Two::hill(SHARP, of.sharp, COARSE), Two::below([of.until, HALVES[0]], COARSE), Two::below([of.until, HALVES[1]], COARSE)],
            lifts: (1.0 - (-TAU * LIFTS.0 / COARSE).exp(), 0.0),
            high: [Two::above([CHANGES[0], FLAT], COARSE), Two::below([CHANGES[1].min(of.until), FLAT], COARSE)],
            near: 0.0,
            far: 0.0,
        }
    }

    fn step(&mut self, [low, course]: [f32; 2]) -> f32 {
        let [above, eases, sharp, first, second] = &mut self.low;
        let mut low = sharp.step(eases.step(above.step(low)));
        self.lifts.1 += self.lifts.0 * (low - self.lifts.1);
        low += (LIFTS.1 - 1.0) * (low - self.lifts.1);
        let low = second.step(first.step(low));
        let x = low + self.of.pushes * self.high.iter_mut().fold(course, |x, two| two.step(x));
        let [decays, follows] = HITS.map(|s| 1.0 / (s * COARSE));
        self.near = (self.near * (1.0 - decays)).max(x.abs());
        self.far += follows * (self.near - self.far);
        let far = self.far.max(1e-6);
        let by = (self.near / far).powf(self.of.stands).clamp(BY[0], BY[1]) * (self.of.steady / far).min(1.0);
        x * by
    }
}

/// How strongly a hand feels the signal of an actuator: the acceleration of the shell, relative to the perception threshold. The
/// constants are those of felt.rs, and the last factor of the level is the error of the first-order filter at this low rate.
#[derive(Clone, Copy)]
struct Feels {
    all: [Two; 3],
    slow: (f32, f32),
}
const SHAKES: f32 = 4.9 * 125.3 * 1.28;

impl Feels {
    fn new() -> Self {
        let slow = 1.0 - (-TAU * 300.0 / COARSE).exp();
        Self { all: [Two::above(RINGS, COARSE), Two::below([213.5, 0.826], COARSE), Two::below([195.0, 0.553], COARSE)], slow: (slow, 0.0) }
    }

    fn step(&mut self, x: f32) -> f32 {
        let x = self.all.iter_mut().fold(SHAKES * x, |x, two| two.step(x));
        self.slow.1 += self.slow.0 * (x - self.slow.1);
        x - self.slow.1
    }
}

// ---- On the sound thread ---------------------------------------------------

/// Number of samples that are kept of a sound, at 4 kHz: half a second; and as the title gives them, at 12 kHz.
const HELD: usize = 2048;
const RAW: usize = 8192;
/// A sound that is not rendered from its beginning on is filtered from this time before the present one on (frames).
const BEFORE: f64 = 480.0;
/// A sound that is known this late (frames) is not rendered from its beginning on. How many frames it catches up in one tick.
const MISSED: f64 = 3840.0;
const CATCHES: f64 = 0.5 * TICK as f64;
/// Length of the fade-in of a sound that is not rendered from its beginning on, in ticks.
const FADES: f32 = 8.0;
/// The time axis jumps if it is off by more than this (frames), and follows slowly otherwise.
const JUMPS: f64 = 480.0;

struct Voice {
    used: bool,
    is: Began,
    /// The two halves of the sound: filters, sums and number of samples of the next one at 4 kHz.
    parts: [Two; 2],
    sums: [f32; 2],
    part: usize,
    /// The samples of the title, and their number so far; and of the first sample of the last piece its time (frames), its number and
    /// the interval.
    raw: Box<[i16; RAW]>,
    known: u64,
    last: (f64, f64, f64),
    /// The samples at 4 kHz: the low part, and the course of the high one; the number of the first one, and the number after the last
    /// one. They are made as they are needed, as many sounds are never rendered: number of the next sample of the title.
    x: Box<[[f32; 2]; HELD]>,
    first: u64,
    many: u64,
    fine: u64,
    /// Whether it is rendered, by how many frames it is late, and the fade-in.
    plays: bool,
    behind: f64,
    fades: f32,
    /// Level left and right, now and at the end of the block; and its share in each hand.
    gains: [f32; 2],
    to: [f32; 2],
    hands: [f32; 2],
    ends: bool,
}

/// A sound: which one, its source, the number of this sound there, and its beginning (frames of the ring; 0: before the analysis).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Began {
    pub(super) what: What,
    pub(super) wave: u16,
    pub(super) id: u16,
    pub(super) run: u16,
    pub(super) at: u64,
}

impl Voice {
    fn new() -> Self {
        let (low, high) = (Two::below([1100.0, FLAT], FINE), Two::above([COURSE, FLAT], FINE));
        Self { used: false, is: Began { what: What::Made, wave: 0, id: 0, run: 0, at: 0 }, parts: [low, high], sums: [0.0; 2], part: 0, raw: Box::new([0; RAW]), known: 0, last: (0.0, 0.0, 4.0), x: Box::new([[0.0; 2]; HELD]), first: 0, many: 0, fine: 0, plays: false, behind: 0.0, fades: 1.0, gains: [0.0; 2], to: [0.0; 2], hands: [1.0; 2], ends: false }
    }

    fn begins(&mut self, piece: &Piece) {
        (self.used, self.is, self.known) = (true, Began { what: piece.what, wave: piece.wave, id: piece.id, run: piece.run, at: piece.began }, 0);
        self.filters_from(0);
        (self.plays, self.behind, self.fades, self.gains, self.to, self.ends) = (false, 0.0, 1.0, [0.0; 2], [0.0; 2], false);
    }

    fn takes(&mut self, piece: &Piece) {
        self.last = (piece.at as f64, self.known as f64, f64::from(piece.step));
        for x in &piece.x[..piece.n] {
            self.raw[self.known as usize % RAW] = *x;
            self.known += 1;
        }
    }

    /// The next sample that is filtered is this one of the title's.
    fn filters_from(&mut self, sample: u64) {
        self.parts.iter_mut().for_each(|two| two.kept = [0.0; 2]);
        let n = sample.div_ceil(THREE as u64);
        (self.sums, self.part, self.first, self.many, self.fine) = ([0.0; 2], 0, n, n, n * THREE as u64);
    }

    /// Number of the title's sample at this time (frames).
    fn number(&self, time: f64) -> f64 {
        let (at, number, step) = self.last;
        (time - at) / step + number
    }

    /// Filters its samples up to this time (frames), as far as they are known.
    fn fills(&mut self, until: f64) {
        // A sound that is rendered late can already be over.
        if self.known > self.fine + RAW as u64 {
            self.filters_from(self.known - RAW as u64);
        }
        let to = (self.number(until).max(0.0) as u64 + 3 * THREE as u64).min(self.known);
        while self.fine < to {
            let x = f32::from(self.raw[self.fine as usize % RAW]) / 32768.0;
            self.sums[0] += self.parts[0].step(x);
            self.sums[1] += self.parts[1].step(x).abs();
            self.part += 1;
            if self.part == THREE {
                self.x[self.many as usize % HELD] = self.sums.map(|sum| sum / THREE as f32);
                self.many += 1;
                (self.sums, self.part) = ([0.0; 2], 0);
            }
            self.fine += 1;
        }
    }

    /// Its two halves at this time (frames).
    fn at(&self, time: f64) -> [f32; 2] {
        // The first of three samples is one before the middle.
        let place = (self.number(time) - 1.0) / THREE as f64;
        let i = place.floor();
        if i < self.first as f64 || i + 1.0 >= self.many as f64 || self.many as f64 - i > (HELD - 1) as f64 {
            return [0.0; 2];
        }
        let (a, b, part) = (self.x[i as usize % HELD], self.x[(i as usize + 1) % HELD], (place - i) as f32);
        [0, 1].map(|n| a[n] + (b[n] - a[n]) * part)
    }
}

/// What sounds reach at their loudest moment.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Loudest {
    /// What a hand feels of them as they are rendered, over 25 ms (dB above the perception threshold).
    pub(super) felt: f32,
    /// Their level by ear, over 25 ms: the mean of the signal's amplitude (dB, 0: the full range of the title's mix).
    pub(super) heard: f32,
    /// The peak of what is rendered.
    pub(super) peak: f32,
}

/// The sounds of an event, rendered together.
pub(super) struct Sounds {
    voices: Vec<Voice>,
    tones: [Tone; 2],
    /// The same for the sum of both sides, and what a hand feels of it: to look ahead.
    probe: (Tone, Feels),
    /// Time of the title's mix that is rendered next (frames), the number of the next output frame within a tick, and the
    /// output at the last tick and at the next one.
    time: f64,
    phase: usize,
    ticks: [[f32; 2]; 2],
    /// The gain in each hand, now and at the end of the block, and the number of ticks in a block.
    gain: [[f32; 2]; 2],
    block: f32,
    done: f32,
    /// Highest level in the last block.
    top: f32,
    /// Number of sounds that have been rendered so far.
    begun: u32,
}

impl Sounds {
    pub(super) fn new(of: Kind, voices: usize) -> Self {
        Self { voices: (0..voices).map(|_| Voice::new()).collect(), tones: [Tone::new(of); 2], probe: (Tone::new(of), Feels::new()), time: 0.0, phase: 0, ticks: [[0.0; 2]; 2], gain: [[0.0; 2]; 2], block: 1.0, done: 0.0, top: 0.0, begun: 0 }
    }

    /// Renders the sounds in this way from now on.
    pub(super) fn sets(&mut self, of: Kind) {
        self.tones.iter_mut().chain([&mut self.probe.0]).for_each(|tone| *tone = Tone::new(of));
    }

    /// Some samples of a sound.
    pub(super) fn takes(&mut self, piece: &Piece) {
        if !(1.0..=64.0).contains(&piece.step) {
            return;
        }
        let known = self.voices.iter().position(|v| v.used && (v.is.id, v.is.run) == (piece.id, piece.run));
        let Some(i) = known.or_else(|| self.voices.iter().position(|v| !v.used)) else { return };
        if known.is_none() {
            self.voices[i].begins(piece);
        }
        self.voices[i].takes(piece);
    }

    /// Decides which of the sounds that are not rendered yet are rendered from now on: `share` returns the share in each hand. `at`: the
    /// time of the title's mix that the next frame renders.
    pub(super) fn begins(&mut self, at: u64, mut share: impl FnMut(&Began) -> Option<[f32; 2]>) {
        let off = at as f64 - self.time;
        if off.abs() > JUMPS {
            self.time = at as f64;
        }
        for v in self.voices.iter_mut().filter(|v| v.used && !v.plays && v.is.at != 0) {
            let (Some(now), Some(hands)) = (ahead::gains(v.is.id, v.is.run, v.is.at), share(&v.is)) else { continue };
            let late = self.time - v.is.at as f64;
            (v.plays, v.to, v.hands) = (true, [now[0] * hands[0], now[1] * hands[1]], hands);
            self.begun = self.begun.wrapping_add(1);
            (v.behind, v.fades) = if late > MISSED { (0.0, 0.0) } else { (late.max(0.0), 1.0) };
            if late > MISSED {
                v.filters_from(v.number(self.time - BEFORE).max(0.0) as u64);
            }
        }
    }

    /// Called before each block of `frames`, whose first one renders the time `at` of the title's mix, with the same decision. `gain`:
    /// that in each hand at the end of the block.
    pub(super) fn turn(&mut self, at: u64, frames: usize, share: impl FnMut(&Began) -> Option<[f32; 2]>, gain: [f32; 2]) {
        self.begins(at, share);
        self.time += 0.02 * (at as f64 - self.time);
        (self.gain, self.block, self.done) = ([self.gain[1], gain], (frames as f32 / TICK as f32).max(1.0), 0.0);
        for v in self.voices.iter_mut().filter(|v| v.used) {
            v.gains = v.to;
            if v.ends {
                v.used = false;
                continue;
            }
            let now = ahead::gains(v.is.id, v.is.run, (self.time - v.behind).max(0.0) as u64);
            v.ends = now.is_none();
            let now = now.unwrap_or_default();
            v.to = [now[0] * v.hands[0], now[1] * v.hands[1]];
        }
        self.fills((frames + 2 * TICK) as f64);
    }

    /// The next block has this gain from its beginning on, as nothing has been rendered before it.
    pub(super) fn starts(&mut self, gain: [f32; 2]) {
        self.gain[1] = gain;
    }

    /// Filters the samples that are needed for this time from now on (frames).
    fn fills(&mut self, ahead: f64) {
        let until = self.time + ahead;
        self.voices.iter_mut().filter(|v| v.used && v.plays).for_each(|v| v.fills(until));
    }

    /// Ends all sounds that are rendered.
    pub(super) fn stops(&mut self) {
        self.voices.iter_mut().filter(|v| v.plays).for_each(|v| (v.used, v.plays) = (false, false));
    }

    /// Whether this sound is one of those that are rendered.
    pub(super) fn has(&self, what: What) -> bool {
        self.voices.iter().any(|v| v.used && v.plays && v.is.what == what)
    }

    /// Whether all sounds that are rendered are such ones.
    pub(super) fn all(&self, are: impl Fn(What) -> bool) -> bool {
        self.voices.iter().filter(|v| v.used && v.plays).all(|v| are(v.is.what))
    }

    /// Number of sounds that have been rendered so far.
    pub(super) fn begun(&self) -> u32 {
        self.begun
    }

    /// Whether any sound is rendered.
    pub(super) fn plays(&self) -> usize {
        self.voices.iter().filter(|v| v.used && v.plays).count()
    }

    /// The most that the sounds known so far reach within the next `ms`, without the gain.
    pub(super) fn loudest(&mut self, ms: usize) -> Loudest {
        const OVER: usize = (COARSE * 0.025) as usize;
        self.fills((ms as f32 * RATE / 1000.0) as f64);
        let (mut tone, mut feels) = self.probe;
        let (mut past, mut sums, mut top) = ([[0.0f32; 2]; OVER], [0.0f32; 2], [0.0f32; 3]);
        for n in 0..ms * COARSE as usize / 1000 {
            let later = (n * TICK) as f64;
            let mut both = [0.0; 2];
            for v in self.voices.iter().filter(|v| v.used && v.plays && !v.ends) {
                let x = v.at(self.time + later - (v.behind - n as f64 * CATCHES).max(0.0));
                let gain = 0.5 * (v.to[0] + v.to[1]);
                both = [both[0] + gain * x[0], both[1] + gain * x[1]];
            }
            let x = tone.step(both);
            let now = [feels.step(x).powi(2), both[0].abs() + both[1]];
            let was = std::mem::replace(&mut past[n % OVER], now);
            sums = [0, 1].map(|i| sums[i] + now[i] - was[i]);
            top = [top[0].max(sums[0]), top[1].max(sums[1]), top[2].max(x.abs())];
        }
        let [felt, heard, peak] = top;
        Loudest { felt: 10.0 * (felt / OVER as f32).max(1e-6).log10(), heard: 20.0 * (heard / OVER as f32).max(1e-6).log10(), peak }
    }

    /// Level of the last block (for order.rs), at the level of the title's mix.
    pub(super) fn level(&self) -> f32 {
        self.top / LOUDER
    }

    /// The output one tick later.
    fn tick(&mut self) -> [f32; 2] {
        let share = (self.done / self.block).min(1.0);
        self.done += 1.0;
        let mut sums = [[0.0; 2]; 2];
        for v in self.voices.iter_mut().filter(|v| v.used && v.plays) {
            let x = v.at(self.time - v.behind);
            for (hand, sum) in sums.iter_mut().enumerate() {
                let gain = v.fades * (v.gains[hand] + (v.to[hand] - v.gains[hand]) * share);
                *sum = [sum[0] + gain * x[0], sum[1] + gain * x[1]];
            }
            v.behind = (v.behind - CATCHES).max(0.0);
            v.fades = (v.fades + 1.0 / FADES).min(1.0);
        }
        self.time += TICK as f64;
        let felt = self.probe.0.step([0, 1].map(|n| 0.5 * (sums[0][n] + sums[1][n])));
        self.probe.1.step(felt);
        [0, 1].map(|hand| {
            let gain = self.gain[0][hand] + (self.gain[1][hand] - self.gain[0][hand]) * share;
            bends(gain * self.tones[hand].step(sums[hand]))
        })
    }

    /// Adds the sounds to a part of the block, `by` times as loud as at the level of the title's mix.
    pub(super) fn add(&mut self, to: &mut [[f32; 2]], by: f32) {
        if self.gain == [[0.0; 2]; 2] && self.ticks == [[0.0; 2]; 2] {
            return;
        }
        for frame in to {
            if self.phase == 0 {
                self.ticks = [self.ticks[1], self.tick()];
                self.top = (0.96 * self.top).max(self.ticks[1][0].abs()).max(self.ticks[1][1].abs());
            }
            let part = self.phase as f32 / TICK as f32;
            for hand in 0..2 {
                frame[hand] += (self.ticks[0][hand] + (self.ticks[1][hand] - self.ticks[0][hand]) * part) * by / LOUDER;
            }
            self.phase = (self.phase + 1) % TICK;
        }
        if self.gain == [[0.0; 2]; 2] && self.ticks.iter().flatten().all(|x| x.abs() < 1e-5) {
            (self.ticks, self.top) = ([[0.0; 2]; 2], 0.0);
        }
    }
}

/// Limits a signal to the range of the actuators: linear up to seven tenths of it.
fn bends(x: f32) -> f32 {
    let over = x.abs() - 0.7;
    if over <= 0.0 { x } else { (0.7 + 0.3 * (over / 0.3).tanh()).copysign(x) }
}

#[cfg(test)]
mod tests {
    use super::super::felt;
    use super::*;

    /// The pieces of a wave at 12 kHz, whose first sample is at the frame `began`.
    fn pieces(began: u64, x: &[f32]) -> Vec<Piece> {
        x.chunks(SAMPLES).enumerate().map(|(i, x)| {
            let mut to = [0; SAMPLES];
            to.iter_mut().zip(x).for_each(|(to, x)| *to = (x * 32767.0) as i16);
            Piece { what: What::Bank(704), wave: 3, id: 9, run: 2, began, at: began + (i * SAMPLES * FOURTH) as u64, step: FOURTH as f32, n: x.len(), x: to }
        }).collect()
    }

    fn wave(seconds: f32, of: impl Fn(f32) -> f32) -> Vec<f32> {
        (0..(seconds * FINE) as usize).map(|i| of(i as f32 / FINE)).collect()
    }

    /// Renders one sound, which is known from the frame `late` after its beginning on, at the level of the actuators and at 48 kHz.
    fn renders(x: &[f32], late: u64) -> Vec<f32> {
        const BEGAN: u64 = 96_000;
        let mut all = Sounds::new(CRASH, 4);
        pieces(BEGAN, x).iter().for_each(|piece| all.takes(piece));
        let v = &mut all.voices[0];
        (v.plays, v.behind, v.gains, v.to, all.time) = (true, late as f64, [1.0; 2], [1.0; 2], (BEGAN + late) as f64);
        all.gain = [[1.0; 2]; 2];
        all.fills((x.len() * FOURTH) as f64);
        let mut block = vec![[0.0; 2]; x.len() * FOURTH];
        all.add(&mut block, 1.0);
        block.iter().map(|x| x[0] * LOUDER).collect()
    }

    fn sine(hz: f32) -> impl Fn(f32) -> f32 {
        move |t| (TAU * hz * t).sin()
    }

    /// Level of one frequency in a signal at 48 kHz.
    fn level(of: &[f32], hz: f32) -> f32 {
        let sum = of.iter().enumerate().fold([0.0f64; 2], |sum, (i, x)| {
            let at = f64::from(TAU) * f64::from(hz) * i as f64 / f64::from(RATE);
            [sum[0] + f64::from(*x) * at.sin(), sum[1] + f64::from(*x) * at.cos()]
        });
        (2.0 * sum[0].hypot(sum[1]) / of.len() as f64) as f32
    }

    #[test]
    fn pieces_are_read_in_order_and_unchanged() {
        let _one = super::super::tests::one();
        let of = |i: u64| Piece {
            what: if i.is_multiple_of(2) { What::Bank(704) } else { What::Piece(0x2601_4BE2) },
            wave: 40_000 + i as u16,
            id: i as u16,
            run: 65_535 - i as u16,
            began: 1 << 40,
            at: (1 << 41) + 512 * i,
            step: 4.5,
            n: if i.is_multiple_of(3) { 64 } else { SAMPLES },
            x: std::array::from_fn(|k| (257 * k as i64 - 91 * i as i64) as i16),
        };
        let mut reader = Reader::new();
        (0..5).for_each(|i| tells(&of(i)));
        assert_eq!(reader.next(), None, "not before the end of the frame");
        frame();
        assert!((0..5).all(|i| reader.next() == Some(of(i))) && reader.next().is_none());
        // Too late: the oldest ones are missing, and the others are complete.
        (0..MOST as u64 + 10).for_each(|i| tells(&of(i)));
        frame();
        let all: Vec<_> = reader.collect();
        assert!(all.len() == MOST && all.iter().zip(10..).all(|(piece, i)| *piece == of(i)));
    }

    /// The range that a hand feels is rendered as it is, with the resonance of the shell reduced. What is above it is rendered by its
    /// course, and what does not change has none.
    #[test]
    fn the_wave_itself_is_rendered_and_the_course_of_its_high_part() {
        let of = |x: &dyn Fn(f32) -> f32, hz: f32| level(&renders(&wave(0.45, x), 0)[9600..], hz);
        for hz in [80.0, 120.0, 200.0, 300.0] {
            let all = of(&|t| 0.1 * sine(hz)(t), hz);
            assert!((0.07..0.18).contains(&all), "{hz} Hz: {all}");
        }
        assert!(of(&|t| 0.1 * sine(57.0)(t), 57.0) < 0.07 && of(&|t| 0.1 * sine(12.0)(t), 12.0) < 0.03);
        for hz in [80.0, 150.0, 250.0] {
            let rough = |t: f32| 0.3 * sine(1700.0)(t) * (1.0 + sine(hz)(t));
            assert!((0.12..0.50).contains(&of(&rough, hz)), "{hz} Hz: {}", of(&rough, hz));
        }
        assert!([80.0, 150.0, 250.0].iter().all(|hz| of(&|t| 0.3 * sine(1700.0)(t), *hz) < 0.01));
    }

    /// Hits over a noise that is even: they are further above it than in the sound.
    #[test]
    fn onsets_stand_out() {
        let mut dice = super::super::grain::Grains::new(4).dice;
        let noise: Vec<f32> = (0..(0.45 * FINE) as usize).map(|_| 2.0 * dice.roll() - 1.0).collect();
        let x: Vec<f32> = noise.iter().enumerate().map(|(i, x)| x * if i as f32 / FINE % 0.15 < 0.012 { 0.6 } else { 0.2 }).collect();
        let over = |of: &[f32]| {
            let db = felt::levels(of, 10);
            let [hits, rest] = [0..12, 60..140].map(|at| (1..3).map(|n| db[150 * n + at.start..150 * n + at.end].iter().copied().fold(f32::MIN, f32::max)).sum::<f32>() / 2.0);
            hits - rest
        };
        // The same without that step.
        let mut tone = Tone::new(CRASH);
        let mut v = Voice::new();
        pieces(0, &x).iter().for_each(|piece| v.takes(piece));
        v.fills(f64::from(x.len() as f32) * 4.0);
        let plain: Vec<f32> = (0..v.many as usize).flat_map(|i| {
            let y = tone.step(v.x[i]);
            [y / (tone.near / tone.far.max(1e-6)).powf(CRASH.stands).clamp(BY[0], BY[1]); TICK]
        }).collect();
        let [is, was] = [over(&renders(&x, 0)), over(&plain)];
        assert!(is > was + 3.0 && was > 3.0, "{is} {was}");
    }

    /// A sound that is known late begins at once, and is in time soon after that.
    #[test]
    fn a_sound_that_is_known_late_catches_up() {
        let hits = [0.0, 0.15, 0.30];
        let x = wave(0.45, |t| hits.iter().filter(|at| t >= **at).map(|at| 0.5 * sine(150.0)(t - at) * (-(t - at) / 0.010).exp()).sum());
        for late in [0, 1440, 2880] {
            let made = renders(&x, late);
            let peak = |from: f32, to: f32| {
                let range = (from * RATE) as usize..(to * RATE) as usize;
                let top = made[range.clone()].iter().fold(0.0f32, |top, x| top.max(x.abs()));
                range.clone().find(|i| made[*i].abs() > 0.4 * top).unwrap_or(range.end) as f32 / RATE
            };
            let was = late as f32 / RATE;
            assert!(peak(0.0, 0.05) < 0.008, "{late}");
            // On the time axis of the title, that of the output begins later.
            for at in [0.15, 0.30] {
                let is = peak(at - was - 0.03, at - was + 0.05) + was - at;
                let due = if late == 2880 && at < 0.2 { 0.0..0.012 } else { 0.0..0.007 };
                assert!(due.contains(&is), "{late}: the hit at {at} s is {is} s late");
            }
        }
    }

    #[test]
    fn the_output_stays_within_the_range_of_the_actuators() {
        assert!([0.0, 0.5, -0.7].iter().all(|x| bends(*x) == *x));
        assert!((0..400).map(|i| bends(i as f32 / 20.0)).is_sorted() && bends(20.0) <= 1.0 && bends(-20.0) >= -1.0);
    }

    /// Strength of a sound over 25 ms, as it is rendered.
    #[test]
    fn the_strength_is_known_before_it_is_rendered() {
        let x = wave(0.30, |t| if t < 0.15 { 0.2 } else { 0.5 } * sine(110.0)(t));
        let mut all = Sounds::new(CRASH, 4);
        pieces(96_000, &x).iter().for_each(|piece| all.takes(piece));
        let v = &mut all.voices[0];
        (v.plays, v.gains, v.to, all.time) = (true, [1.0; 2], [1.0; 2], 96_000.0);
        let [whole, first] = [280, 120].map(|ms| all.loudest(ms));
        let made = renders(&x, 0);
        assert!((bends(whole.peak) - made.iter().fold(0.0, |top: f32, x| top.max(x.abs()))).abs() < 0.05, "{whole:?}");
        let made = felt::levels(&made, 25);
        let most = |from: usize, to: usize| made[from..to].iter().copied().fold(f32::MIN, f32::max);
        assert!((whole.felt - most(0, 280)).abs() < 1.5 && (first.felt - most(0, 105)).abs() < 1.5, "{whole:?} {first:?}: {} {}", most(0, 280), most(0, 105));
        // The mean of a sine is two thirds of its peak.
        assert!((whole.heard - first.heard - 8.0).abs() < 1.0 && (first.heard + 17.9).abs() < 1.0, "{whole:?} {first:?}");
    }
}
