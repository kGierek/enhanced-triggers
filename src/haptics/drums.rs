//! Detection of the strokes of a bass drum or of a deep electronic bass in music (clubs.rs): neither the melody nor
//! sustained sounds, nor any other drum.
//!
//! A stroke is detected where the energy of the low band (45 to 130 Hz) rises to more than twice its previous value
//! within 10 ms, by a considerable part of the energy of the strongest stroke of the last seconds. So a stroke is found
//! while a bass line or the previous stroke still sounds, and the soft notes of a bass line are none.
//!
//! The voices of the music are decoded 100 ms ahead of the title's mixer (ahead.rs), so a stroke is known before it is
//! heard.

use super::ahead::{self, FOURTH};
use super::rain::RATE;
use super::scenes::Split;

/// Number of samples in one analysis window (at 12 kHz), and its length (s): 1.33 ms. Number of windows that are kept.
const LOOK: usize = 16;
const SECONDS: f32 = LOOK as f32 * FOURTH as f32 / RATE;
const KEPT: usize = 64;

/// Criteria for a stroke: number of windows over which the energy is averaged, so that they contain a whole period;
/// minimum ratio of the energy (mean square) to that of the earlier windows in the range `BEFORE`; its minimum rise, as
/// a share of that of the loudest level; minimum level (root mean square); minimum share of the loudest level of the
/// last seconds; and minimum ratio to the level of the whole music, which excludes a quiet bass line.
const LOOKS: usize = 8;
const TIMES: f32 = 2.2;
const BEFORE: [usize; 2] = [8, 40];
const GROWS: f32 = 0.15;
const FROM: f32 = 0.020;
const BESIDE: f32 = 0.55;
const OF_ALL: f32 = 0.60;
/// Limits of the low band (Hz).
const LOW: [f32; 2] = [45.0, 130.0];
/// Number of windows in which a stroke reaches its peak after its detection, number of windows between its start and
/// its detection, and minimum distance between two strokes (windows).
const RISES: u64 = 9;
const SEEN: u64 = 2;
const RESTS: u64 = 75;
/// Half-life of the loudest level (s), and time constant of the level of the whole music (s).
const HALF: f32 = 6.0;
const ALL: f32 = 2.0;
/// Below this energy (mean square) for `PAUSE` windows there is no music. For `BEGINS` windows after it has started
/// again no stroke is reported, as every sound begins with a rise then.
const SILENCE: f32 = 1e-8;
const PAUSE: u64 = 750;
const BEGINS: u64 = 225;

/// A stroke of a drum.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Drum {
    /// Its time (frames of the ring), up to 60 ms ahead.
    pub(super) at: u64,
    /// Its strength relative to the hardest stroke of the last seconds (0 to 1).
    pub(super) hard: f32,
}

/// The low band of the music.
struct Part {
    /// Energy in each window (mean square), and its average over the latest windows.
    is: [f32; KEPT],
    sums: [f32; KEPT],
    loudest: f32,
    /// A possible stroke: the window of its detection, and its highest level so far. And the window of the last stroke.
    maybe: Option<(u64, f32)>,
    last: Option<u64>,
}

impl Part {
    const fn new() -> Self {
        Self { is: [0.0; KEPT], sums: [0.0; KEPT], loudest: 0.0, maybe: None, last: None }
    }

    /// Processes window `n`. `all`: level of the whole music; `goes_on`: whether it has been playing for a while.
    /// Returns a stroke: the window in which it began, and its strength.
    fn step(&mut self, n: u64, is: f32, all: f32, goes_on: bool) -> Option<(u64, f32)> {
        let at = |ago: usize| (n as usize).wrapping_sub(ago) % KEPT;
        self.is[at(0)] = is;
        let sum = (0..LOOKS).map(|i| self.is[at(i)]).sum::<f32>() / LOOKS as f32;
        self.sums[at(0)] = sum;
        let loud = sum.sqrt();
        self.loudest = (self.loudest * 0.5f32.powf(SECONDS / HALF)).max(loud);
        if !goes_on {
            self.maybe = None;
            return None;
        }
        if self.maybe.is_none() && loud > FROM && self.last.is_none_or(|last| n - last > RESTS) {
            let before = (BEFORE[0]..=BEFORE[1]).fold(0.0f32, |top, ago| top.max(self.sums[at(ago)]));
            self.maybe = (sum > TIMES * before && sum - before > GROWS * self.loudest * self.loudest).then_some((n, loud));
        }
        let (since, top) = self.maybe?;
        let top = top.max(loud);
        self.maybe = Some((since, top));
        if n - since < RISES {
            return None;
        }
        self.maybe = None;
        let hard = top / self.loudest.max(top);
        (hard >= BESIDE && top >= OF_ALL * all).then(|| { self.last = Some(since); (since - SEEN, hard) })
    }
}

/// Detects the strokes. Used on the sound thread.
pub(super) struct Drums {
    /// The next sample of the music (12 kHz), and the one with which the first window began.
    next: u64,
    from: u64,
    split: [Split; 2],
    /// The current window: sums of the squares in the low band and in the whole signal.
    look: [f32; 2],
    in_it: usize,
    n: u64,
    part: Part,
    all: f32,
    /// Number of consecutive windows without music, and the window up to which the music counts as starting.
    quiet: u64,
    begins: u64,
    waits: [Option<Drum>; 4],
}

impl Drums {
    pub(super) fn new() -> Self {
        Self { next: 0, from: 0, split: [Split::at(LOW[0]), Split::at(LOW[1])], look: [0.0; 2], in_it: 0, n: 0, part: Part::new(), all: 0.0, quiet: PAUSE, begins: 0, waits: [None; 4] }
    }

    /// For samples that are passed to [`Self::step`]: the first one is at this time (frames of the ring).
    pub(super) fn from(at: u64) -> Self {
        Self { from: at / FOURTH, ..Self::new() }
    }

    /// Whether music has been playing for a while.
    pub(super) fn plays(&self) -> bool {
        self.n > self.begins && self.quiet < PAUSE
    }

    /// Level of the low band (root mean square) at this time (frames of the ring). None: it is not analysed yet, or no
    /// longer kept.
    pub(super) fn bass(&self, at: u64) -> Option<f32> {
        let n = (at / FOURTH).checked_sub(self.from)? / LOOK as u64;
        (n < self.n && self.n - n <= KEPT as u64).then(|| self.part.sums[n as usize % KEPT].sqrt())
    }

    /// Processes all new samples of the music.
    pub(super) fn listens(&mut self) {
        let mut next = self.next;
        let mut some = [0.0f32; 512];
        let mut n = 0;
        let anew = ahead::music(&mut next, |x| if n < some.len() { some[n] = x; n += 1; });
        if anew {
            *self = Self { next, from: next, ..Self::new() };
            return;
        }
        for x in &some[..n] {
            self.step(*x);
        }
        self.next = next;
    }

    /// Processes one sample.
    pub(super) fn step(&mut self, x: f32) {
        let x = if x.is_finite() { x } else { 0.0 };
        let low = { let [_, above] = self.split[0].step(x); self.split[1].step(above)[0] };
        self.look = [self.look[0] + low * low, self.look[1] + x * x];
        self.in_it += 1;
        if self.in_it < LOOK {
            return;
        }
        let look = std::mem::take(&mut self.look).map(|sum| sum / LOOK as f32);
        self.in_it = 0;
        self.all += (look[1] - self.all) * SECONDS / ALL;
        if look[1] < SILENCE {
            self.quiet += 1;
        } else if std::mem::take(&mut self.quiet) >= PAUSE {
            self.begins = self.n + BEGINS;
        }
        let goes_on = self.n >= self.begins && self.quiet < PAUSE;
        if let Some((look, hard)) = self.part.step(self.n, look[0], self.all.sqrt(), goes_on) && let Some(to) = self.waits.iter_mut().find(|w| w.is_none()) {
            *to = Some(Drum { at: (self.from + look * LOOK as u64) * FOURTH, hard });
        }
        self.n += 1;
    }

    /// The next stroke before this time (frames of the ring).
    pub(super) fn next(&mut self, until: u64) -> Option<Drum> {
        self.waits.iter_mut().filter(|w| w.is_some_and(|d| d.at < until)).min_by_key(|w| w.map(|d| d.at))?.take()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::ahead::tests::{Player, done, title};
    use super::super::heard::What;
    use super::super::{FRAME, RING};
    use super::*;

    fn hiss(dice: &mut u32) -> f32 {
        *dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *dice as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
    fn tone(hz: f32, t: f32) -> f32 {
        (std::f32::consts::TAU * hz * t).sin()
    }
    fn dies(t: f32, in_ms: f32) -> f32 {
        if t < 0.0 { 0.0 } else { (-t * 1000.0 / in_ms).exp() }
    }

    /// Test music with 96 beats per minute, by its length (s) and its sampling rate (Hz): a bass drum on the first and
    /// third beat, a snare on the others, a hi-hat in between; a continuous bass, a voice and an organ. `drums` and
    /// `rest`: levels of the two parts.
    pub(crate) const BEAT: f32 = 0.625;
    pub(crate) fn tune(seconds: f32, rate: f32, drums: f32, rest: f32) -> Vec<f32> {
        // The noise has the same energy in each band at every sampling rate.
        let (mut dice, wide) = (7u32, (rate / 12_000.0).sqrt());
        let hiss = |dice: &mut u32| wide * hiss(dice);
        (0..(seconds * rate) as usize).map(|i| {
            let t = i as f32 / rate;
            let (beat, on) = ((t / BEAT) as u32, t % BEAT);
            let bass = if beat % 2 == 0 { 0.9 * tone(52.0 + 60.0 * dies(on, 12.0), on) * dies(on, 90.0) + 0.2 * hiss(&mut dice) * dies(on, 3.0) } else { 0.0 };
            let snare = if beat % 2 == 1 { (0.35 * tone(190.0, on) + 0.45 * hiss(&mut dice)) * dies(on, 45.0) } else { 0.0 };
            let hat = 0.10 * hiss(&mut dice) * dies(t % (BEAT / 2.0), 12.0);
            let low = 0.16 * tone([55.0, 65.4, 73.4, 49.0][(t / BEAT) as usize % 4], t) * (on / 0.03).min(1.0);
            let voice = 0.2 * (tone(440.0, t) + 0.6 * tone(880.0, t) + 0.3 * tone(1760.0, t)) * (t % 0.8 / 0.05).min(1.0) * ((0.8 - t % 0.8) / 0.1).min(1.0);
            0.5 * (drums * (bass + snare + hat) + rest * (low + voice + 0.1 * tone(262.0, t)))
        }).collect()
    }

    fn found(of: &[f32]) -> Vec<(f32, Drum)> {
        let (mut drums, mut all) = (Drums::new(), Vec::new());
        for (i, x) in of.iter().enumerate() {
            drums.step(*x);
            while let Some(d) = drums.next(u64::MAX) {
                all.push((i as f32 / 12_000.0 - d.at as f32 / RATE, d));
            }
        }
        all
    }

    #[test]
    fn each_bass_drum_is_found_and_nothing_else() {
        let all = found(&tune(20.0, 12_000.0, 1.0, 1.0));
        // Every second beat. The first stroke coincides with the start of the music.
        let beats = (20.0 / BEAT / 2.0) as usize;
        assert!((beats - 1..=beats).contains(&all.len()), "{} of {beats}: {all:?}", all.len());
        for (late, d) in &all {
            let at = d.at as f32 / RATE;
            let beat = (at / BEAT).round();
            assert!((at - beat * BEAT).abs() < 0.006 && beat as u32 % 2 == 0 && d.hard > 0.85, "{d:?}: beat {beat}, {:.1} ms off", (at - beat * BEAT) * 1000.0);
            assert!(*late < 0.018, "known {late} s after it");
        }
        // Drums alone, with silence between the strokes.
        let alone = found(&tune(20.0, 12_000.0, 1.0, 0.0).iter().enumerate().map(|(i, x)| if (i as f32 / 12_000.0) % BEAT < 0.3 { *x } else { 0.0 }).collect::<Vec<_>>());
        assert!((beats - 1..=beats).contains(&alone.len()), "{} of {beats}", alone.len());
        // Music that starts at full level: its start is not a stroke, but its beats are.
        let late = found(&[vec![0.0; 30_000], tune(6.0, 12_000.0, 1.0, 1.0)[3000..].to_vec()].concat());
        assert!((4..=5).contains(&late.len()) && late[0].1.at as f32 / RATE > 2.8, "{late:?}");
        // Softer strokes between hard ones are weaker, and very soft ones are omitted.
        let soft = |by: f32| found(&tune(12.0, 12_000.0, 1.0, 1.0).iter().enumerate().map(|(i, x)| if (i as f32 / 12_000.0 / BEAT) as u32 % 4 == 2 { by * x } else { *x }).collect::<Vec<_>>());
        let of = |all: &[(f32, Drum)]| all.iter().map(|d| d.1.hard).fold(1.0f32, f32::min);
        assert!((0.55..0.85).contains(&of(&soft(0.7))) && of(&soft(0.2)) > 0.8, "{} {}", of(&soft(0.7)), of(&soft(0.2)));
    }

    #[test]
    fn a_tune_without_drums_has_none() {
        assert_eq!(found(&tune(20.0, 12_000.0, 0.0, 1.0)), []);
        // An organ, wind, silence, and invalid samples.
        assert_eq!(found(&(0..120_000).map(|i| 0.2 * tone(110.0, i as f32 / 12_000.0)).collect::<Vec<_>>()), []);
        let mut dice = 3u32;
        assert_eq!(found(&(0..120_000).map(|_| 0.2 * hiss(&mut dice)).collect::<Vec<_>>()), []);
        assert_eq!((found(&[0.0; 40_000]), found(&[f32::NAN; 40_000])), (vec![], vec![]));
    }

    /// With the title's voices: a stroke is known before it is heard.
    #[test]
    fn it_is_known_before_it_is_heard() {
        let _title = title();
        // The drums are one voice, the rest is another one with two channels.
        let rest: Vec<f32> = tune(6.0, 48_000.0, 0.0, 1.0).iter().flat_map(|x| [*x; 2]).collect();
        let mut voices = [Player::one(81, What::Bank(4712), tune(6.0, 48_000.0, 1.0, 0.0)), Player::new(82, What::Bank(4712), rest, 2, 1.0)];
        done(0);
        (0..4).for_each(|_| music_done());
        let (from, mut drums, mut all) = (RING.got(), Drums::new(), Vec::new());
        for _ in 0..(5.8 * RATE / FRAME as f32) as usize {
            voices.iter_mut().for_each(|v| { v.sings([0.8; 2]); });
            music_done();
            drums.listens();
            while let Some(d) = drums.next(u64::MAX) {
                all.push(((d.at as f32 - RING.got() as f32) / 48.0, d));
            }
        }
        done(0);
        assert!((3..=5).contains(&all.len()), "{all:?}");
        for (sooner, d) in all {
            let at = (d.at - from) as f32 / RATE;
            assert!((at - (at / BEAT).round() * BEAT).abs() < 0.007 && (at / BEAT).round() as u32 % 2 == 0, "{at}: {d:?}");
            assert!(sooner > 45.0, "{sooner} ms");
        }
        // The music has ended, and other music follows: nothing is left of the first.
        let was = drums.n;
        (0..20).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
        drums.listens();
        assert!(was > 0 && drums.n == 0 && drums.next(u64::MAX).is_none());
    }

    /// Ends a frame of the mixer in which the music is analysed.
    fn music_done() {
        ahead::frame([0, 2, 0], false);
        RING.push(&[0.0; FRAME], &[0.0; FRAME]);
    }
}
