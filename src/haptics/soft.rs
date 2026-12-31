//! Processing of the title's haptics before they reach the actuators, depending on the option "Feel".
//!
//! "soft", "smooth" and "detailed": many of the title's sounds lie almost entirely above 250 Hz (steps, water, impacts,
//! handling a gun). There the actuators act as small loudspeakers: the signal is audible and felt as a fine vibration,
//! but not as a push. The part below a limit ([`FEELS`]) is therefore kept as it is. Of the part above it, only the
//! envelope is used, which becomes a push of its own.
//!
//! "raw": no processing here.
//!
//! "clear" ([`Clear`]): the title's waveforms are kept up to the frequency above which they are only audible, and no
//! low frequencies are added. A sound without a perceptible part, such as the metallic click of a magazine or a menu
//! sound, is replaced by a short tick at its onset. Some sounds stay raw (listed in level.rs) and bypass this. The
//! processing therefore takes place on the title's mixer thread, where its voices can still be told apart ([`Apart`]).

use super::shape::{Fits, Set, Shape, clean};
use super::starter::Thin;
use super::{FRAME, LOUDER};

/// Sample rate (frames per second).
const RATE: f32 = 48_000.0;
/// The feels "soft", "smooth", "detailed", "raw" and "clear" (`settings::haptics_feel`): up to which frequency (Hz) the
/// title's own waveforms are kept. None: the signal is not changed at this stage.
const FEELS: [Option<f32>; 5] = [Some(110.0), Some(180.0), Some(350.0), None, None];
/// Cutoff frequency of the envelope follower (Hz).
const COMES: f32 = 90.0;
/// Components of the envelope below this frequency (Hz) are removed, as they are not perceived as a push.
const STAYS: f32 = 25.0;
/// Gain of the push that is formed from the envelope.
const PUSH: f32 = 1.6;

// The feel "clear". All levels refer to the title's mix; the actuators receive ten times as much (`LOUDER`).
/// Cutoff frequency (Hz) for the title's own waveforms. If it is lower, a tap of 300 Hz loses its strength; if it is
/// higher, more of the signal is only audible, as from a loudspeaker. Calculated for 360 of the title's sounds: 8% of
/// them are louder than a quiet room (35 dB(A)) with the feel "raw", and 2% with this one, while they are felt as
/// strongly.
const UP_TO: f32 = 500.0;
/// Content above this frequency (Hz) counts as hiss.
const HISS: f32 = 600.0;
/// Frequency range of a tick (Hz): one and a half oscillations of about 200 Hz, like the title's own taps. Its gain
/// relative to the hiss, and the level at which it saturates, so that the tick of a small event stays small.
const TICK: [f32; 2] = [150.0, 320.0];
const STRONG: f32 = 2.5;
const SMALL: f32 = 0.05;
/// No tick is added where the title's signal has a perceptible part of its own: content from this frequency (Hz) up to
/// `UP_TO`, above the level that a hand perceives. If the hiss is this many times as loud as that part, the tick has
/// half its strength.
const OWN: f32 = 60.0;
const FELT: f32 = 0.004;
const BESIDE: f32 = 8.0;
/// Delay of a tick (frames; 4 ms). An impact begins with a crack before its push; within this time the push is
/// detected, and the tick is omitted.
const LATE: usize = 192;
/// Attack and release time constants (s) for the momentary level of the hiss, and for its average level.
const NOW: [f32; 2] = [0.0005, 0.010];
const RULE: [f32; 2] = [0.040, 0.100];
/// An onset is detected while the momentary level exceeds the average by this factor. Continuous hiss gives no tick.
const BEGINS: f32 = 2.0;

/// Second-order filter (biquad): coefficients, and the state per channel.
#[derive(Clone, Copy)]
pub(super) struct Filter {
    b: [f32; 3],
    a: [f32; 2],
    kept: [[f32; 2]; 2],
}

impl Filter {
    /// Low-pass filter with the cutoff frequency `hz`, or a high-pass filter if `above`. `q`: 0.707 gives a maximally
    /// flat response.
    pub(super) fn new(hz: f32, q: f32, above: bool) -> Self {
        let (sin, cos) = (std::f32::consts::TAU * hz / RATE).sin_cos();
        let (alpha, all) = (sin / (2.0 * q), 1.0 + sin / (2.0 * q));
        let (outer, middle) = if above { ((1.0 + cos) / 2.0, -(1.0 + cos)) } else { ((1.0 - cos) / 2.0, 1.0 - cos) };
        Self { b: [outer / all, middle / all, outer / all], a: [-2.0 * cos / all, (1.0 - alpha) / all], kept: [[0.0; 2]; 2] }
    }

    /// Peaking filter: boosts or cuts by `db` around `hz`; `q`: how narrow the band is.
    pub(super) fn hill(hz: f32, q: f32, db: f32) -> Self {
        let (sin, cos) = (std::f32::consts::TAU * hz / RATE).sin_cos();
        let (alpha, by) = (sin / (2.0 * q), 10.0f32.powf(db / 40.0));
        let all = 1.0 + alpha / by;
        Self { b: [(1.0 + alpha * by) / all, -2.0 * cos / all, (1.0 - alpha * by) / all], a: [-2.0 * cos / all, (1.0 - alpha / by) / all], kept: [[0.0; 2]; 2] }
    }

    /// Blocks the signal completely.
    pub(super) const NOTHING: Self = Self { b: [0.0; 3], a: [0.0; 2], kept: [[0.0; 2]; 2] };

    /// Takes over the coefficients of `new` and keeps its own state.
    pub(super) fn becomes(&mut self, new: Self) {
        (self.b, self.a) = (new.b, new.a);
    }

    /// Sets negligible values of the state to 0, as calculations with denormal numbers are slow. Returns whether the
    /// state is empty.
    pub(super) fn rest(&mut self) -> bool {
        let kept = self.kept.as_flattened_mut();
        kept.iter_mut().filter(|x| x.abs() < 1e-9).for_each(|x| *x = 0.0);
        kept.iter().all(|x| *x == 0.0)
    }

    pub(super) fn step(&mut self, side: usize, x: f32) -> f32 {
        let [one, two] = &mut self.kept[side];
        let y = self.b[0] * x + *one;
        *one = self.b[1] * x - self.a[0] * y + *two;
        *two = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// Filters of a softening feel: two low-pass stages for the part that is kept, two high-pass stages for the part above
/// it, the envelope follower for the latter, and the slow component of the envelope, which is removed.
struct Way {
    low: [Filter; 2],
    high: [Filter; 2],
    comes: Filter,
    stays: [f32; 2],
}

impl Way {
    fn new(hz: f32) -> Self {
        // Butterworth filters of the fourth order. The cutoff frequency of the high-pass is 1.5 times as high, so that
        // the part that is kept does not contribute to the envelope.
        let steep = |hz, above| [0.541_196, 1.306_563].map(|q| Filter::new(hz, q, above));
        Self { low: steep(hz, false), high: steep(1.5 * hz, true), comes: Filter::new(COMES, 0.707_107, false), stays: [0.0; 2] }
    }

    fn step(&mut self, side: usize, x: f32) -> f32 {
        let low = self.low.iter_mut().fold(x, |x, f| f.step(side, x));
        let comes = self.comes.step(side, self.high.iter_mut().fold(x, |x, f| f.step(side, x)).abs());
        let stays = &mut self.stays[side];
        *stays += (comes - *stays) * (std::f32::consts::TAU * STAYS / RATE);
        low + PUSH * (comes - *stays)
    }

    /// Sets negligible values of the state to 0, as calculations with denormal numbers are slow.
    fn rest(&mut self) {
        let clean = |x: &mut f32| if x.abs() < 1e-12 { *x = 0.0 };
        for f in self.low.iter_mut().chain(&mut self.high).chain([&mut self.comes]) {
            f.kept.as_flattened_mut().iter_mut().for_each(clean);
        }
        self.stays.iter_mut().for_each(clean);
    }
}

/// Smoothing coefficients per frame for two time constants (s): attack and release.
fn paces(seconds: [f32; 2]) -> [f32; 2] {
    seconds.map(|s| 1.0 - (-1.0 / (RATE * s)).exp())
}

fn follow(is: &mut f32, to: f32, [comes, goes]: [f32; 2]) {
    *is += (to - *is) * if to > *is { comes } else { goes };
}

/// The feel "clear": the title's own waveforms, and ticks where they have no perceptible part.
struct Clear {
    low: [Filter; 2],
    hiss: [Filter; 2],
    own: [Filter; 2],
    tick: [Filter; 2],
    now: [f32; 2],
    rule: [f32; 2],
    /// Per hand: momentary and average level of the hiss, and the level of the title's own perceptible part.
    loud: [f32; 2],
    usual: [f32; 2],
    said: [f32; 2],
    /// Delay line of the hiss, and the current position in it.
    late: [[f32; 2]; LATE],
    at: usize,
}

impl Clear {
    fn new() -> Self {
        const FLAT: f32 = 0.707_107;
        let steep = |hz, above| [0.541_196, 1.306_563].map(|q| Filter::new(hz, q, above));
        let between = |from, to| [Filter::new(from, FLAT, true), Filter::new(to, FLAT, false)];
        Self {
            low: steep(UP_TO, false), hiss: steep(HISS, true), own: between(OWN, UP_TO), tick: between(TICK[0], TICK[1]),
            now: paces(NOW), rule: paces(RULE), loud: [0.0; 2], usual: [0.0; 2], said: [0.0; 2], late: [[0.0; 2]; LATE], at: 0,
        }
    }

    fn step(&mut self, x: [f32; 2]) -> [f32; 2] {
        fn through(filters: &mut [Filter; 2], side: usize, x: f32) -> f32 {
            filters.iter_mut().fold(x, |x, f| f.step(side, x))
        }
        let late = &mut self.late[self.at];
        self.at = (self.at + 1) % LATE;
        [0, 1].map(|side| {
            let x = x[side];
            let hiss = std::mem::replace(&mut late[side], through(&mut self.hiss, side, x).abs());
            let (loud, usual, said) = (&mut self.loud[side], &mut self.usual[side], &mut self.said[side]);
            follow(loud, hiss, self.now);
            follow(said, through(&mut self.own, side, x).abs(), self.now);
            let goes_on = BEGINS * *usual / (*loud + 1e-9);
            let begins = (1.0 - goes_on * goes_on).max(0.0);
            follow(usual, *loud, self.rule);
            let (is, beside) = (*loud * *loud, BESIDE * (*said - FELT).max(0.0));
            let alone = is / (is + beside * beside + 1e-18);
            let small = 1.0 / (1.0 + is * (STRONG / SMALL) * (STRONG / SMALL)).sqrt();
            through(&mut self.low, side, x) + STRONG * through(&mut self.tick, side, hiss * begins * alone * small)
        })
    }

    /// Sets negligible values of the state to 0, as calculations with denormal numbers are slow.
    fn rest(&mut self) {
        let clean = |x: &mut f32| if x.abs() < 1e-12 { *x = 0.0 };
        for f in [&mut self.low, &mut self.hiss, &mut self.own, &mut self.tick].into_iter().flatten() {
            f.kept.as_flattened_mut().iter_mut().for_each(clean);
        }
        [&mut self.loud, &mut self.usual, &mut self.said].into_iter().flatten().for_each(clean);
    }

    /// Whether the delay line is empty.
    fn over(&self) -> bool {
        self.late.as_flattened().iter().all(|x| *x < 1e-7)
    }
}

/// Applies the feel "clear" to the title's mix, one frame of its mixer at a time, on the mixer thread. The voices that
/// stay raw are available twice: in the mix, and separately here. The mix without them is processed by [`Clear`]. The
/// raw ones are clipped by themselves, exactly as with the feel "raw": the sound of a door that closes is ten times as
/// loud as the actuators can reproduce, and any other way of limiting it changes its character. Among them, the voices
/// of a starting engine are kept separately, as they are thinned out first ([`Thin`]), depending on the option for
/// engine starts.
pub(super) struct Apart {
    /// Sum of the raw voices in the current frame, and of those of a starting engine; and whether there are any of
    /// each.
    raw: [[f32; 2]; FRAME],
    starts: [[f32; 2]; FRAME],
    any: [bool; 2],
    thin: Thin,
    clear: Clear,
    cut: Shape,
    /// Whether the filter is empty; and whether this feel was active in the previous frame.
    calm: bool,
    on: bool,
}

impl Apart {
    pub(super) fn new() -> Self {
        let none = [[0.0; 2]; FRAME];
        Self { raw: none, starts: none, any: [false; 2], thin: Thin::new(), clear: Clear::new(), cut: Shape::new(), calm: true, on: false }
    }

    /// Registers a voice that stays raw, as the title adds it to the mix: the samples with a gain that goes from `was`
    /// to `now`, left and right. `starts`: the voice belongs to a starting engine.
    pub(super) fn keep(&mut self, samples: &[f32; FRAME], now: [f32; 2], was: [f32; 2], starts: bool) {
        let grows = [0, 1].map(|side| (now[side] - was[side]) / FRAME as f32);
        for (i, (to, x)) in (1u16..).zip(if starts { &mut self.starts } else { &mut self.raw }.iter_mut().zip(samples)) {
            let i = f32::from(i);
            *to = [to[0] + x * (was[0] + grows[0] * i), to[1] + x * (was[1] + grows[1] * i)];
        }
        self.any[usize::from(starts)] = true;
    }

    /// Processes a complete frame of the title's mix and returns the result; None: unchanged. `on`: this feel is
    /// active; `strength`: configured strength of all haptics; `start`: configured strength of the effect for engine
    /// starts (starter.rs).
    pub(super) fn step(&mut self, [left, right]: [&[f32; FRAME]; 2], on: bool, strength: f32, start: f32) -> Option<[[f32; FRAME]; 2]> {
        let mut raw = if std::mem::take(&mut self.any[0]) { std::mem::replace(&mut self.raw, [[0.0; 2]; FRAME]) } else { [[0.0; 2]; FRAME] };
        let mut starts = if std::mem::take(&mut self.any[1]) { std::mem::replace(&mut self.starts, [[0.0; 2]; FRAME]) } else { [[0.0; 2]; FRAME] };
        let was = std::mem::replace(&mut self.on, on);
        if !on && !was {
            return None;
        }
        let mut rest: [[f32; 2]; FRAME] = std::array::from_fn(|i| [0, 1].map(|side| clean([left, right][side][i]) - clean(raw[i][side] + starts[i][side])));
        self.thin.step(&mut starts, super::RING.got(), start);
        raw.iter_mut().zip(&starts).for_each(|(raw, starts)| *raw = [0, 1].map(|side| raw[side] + starts[side]));
        // The rounding residue of a voice that was subtracted counts as silence.
        let silent = rest.as_flattened().iter().all(|x| x.abs() < 1e-6);
        if !(silent && self.calm) {
            let mut loudest = 0.0f32;
            for x in &mut rest {
                *x = self.clear.step(*x);
                loudest = loudest.max(x[0].abs()).max(x[1].abs());
            }
            self.clear.rest();
            self.calm = silent && loudest < 1e-7 && self.clear.over();
            if self.calm {
                self.clear = Clear::new();
            }
        }
        let gain = LOUDER * strength;
        if gain > 0.0 {
            self.cut.step(&mut raw, [0.0; 2], Set { gain, rumble: 0.0 });
            raw.as_flattened_mut().iter_mut().for_each(|x| *x /= gain);
        }
        let mut out = [0, 1].map(|side| std::array::from_fn(|i| rest[i][side] + raw[i][side]));
        if on != was {
            // The feel has changed since the previous frame: crossfade between the two.
            for (i, (l, r)) in left.iter().zip(right).enumerate() {
                let part = if on { i } else { FRAME - i } as f32 / FRAME as f32;
                out[0][i] = l + (out[0][i] - l) * part;
                out[1][i] = r + (out[1][i] - r) * part;
            }
        }
        if !on {
            *self = Self::new();
        }
        Some(out)
    }
}

/// The feel "clear" in [`FEELS`]. With it, the effects generated by the mod have another form as well.
pub(super) const ANEW: usize = 4;

pub(super) fn anew(feel: usize) -> bool {
    feel == ANEW
}

/// Whether this feel softens the signal.
pub(super) fn softens(feel: usize) -> bool {
    FEELS[feel.min(FEELS.len() - 1)].is_some()
}

pub(super) struct Soft {
    feel: usize,
    /// None: the signal is not changed.
    way: Option<Way>,
    /// Whether the filters are empty.
    calm: bool,
    /// The feel has just changed: the next block is faded in.
    fresh: bool,
}

impl Soft {
    pub(super) fn new(feel: usize) -> Self {
        let feel = feel.min(FEELS.len() - 1);
        Self { feel, way: FEELS[feel].map(Way::new), calm: true, fresh: false }
    }

    /// Processes a block of the title's haptics with this feel. If the feel has changed, this block is faded out and
    /// the next one is faded in.
    pub(super) fn step(&mut self, block: &mut [[f32; 2]], feel: usize) {
        let feel = feel.min(FEELS.len() - 1);
        let silent = block.iter().flatten().all(|x| *x == 0.0);
        if let Some(way) = &mut self.way && !(silent && self.calm) {
            let mut loudest = 0.0f32;
            for x in block.iter_mut() {
                *x = [way.step(0, x[0]), way.step(1, x[1])];
                loudest = loudest.max(x[0].abs()).max(x[1].abs());
            }
            way.rest();
            self.calm = silent && loudest < 1e-7;
            if self.calm {
                *way = Way::new(FEELS[self.feel].unwrap_or(RATE));
                block.fill([0.0; 2]);
            }
        }
        let n = block.len() as f32;
        if std::mem::take(&mut self.fresh) {
            (1..).zip(block.iter_mut()).for_each(|(i, x)| *x = x.map(|x| x * i as f32 / n));
        }
        if feel != self.feel {
            (1..).zip(block.iter_mut()).for_each(|(i, x)| *x = x.map(|x| x * (1.0 - i as f32 / n)));
            *self = Self { fresh: true, ..Self::new(feel) };
        }
    }

    /// How levels beyond the range of the actuators are handled. Clipping would add a buzz to a softened signal again.
    pub(super) fn fits(&self) -> Fits {
        if anew(self.feel) {
            Fits::Quick
        } else if self.way.is_some() {
            Fits::Whole
        } else {
            Fits::Cut
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAW: usize = 3;

    /// Pseudorandom numbers from -0.5 to 0.5.
    fn dice() -> impl FnMut() -> f32 {
        let mut dice = 7u32;
        move || {
            dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            dice as f32 / u32::MAX as f32 - 0.5
        }
    }

    /// The signal without its content below `hz`.
    fn only_above(of: &[[f32; 2]], hz: f32) -> Vec<[f32; 2]> {
        let mut f = [0.541_196, 1.306_563].map(|q| Filter::new(hz, q, true));
        of.iter().map(|x| [0, 1].map(|side| f.iter_mut().fold(x[side], |x, f| f.step(side, x)))).collect()
    }

    /// A metallic click at the time `at` (s) with the peak level `loud`: about 3 ms long, with hardly any content below
    /// 1500 Hz.
    fn click(seconds: f32, at: f32, loud: f32) -> Vec<[f32; 2]> {
        let mut dice = dice();
        let raw: Vec<[f32; 2]> = (0..(seconds * RATE) as usize)
            .map(|i| { let t = i as f32 / RATE - at; [if t < 0.0 { 0.0 } else { dice() * (-t / 0.0015).exp() }; 2] })
            .collect();
        let made = only_above(&raw, 1500.0);
        let top = peak(&made);
        made.iter().map(|x| x.map(|x| x * loud / top)).collect()
    }

    /// First and last time (ms) at which the signal exceeds a tenth of its peak.
    fn lasts(of: &[[f32; 2]]) -> [f32; 2] {
        let over = |x: &[f32; 2]| x[0].abs() > 0.1 * peak(of);
        [of.iter().position(over).unwrap(), of.iter().rposition(over).unwrap()].map(|i| i as f32 * 1000.0 / RATE)
    }

    /// The feel "clear" applied to the title's mix in frames of its mixer. `raw`: a voice in the mix that stays raw.
    fn mixed(of: &[[f32; 2]], raw: &[f32]) -> Vec<[f32; 2]> {
        let mut apart = Apart::new();
        apart.step([&[0.0; FRAME]; 2], true, 1.0, 1.0);
        let mut out = vec![];
        for (n, frame) in of.chunks(FRAME).enumerate() {
            if let Some(raw) = raw.get(n * FRAME..(n + 1) * FRAME) {
                apart.keep(raw.try_into().unwrap(), [1.0; 2], [1.0; 2], false);
            }
            let [left, right] = [0, 1].map(|side| std::array::from_fn(|i| frame.get(i).map_or(0.0, |x| x[side])));
            let [left, right] = apart.step([&left, &right], true, 1.0, 1.0).unwrap();
            out.extend(left.into_iter().zip(right).map(|(l, r)| [l, r]));
        }
        out.truncate(of.len());
        out
    }

    fn felt(of: &[[f32; 2]], n: usize, feel: usize) -> Vec<[f32; 2]> {
        if anew(feel) {
            return mixed(of, &[]);
        }
        let (mut soft, mut out) = (Soft::new(feel), of.to_vec());
        out.chunks_mut(n).for_each(|block| soft.step(block, feel));
        out
    }

    fn tone(hz: f32, seconds: f32) -> Vec<[f32; 2]> {
        (0..(seconds * RATE) as usize).map(|i| [0.5 * (std::f32::consts::TAU * hz * i as f32 / RATE).sin(); 2]).collect()
    }

    fn peak(of: &[[f32; 2]]) -> f32 {
        of.iter().flatten().fold(0.0, |l, x| l.max(x.abs()))
    }

    /// Share of the energy above `hz`, measured with a steep filter.
    fn above(of: &[[f32; 2]], hz: f32) -> f32 {
        let mut f = [0.541_196, 1.306_563].map(|q| Filter::new(hz, q, true));
        let (mut high, mut all) = (0.0, 0.0);
        for x in of {
            let y = f.iter_mut().fold(x[0], |x, f| f.step(0, x));
            (high, all) = (high + y * y, all + x[0] * x[0]);
        }
        high / all
    }

    #[test]
    fn what_is_low_stays_and_a_steady_high_tone_goes() {
        for feel in 0..3 {
            assert!((peak(&felt(&tone(50.0, 0.5), 480, feel)[12_000..]) - 0.5).abs() < 0.02, "{feel}");
            assert!(peak(&felt(&tone(1500.0, 0.5), 480, feel)[12_000..]) < 0.02, "{feel}");
        }
        assert_eq!(felt(&tone(1500.0, 0.1), 480, RAW), tone(1500.0, 0.1), "as it is");
    }

    /// Short bursts of noise with almost no low frequencies, as in the title's sounds for steps and impacts.
    #[test]
    fn a_hiss_that_comes_and_goes_becomes_a_push() {
        let mut dice = 7u32;
        let hiss: Vec<[f32; 2]> = (0..24_000)
            .map(|i| {
                dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let t = (i % 12_000) as f32 / RATE;
                [(dice as f32 / u32::MAX as f32 - 0.5) * (-t / 0.02).exp(); 2]
            })
            .collect();
        let out = felt(&hiss, 480, 1);
        assert!(above(&hiss, 250.0) > 0.9 && above(&out, 250.0) < 0.03, "{} {}", above(&hiss, 250.0), above(&out, 250.0));
        assert!(peak(&out) > 0.08, "{}", peak(&out));
    }

    /// With the feel "clear", the perceptible part of the title's signal keeps its waveform, and nothing is added below
    /// or above it.
    #[test]
    fn the_titles_own_waves_stay_as_they_are() {
        for hz in [30.0, 60.0, 120.0, 250.0] {
            let (of, out) = (tone(hz, 0.4), felt(&tone(hz, 0.4), 480, ANEW));
            // The low-pass filter delays the signal by about 1 ms.
            let off = (20..80).map(|late| (9600..14_400).map(|i| (out[i][0] - of[i - late][0]).abs()).fold(0.0, f32::max)).fold(9.0, f32::min);
            assert!(off < 0.012, "{hz} Hz: {off}");
        }
        let tap: Vec<[f32; 2]> = (0..4800).map(|i| { let t = i as f32 / RATE; [0.04 * (std::f32::consts::TAU * 300.0 * t).sin() * (-t / 0.004).exp(); 2] }).collect();
        let [from, to] = [felt(&tap, 480, RAW), felt(&tap, 480, ANEW)].map(|x| { let [a, b] = lasts(&x); (peak(&x), b - a) });
        assert!(to.0 > 0.85 * from.0 && (to.1 - from.1).abs() < 2.0, "a tap of 300 Hz stays a tap: {from:?} {to:?}");
        assert!(peak(&felt(&tone(1500.0, 0.5), 480, ANEW)[12_000..]) < 0.007, "what is only heard is gone");
    }

    #[test]
    fn an_imperceptible_click_becomes_a_short_tick() {
        let of = click(0.2, 0.05, 0.02);
        let out = felt(&of, 480, ANEW);
        let [from, to] = lasts(&out);
        println!("{:.4} high, {from:.1} to {to:.1} ms, {:.2} above 400 Hz, {:.2} above 100", peak(&out), above(&out, 400.0), above(&out, 100.0));
        assert!((0.004..0.03).contains(&peak(&out)) && from > 53.0 && from < 58.0 && to - from < 16.0, "{} {from} {to}", peak(&out));
        assert!(above(&out, 400.0) < 0.12 && above(&out, 100.0) > 0.85);
        // If the click is ten times as loud, the tick is not ten times as strong, and remains small.
        let loud = peak(&felt(&click(0.2, 0.05, 0.2), 480, ANEW));
        assert!(loud > 1.2 * peak(&out) && loud < 0.04, "{loud}");
        // Two clicks give two ticks, and each hand is processed separately.
        let two: Vec<[f32; 2]> = click(0.2, 0.05, 0.02).iter().zip(click(0.2, 0.11, 0.02)).map(|(a, b)| [a[0] + b[0], 0.0]).collect();
        let two = felt(&two, 480, ANEW);
        let top = |from: usize, to: usize| peak(&two[from * 48..to * 48]);
        println!("{:.4}, {:.4} between them, {:.4}", top(50, 70), top(80, 110), top(110, 130));
        assert!(top(110, 130) > 0.6 * top(50, 70) && top(80, 110) < 0.05 * top(50, 70) && two.iter().all(|x| x[1] == 0.0));
    }

    /// An impact, whose crack comes 3 ms before its push.
    #[test]
    fn what_has_something_to_feel_gets_no_tick() {
        let push = |i: usize| { let t = i as f32 / RATE - 0.053; if t < 0.0 { 0.0 } else { 0.08 * (std::f32::consts::TAU * 110.0 * t).sin() * (-t / 0.02).exp() } };
        let blow: Vec<[f32; 2]> = click(0.2, 0.05, 0.15).iter().enumerate().map(|(i, x)| x.map(|x| x + push(i))).collect();
        let alone: Vec<[f32; 2]> = (0..blow.len()).map(|i| [push(i); 2]).collect();
        let [out, own] = [blow, alone].map(|x| felt(&x, 480, ANEW));
        let more = out.iter().zip(&own).map(|(a, b)| (a[0] - b[0]).abs()).fold(0.0, f32::max);
        assert!(more < 0.08 * peak(&own), "{more} beside {}", peak(&own));
    }

    #[test]
    fn what_hisses_on_gives_nothing() {
        let mut dice = dice();
        let raw: Vec<[f32; 2]> = (0..48_000).map(|_| [0.05 * dice(); 2]).collect();
        let out = felt(&only_above(&raw, 1500.0), 480, ANEW);
        let rms = |of: &[[f32; 2]]| (of.iter().map(|x| x[0] * x[0]).sum::<f32>() / of.len() as f32).sqrt();
        println!("as it begins {:.5}, then {:.5}", rms(&out[..1200]), rms(&out[9600..]));
        assert!(rms(&out[9600..]) < 0.08 * rms(&out[..1200]));
    }

    #[test]
    fn the_blocks_do_not_matter_and_it_ends_in_silence() {
        let of: Vec<[f32; 2]> = tone(70.0, 0.2).into_iter().zip(tone(900.0, 0.2)).map(|(a, b)| [a[0], b[0] * a[0]]).collect();
        let whole = felt(&of, 480, 1);
        for n in [1, 37, 4800] {
            assert!(felt(&of, n, 1).iter().flatten().zip(whole.iter().flatten()).all(|(a, b)| (a - b).abs() < 1e-5), "{n}");
        }
        let mut soft = Soft::new(1);
        soft.step(&mut of.clone(), 1);
        let last = (0..200).filter(|_| { let mut b = [[0.0; 2]; 480]; soft.step(&mut b, 1); peak(&b) > 0.0 }).count();
        assert!(last < 40 && soft.calm, "{last}");
        // The feel "clear": a click at the end of a frame gives a tick in the next one; after that, the output is
        // exactly 0.
        let mut of = click(0.05, 0.0035, 0.02);
        of.truncate(FRAME);
        of.resize(200 * FRAME, [0.0; 2]);
        let out = mixed(&of, &[]);
        assert!(peak(&out[FRAME..]) > 0.004 && peak(&out[80 * FRAME..]) == 0.0, "{} {}", peak(&out[FRAME..]), peak(&out[80 * FRAME..]));
    }

    /// A starting engine, 57 Hz with a smaller part at 190 Hz, and a shot with the same waveform. The option for engine
    /// starts affects only the engine; at 0 the engine is as raw as the shot.
    #[test]
    fn what_starts_is_thinner_and_a_shot_is_not() {
        let hz = |hz: f32, i: usize| (std::f32::consts::TAU * hz * i as f32 / RATE).sin();
        let of = |starts: bool, start: f32| -> [f32; 2] {
            let mut apart = Apart::new();
            apart.step([&[0.0; FRAME]; 2], true, 1.0, start);
            let mut out = vec![];
            for n in 0..120 {
                let is: [f32; FRAME] = std::array::from_fn(|i| 0.05 * hz(57.0, n * FRAME + i) + 0.01 * hz(190.0, n * FRAME + i));
                apart.keep(&is, [1.0; 2], [1.0; 2], starts);
                out.extend(apart.step([&is, &is], true, 1.0, start).unwrap()[0]);
            }
            // Amplitude at both frequencies, over 100 ms.
            let late = &out[out.len() - 4800..];
            [57.0, 190.0].map(|high| {
                let [a, b] = [0.0, 0.25].map(|turn| late.iter().enumerate().map(|(i, x)| x * (std::f32::consts::TAU * (high * i as f32 / RATE + turn)).sin()).sum::<f32>());
                a.hypot(b) / 2400.0
            })
        };
        let [shot, off, half, whole] = [of(false, 1.0), of(true, 0.0), of(true, 0.5), of(true, 1.0)];
        assert_eq!(shot, off);
        assert!((shot[0] - 0.05).abs() < 0.004 && (shot[1] - 0.01).abs() < 0.002, "{shot:?}");
        assert!(half[0] < 0.6 * off[0] && whole[0] < 0.30 * off[0] && half[1] > 1.3 * off[1] && whole[1] > 1.9 * off[1], "{off:?} {half:?} {whole:?}");
    }

    /// A shot that stays raw, together with another sound: each is processed in its own way, without affecting the
    /// other.
    #[test]
    fn what_stays_raw_goes_round_the_filter() {
        let mut dice = dice();
        // Loud, with noise far above the perceptible range; at the actuators three times as much as they can reproduce.
        let shot: Vec<f32> = (0..40 * FRAME).map(|i| { let t = i as f32 / RATE; (0.3 * (std::f32::consts::TAU * 90.0 * t).sin() + 0.2 * dice()) * (-t / 0.05).exp() }).collect();
        let rest = click(0.25, 0.1, 0.05);
        let all: Vec<[f32; 2]> = shot.iter().zip(&rest).map(|(s, r)| r.map(|r| r + s)).collect();
        let (out, alone) = (mixed(&all, &shot), mixed(&rest[..all.len()], &[]));
        let mut raw: Vec<[f32; 2]> = shot.iter().map(|x| [*x; 2]).collect();
        let mut shape = Shape::new();
        shape.step(&mut [[0.0; 2]; FRAME], [0.0; 2], Set { gain: LOUDER, rumble: 0.0 });
        raw.chunks_mut(FRAME).for_each(|block| shape.step(block, [0.0; 2], Set { gain: LOUDER, rumble: 0.0 }));
        let off = out.iter().zip(alone.iter().zip(&raw)).map(|(o, (a, r))| (o[0] - a[0] - r[0] / LOUDER).abs()).fold(0.0, f32::max);
        assert!(off < 1e-5 && (peak(&raw) - 1.0).abs() < 1e-6, "{off} {}", peak(&raw));
        // If the shot does not bypass the filter, the result is different.
        assert!(peak(&mixed(&all, &[])) > 1.5 * peak(&out));
    }

    #[test]
    fn the_feel_clear_begins_and_ends_without_a_step_and_invalid_values_are_silence() {
        let of = tone(60.0, 0.64);
        let (mut apart, mut out) = (Apart::new(), vec![]);
        for (n, frame) in of.as_chunks::<FRAME>().0.iter().enumerate() {
            let is: [[f32; FRAME]; 2] = [0, 1].map(|side| frame.map(|x| x[side]));
            let made = apart.step([&is[0], &is[1]], (40..80).contains(&n), 1.0, 1.0);
            assert_eq!(made.is_some(), (40..=80).contains(&n), "{n}");
            out.extend(made.map_or(is[0], |m| m[0]).map(|x| [x; 2]));
        }
        let steepest = out.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
        assert!(steepest < 0.008, "{steepest}");
        // NaN and infinity count as silence, and the frames after them are not affected.
        apart.step([&[f32::NAN; FRAME], &[f32::INFINITY; FRAME]], true, 1.0, 1.0);
        for starts in [false, true] {
            apart.keep(&[f32::NAN; FRAME], [1.0; 2], [1.0; 2], starts);
        }
        let after = (0..20).map(|_| apart.step([&[0.1; FRAME]; 2], true, 1.0, 1.0).unwrap()[1][FRAME - 1]).next_back().unwrap();
        assert!((after - 0.1).abs() < 0.001, "{after}");
        // At a strength of 0, the output stays finite as well.
        assert!(apart.step([&[0.1; FRAME]; 2], true, 0.0, 1.0).unwrap()[0].iter().all(|x| x.is_finite()));
    }

    #[test]
    fn another_feel_comes_in_softly() {
        let of = tone(60.0, 0.4);
        for (from, to) in [(1, RAW), (RAW, 0), (2, 1), (RAW, ANEW), (ANEW, 1), (ANEW, RAW)] {
            let (mut soft, mut out) = (Soft::new(from), of.clone());
            for (i, block) in out.chunks_mut(480).enumerate() {
                soft.step(block, if i < 15 { from } else { to });
            }
            let steepest = out.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
            assert!(steepest < 0.008 && (peak(&out[14_400..]) - 0.5).abs() < 0.02, "{from} {to}: {steepest}");
            assert_eq!(soft.fits(), if to == RAW { Fits::Cut } else if to == ANEW { Fits::Quick } else { Fits::Whole });
        }
    }
}
