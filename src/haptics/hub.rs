//! Haptics of a bicycle in the grips: the freewheel of its hub, and its bell. src/cycle.rs reports both.
//!
//! - The freewheel: while the bicycle rolls and the feet are still, the pawls click over the teeth of the hub. Each click
//!   is one dry grain that has decayed before the next one. The title plays 40 to 90 clicks per second, which begin as the
//!   feet stop and become fewer as the bicycle slows down. Each of them is found in its sound and rendered. The hands
//!   separate only about 25 per second: while the clicks are fast, only every third one has the full level, so that they
//!   do not merge into a hum.
//! - For a bicycle without that sound the clicks are generated as soon as the script reports that it coasts, at a rate by
//!   the speed that stays within what the hands can separate. Their position is advanced by the audio clock, so they are
//!   regular at any frame rate.
//! - The bell: the lever under the left thumb, then two rings of three strokes of the hammer. Once for each press.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};

use super::ahead::{Look, Reader, Told};
use super::grain::{Grains, Shape::*};
use super::heard::What;
use super::listen::Tap;
use super::rain::{RATE, mix};
use super::{LOUDER, RING, measure};

/// Speed of the rolling bicycle (m/s, as bits; NaN: it does not coast), when it was reported (frames of the ring plus 1),
/// and the number of presses of the bell.
static SPEED: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());
static AT: AtomicU64 = AtomicU64::new(0);
static RINGS: AtomicU32 = AtomicU32::new(0);
/// A report that is older than this has expired (frames): the script does not run in the pause menu.
const EXPIRES: u64 = RATE as u64 / 4;

/// From the script, in each frame on a bicycle: its speed (m/s) if it rolls with still feet.
pub(crate) fn coasts(speed: Option<f32>) {
    SPEED.store(speed.unwrap_or(f32::NAN).to_bits(), Relaxed);
    AT.store(RING.got() + 1, Release);
}

/// From the script: the bell is rung.
pub(crate) fn rings() {
    RINGS.fetch_add(1, Release);
}

/// The title's sound of a freewheel.
const FREEWHEEL: What = What::Piece(0x3B13_89E5);
/// The player is on a bicycle, and the effect is enabled.
static RIDES: AtomicBool = AtomicBool::new(false);

pub(super) fn listens() -> bool {
    RIDES.load(Relaxed)
}

/// For ahead.rs: whether this sound is analysed.
pub(super) fn wants(what: What) -> bool {
    what == FREEWHEEL && listens()
}

/// A click begins where the wave rises above the first of these shares of its recent peak, after it has been below the
/// second one. The least peak of a click (1: full scale), and the time constant with which the recent peak decays (s).
const RISES_TO: f32 = 0.55;
const FALLS_TO: f32 = 0.40;
const LEAST: f32 = 0.03;
const FORGETS: f32 = 0.12;
/// The shortest time between two clicks (frames). After a longer pause than the other one, the rhythm starts anew.
const CLOSEST: f64 = 240.0;
const PAUSE: f64 = 4800.0;
/// The sound's windows have 1.33 ms. The rhythm of the clicks is smoothed: share of the deviation from the expected time
/// that is applied to the time of a click and to the interval, and the deviation from which on it is a new rhythm.
const FOLLOWS: [f64; 2] = [0.4, 0.15];
const NEW: f64 = 0.35;
/// Others ride bicycles as well. The script reports up to 0.4 s after the sound began that the player's own one coasts. If
/// it has not done so after this time (frames), the sound is not that of the player's bicycle.
const DOUBT: u64 = 28_800;
/// A click that is found later than this (frames) is left out.
const LATEST: f64 = 1440.0;
/// Every click of this number has the full level. The others have this one from the second rate on (clicks per second), and
/// the full one up to the first rate.
const EACH: u32 = 3;
const LIGHTER: f32 = 0.35;
const RATES: [f32; 2] = [28.0, 60.0];

/// Clicks per second: the limit at high speed, and the speed (m/s) at which 63 % of it are reached.
const FASTEST: f32 = 21.0;
const RISES: f32 = 5.0;
/// A click: frequency (Hz), level, and that of every other one relative to it, as two sets of pawls engage in turn.
const CLICK: (f32, f32) = (185.0, 0.21);
const OTHER: f32 = 0.82;
/// Random variation of frequency and level.
const UNLIKE: [f32; 2] = [0.03, 0.05];
/// Times (s) between which a long stretch becomes weaker, and its level after that.
const SETTLES: [f32; 2] = [4.0, 6.0];
const SETTLED: f32 = 0.68;
/// Part of a click by which the first one is ahead, so that it follows shortly after the feet stop.
const FIRST: f32 = 0.6;

/// Clicks per second at this speed.
fn rate(speed: f32) -> f32 {
    FASTEST * (1.0 - (-speed.max(0.0) / RISES).exp())
}

/// The lever: frequency (Hz) and level. The strokes of the hammer: start (s) and level relative to the first one; their
/// frequency (Hz) and level. Start of the second ring (s), and its level relative to the first one. The other hand has 6 dB
/// less.
const LEVER: (f32, f32) = (150.0, 0.16);
const STROKES: [(f32, f32); 3] = [(0.030, 1.0), (0.066, 0.72), (0.102, 0.52)];
const HAMMER: (f32, f32) = (205.0, 0.46);
const AGAIN: (f32, f32) = (0.190, 0.85);
const ASIDE: f32 = -0.62;

/// Generator on the audio thread.
pub(super) struct Hub {
    pub(super) pawls: Pawls,
    pub(super) bell: Bell,
    /// Diagnostic builds: the title's sounds that begin shortly after a press of the bell or while the bicycle coasts.
    tap: Option<Tap>,
    lines: u32,
}

/// A sound of a freewheel: its source, and the number of this sound there.
type Sound = (u16, u16);

/// The clicks in the title's sound.
struct Teeth {
    told: Reader,
    /// The sound that is followed, its beginning, its last window (frames of the ring), and whether it is certain that it
    /// is that of the player's bicycle; and one that is not.
    is: Option<(Sound, u64, u64)>,
    sure: bool,
    not: Option<Sound>,
    /// Recent peak of its wave, and whether the last click has decayed.
    peak: f32,
    over: bool,
    /// Time of the last click, and the interval (frames).
    last: f64,
    gap: f64,
    /// Clicks that have not been rendered: their time (frames of the ring), and the clicks per second.
    due: VecDeque<(f64, f32)>,
    /// The title has such a sound for this bicycle.
    known: bool,
}

pub(super) struct Pawls {
    grains: Grains,
    teeth: Teeth,
    /// Position between two clicks, 0 to 1; number of clicks; duration of the stretch (s). None: it does not coast.
    turn: Option<(f32, u32, f32)>,
    /// For the log: number of clicks and duration (s).
    told: (u32, f32),
}

pub(super) struct Bell {
    grains: Grains,
    rung: u32,
    /// Time since the last press (s).
    ago: f32,
    told: u32,
}

impl Hub {
    pub(super) fn new(seed: u64) -> Self {
        Self {
            pawls: Pawls { grains: Grains::new(seed), teeth: Teeth::new(), turn: None, told: (0, 0.0) },
            bell: Bell { grains: Grains::new(seed.rotate_left(23)), rung: RINGS.load(Acquire), ago: 9.0, told: 0 },
            tap: None,
            lines: 0,
        }
    }

    /// Before each block of `frames`, which starts at the position `from` of the ring. `share`: configured strength; 0: off.
    pub(super) fn turn(&mut self, from: u64, frames: usize, share: f32) {
        let there = AT.load(Acquire).checked_sub(1).is_some_and(|at| RING.got().saturating_sub(at) < EXPIRES);
        let speed = f32::from_bits(SPEED.load(Relaxed));
        let coasts = (there && speed.is_finite()).then_some(speed);
        let rides = there && share > 0.0;
        if RIDES.swap(rides, Relaxed) != rides {
            self.pawls.teeth = Teeth::new();
        }
        self.pawls.turn(from, frames, coasts, if rides { share } else { 0.0 });
        self.bell.turn(frames, share);
        if measure::ON {
            self.listens(from, there, coasts.is_some());
        }
    }

    /// Diagnostic builds: names the title's sounds of the bell and of the hub.
    fn listens(&mut self, from: u64, rides: bool, coasts: bool) {
        const LINES: u32 = 80;
        if !rides || self.lines >= LINES {
            self.tap = None;
            return;
        }
        let tap = self.tap.get_or_insert_with(Tap::all);
        while let Some(begun) = tap.before(from) {
            let rung = self.bell.ago < 0.4;
            if (rung || coasts) && begun.loud > 0.002 && self.lines < LINES {
                self.lines += 1;
                tracing::info!("TEST bicycle: {}: {begun}", if rung { format!("{:.0} ms after the bell", 1000.0 * self.bell.ago) } else { "while it coasts".into() });
            }
        }
    }

    /// Log line for the period since the last call. None: nothing was played.
    pub(super) fn told(&mut self) -> Option<String> {
        let ((clicks, long), rung) = (std::mem::take(&mut self.pawls.told), std::mem::take(&mut self.bell.told));
        (clicks > 0 || rung > 0).then(|| format!("bicycle: {clicks} clicks of the hub in {long:.1} s, bell {rung}x"))
    }
}

impl Teeth {
    fn new() -> Self {
        Self { told: Reader::new(), is: None, sure: false, not: None, peak: 0.0, over: true, last: 0.0, gap: 0.0, due: VecDeque::with_capacity(64), known: false }
    }

    /// Finds the clicks that have been mixed up to now. `from`: position of the block; `coasts`: the script reports it.
    fn hears(&mut self, from: u64, coasts: bool) {
        while let Some(told) = self.told.next() {
            if told.what == FREEWHEEL && self.follows(&told) {
                let looks = &told.looks[..told.n.min(told.looks.len())];
                looks.iter().enumerate().for_each(|(i, look)| self.finds(look, f64::from(told.step), told.at as f64 + i as f64 * f64::from(told.step)));
            }
        }
        self.sure |= coasts;
        if let Some((sound, began, _)) = self.is && !self.sure && from > began + DOUBT {
            (self.is, self.not) = (None, Some(sound));
        }
        self.known |= self.sure && self.is.is_some();
    }

    /// Whether these windows are from the sound that is followed. A new one is followed if the last one is over.
    fn follows(&mut self, told: &Told) -> bool {
        let sound = (told.id, told.run);
        if self.not == Some(sound) {
            return false;
        }
        match &mut self.is {
            Some((is, _, last)) if *is == sound => *last = told.at,
            Some((_, _, last)) if told.at < *last + PAUSE as u64 => return false,
            is => {
                *is = Some((sound, told.at, told.at));
                (self.sure, self.peak, self.over, self.gap) = (false, 0.0, true, 0.0);
            }
        }
        true
    }

    /// One window of the sound, `long` frames at the time `at`.
    fn finds(&mut self, look: &Look, long: f64, at: f64) {
        self.peak = look.top.max(self.peak * (-long as f32 / (FORGETS * RATE)).exp());
        self.over |= look.top < FALLS_TO * self.peak;
        let since = at - self.last;
        if !self.over || look.top < (RISES_TO * self.peak).max(LEAST) || since < CLOSEST {
            return;
        }
        self.over = false;
        let off = since - self.gap;
        let at = if self.gap > 0.0 && off.abs() < NEW * self.gap {
            self.gap += FOLLOWS[1] * off;
            at - (1.0 - FOLLOWS[0]) * off
        } else {
            self.gap = if since < PAUSE { since } else { 0.0 };
            at
        };
        self.last = at;
        if self.due.len() < 64 {
            self.due.push_back((at, if self.gap > 0.0 { (f64::from(RATE) / self.gap) as f32 } else { RATES[0] }));
        }
    }

    /// Whether the sound plays.
    fn plays(&self, from: u64) -> bool {
        self.is.is_some_and(|(_, _, last)| from < last + PAUSE as u64)
    }
}

impl Pawls {
    /// Before each block of `frames`, which starts at the position `from` of the ring. `coasts`: speed (m/s) while the
    /// bicycle rolls with still feet; `share`: 0 if the player is not on a bicycle, or the effect is disabled.
    fn turn(&mut self, from: u64, frames: usize, coasts: Option<f32>, share: f32) {
        if share <= 0.0 {
            self.turn = None;
            return;
        }
        self.teeth.hears(from, coasts.is_some());
        let took = frames as f32 / RATE;
        let plays = self.teeth.plays(from);
        // A bicycle whose freewheel has been heard has no other clicks than those of the sound.
        let Some(speed) = (if plays || self.teeth.known { plays.then_some(0.0) } else { coasts }) else {
            self.turn = None;
            return self.teeth.due.clear();
        };
        let (mut turn, mut count, long) = self.turn.unwrap_or((FIRST, 0, 0.0));
        let settled = mix([1.0, SETTLED], ((long - SETTLES[0]) / (SETTLES[1] - SETTLES[0])).clamp(0.0, 1.0));
        while let Some((at, rate)) = self.teeth.due.pop_front_if(|due| due.0 < (from + frames as u64) as f64) {
            let after = at - from as f64;
            if after > -LATEST {
                let fast = ((rate - RATES[0]) / (RATES[1] - RATES[0])).clamp(0.0, 1.0);
                let level = if count % EACH == 0 { 1.0 } else { mix([1.0, LIGHTER], fast) };
                self.clicks(after.max(0.0) as f32 / RATE, level * settled * share);
                count += 1;
            }
        }
        let rate = rate(speed);
        let mut after = 0.0;
        while rate > 0.0 && turn + (took - after) * rate >= 1.0 {
            after += (1.0 - turn) / rate;
            turn = 0.0;
            self.clicks(after, if count % 2 == 0 { 1.0 } else { OTHER } * settled * share);
            count += 1;
        }
        self.told.1 += took;
        self.turn = Some((turn + (took - after) * rate, count, long + took));
    }

    /// A click in `after` seconds.
    fn clicks(&mut self, after: f32, level: f32) {
        let (hz, level) = (CLICK.0 * self.grains.unlike(UNLIKE[0]), CLICK.1 * level * self.grains.unlike(UNLIKE[1]));
        self.grains.hit(after, hz, Crisp, level, 0.0);
        self.told.0 += 1;
    }

    /// Adds the output to a part of the block. Returns the level of what is active or about to start (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.grains.add(to, 1.0 / LOUDER);
        self.grains.soon(super::order::AHEAD) / LOUDER
    }
}

impl Bell {
    fn turn(&mut self, frames: usize, share: f32) {
        self.ago += frames as f32 / RATE;
        let rung = RINGS.load(Acquire);
        if std::mem::replace(&mut self.rung, rung) == rung {
            return;
        }
        self.ago = 0.0;
        if share > 0.0 {
            self.told += 1;
            self.begin(share);
        }
    }

    fn begin(&mut self, share: f32) {
        // A new press replaces what is left of the previous one.
        self.grains.call_off();
        let pitch = self.grains.unlike(0.03);
        self.grains.hit(0.0, LEVER.0, Crisp, LEVER.1 * share, -1.0);
        for (late, part) in [(0.0, 1.0), AGAIN] {
            for (n, (at, level)) in STROKES.into_iter().enumerate() {
                let level = HAMMER.1 * part * level * share * self.grains.unlike(0.05);
                // The last stroke of a ring dies away.
                let shape = if n + 1 == STROKES.len() { Chime } else { Crisp };
                self.grains.hit(late + at, HAMMER.0 * pitch, shape, level, ASIDE);
            }
        }
    }

    /// As [`Pawls::add`].
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.grains.add(to, 1.0 / LOUDER);
        self.grains.soon(super::order::AHEAD) / LOUDER
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::{self, LOOK, tests::title};
    use super::super::{FRAME, felt};
    use super::*;

    /// Output of the freewheel at the speeds `speed` (m/s; None: pedalling) over `long` seconds.
    fn rolls(seed: u64, long: f32, speed: impl Fn(f32) -> Option<f32>) -> Vec<[f32; 2]> {
        let mut hub = Hub::new(seed);
        let mut all = vec![[0.0; 2]; (long * RATE) as usize];
        for (n, block) in all.chunks_mut(240).enumerate() {
            hub.pawls.turn(n as u64 * 240, block.len(), speed(n as f32 * 0.005), 1.0);
            hub.pawls.add(block);
            block.iter_mut().for_each(|x| *x = x.map(|x| x * LOUDER));
        }
        all
    }

    /// Starts of the clicks (s): the signal after 8 ms of silence.
    fn starts(of: &[[f32; 2]]) -> Vec<f32> {
        starts_from(of, 0.008)
    }

    /// The same after a silence of this length (s).
    fn starts_from(of: &[[f32; 2]], silence: f32) -> Vec<f32> {
        let mut silent = 1000;
        let mut at = vec![];
        for (n, x) in of.iter().enumerate() {
            if x[0].abs() > 0.01 {
                if silent > (silence * RATE) as usize {
                    at.push(n as f32 / RATE);
                }
                silent = 0;
            } else {
                silent += 1;
            }
        }
        at
    }

    #[test]
    fn the_clicks_become_fewer_as_the_bicycle_slows_down() {
        assert!((4.0..5.0).contains(&rate(1.2)) && (19.0..FASTEST).contains(&rate(15.0)) && rate(0.0) == 0.0);
        // From 15 m/s to a standstill within 10 s.
        let at = starts(&rolls(3, 10.0, |t| Some(15.0 - 1.5 * t)));
        let gaps: Vec<f32> = at.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(gaps.len() > 100 && gaps[0] < 0.055 && *gaps.last().unwrap() > 0.4, "{} {:?}", gaps.len(), gaps.last());
        assert!(gaps.windows(2).all(|w| w[1] > 0.99 * w[0]), "regular, without a jump: {gaps:?}");
        assert!(at[0] < 0.05, "it begins at once");
    }

    #[test]
    fn the_clicks_are_separate_and_light() {
        for seed in 1..20 {
            let of = rolls(seed, 2.0, |_| Some(20.0));
            let hand: Vec<f32> = of.iter().map(|x| x[0]).collect();
            let level = felt::levels(&hand, 3);
            let top = level.iter().copied().fold(f32::MIN, f32::max);
            assert!((25.0..29.0).contains(&top), "{top} dB");
            for pair in starts(&of).windows(2) {
                let [from, to] = [pair[0], pair[1]].map(|t| (t * 1000.0) as usize);
                let between = level[from..to].iter().copied().fold(f32::MAX, f32::min);
                assert!(between < top - 6.0, "between two clicks {between} of {top} dB");
            }
        }
        // A long stretch becomes weaker, by less than 4 dB.
        let of = rolls(5, 9.0, |_| Some(8.0));
        let part = |from: usize, to: usize| felt::over(&of[from * 48_000..to * 48_000].iter().map(|x| x[0]).collect::<Vec<_>>());
        assert!((2.0..4.5).contains(&(part(1, 3) - part(7, 9))), "{} {}", part(1, 3), part(7, 9));
    }

    /// The title's sound of a freewheel: a click at each of these times (s), each of which decays within 6 ms.
    fn sound(clicks: &[f32], from: u64, frame: u64) -> [Look; 4] {
        std::array::from_fn(|i| {
            let t = (frame - from) as f32 / RATE + i as f32 * LOOK as f32 / RATE;
            let since = clicks.iter().filter(|at| **at < t + LOOK as f32 / RATE).fold(9.0f32, |since, at| since.min((t - at).max(0.0)));
            Look { top: 0.3 * (-since / 0.002).exp(), hz: 3500.0 }
        })
    }

    /// Output of the freewheel with that sound; `coasts`: speed as reported by the script, from the start of the sound on (s).
    fn hears(clicks: &[f32], long: f32, coasts: impl Fn(f32) -> Option<f32>) -> Vec<[f32; 2]> {
        let _title = title();
        RIDES.store(true, Relaxed);
        for _ in 0..4 {
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
        }
        let (mut pawls, mut all) = (Hub::new(7).pawls, vec![]);
        let from = RING.got();
        while RING.got() < from + (long * RATE) as u64 {
            let at = RING.got();
            if clicks.last().is_some_and(|last| (at - from) as f32 / RATE < last + 0.02) {
                ahead::heard_in_tests(900, FREEWHEEL, 9, [0.05; 2], at, &sound(clicks, from, at));
            }
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            let mut block = [[0.0; 2]; FRAME];
            pawls.turn(at, FRAME, coasts((at - from) as f32 / RATE), 1.0);
            pawls.add(&mut block);
            all.extend(block.map(|x| x.map(|x| x * LOUDER)));
        }
        RIDES.store(false, Relaxed);
        ahead::frame([0, 0, 0], true);
        all
    }

    /// Clicks whose interval grows from 11 to 26 ms, as the title plays them while a bicycle slows down.
    fn slows(from: f32, to: f32) -> Vec<f32> {
        let (mut all, mut gap) = (vec![0.0], from);
        while gap < to {
            all.push(all.last().unwrap() + gap);
            gap *= 1.006;
        }
        all
    }

    /// Each click of the title's sound is felt when it is heard: from the first one on, which comes before the report of the script, to
    /// the last one, although the bicycle still rolls.
    #[test]
    fn the_clicks_are_those_that_are_heard() {
        let heard = slows(0.011, 0.026);
        let last = *heard.last().unwrap();
        let of = hears(&heard, last + 0.5, |t| (t > 0.3).then_some(4.0));
        let felt = starts_from(&of, 0.004);
        assert!(felt.len().abs_diff(heard.len()) <= 1, "{} {}", felt.len(), heard.len());
        for at in &heard {
            let off = felt.iter().map(|t| (t - at).abs()).fold(9.0, f32::min);
            assert!(off < 0.003, "the click at {at} s is off by {off} s");
        }
        assert!(felt.last().unwrap() - last < 0.003);
    }

    /// Fast clicks do not merge into a hum: every third one stands out. Slow ones are equal.
    #[test]
    fn every_third_of_the_fast_clicks_stands_out() {
        let tops = |gap: f32| {
            let heard: Vec<f32> = (0..60).map(|i| i as f32 * gap).collect();
            let of: Vec<f32> = hears(&heard, 60.0 * gap, |_| Some(5.0)).iter().map(|x| x[0]).collect();
            let level = felt::levels(&of, 3);
            let each = |at: f32| level[(1000.0 * at) as usize..((1000.0 * (at + gap)) as usize).min(level.len())].iter().copied().fold(f32::MIN, f32::max);
            let all: Vec<f32> = heard[9..54].iter().map(|at| each(*at - 0.001)).collect();
            let mean = |of: &dyn Fn(usize) -> bool| { let all: Vec<f32> = all.iter().enumerate().filter(|(i, _)| of(*i)).map(|(_, x)| *x).collect(); all.iter().sum::<f32>() / all.len() as f32 };
            [mean(&|i| i % 3 == 0), mean(&|i| i % 3 != 0)]
        };
        let [strong, weak] = tops(0.0125);
        assert!((24.0..29.0).contains(&strong) && (4.0..10.0).contains(&(strong - weak)), "{strong} {weak}");
        let [strong, weak] = tops(0.036);
        assert!((24.0..29.0).contains(&strong) && (strong - weak).abs() < 1.5, "{strong} {weak}");
    }

    /// Somebody else coasts by while the player pedals: that sound is recognized as another one's after a moment.
    #[test]
    fn the_freewheel_of_another_bicycle_is_not_felt() {
        let heard: Vec<f32> = (0..150).map(|i| i as f32 * 0.013).collect();
        let of = hears(&heard, 2.2, |_| None);
        assert!(starts_from(&of, 0.004).iter().all(|t| *t < 0.62));
    }

    #[test]
    fn none_while_pedalling_or_at_a_standstill() {
        assert!(rolls(1, 1.0, |_| None).iter().chain(&rolls(1, 1.0, |_| Some(0.0))).all(|x| *x == [0.0; 2]));
        // As the chain catches, no further click begins.
        let at = starts(&rolls(2, 2.0, |t| (t < 1.0).then_some(6.0)));
        assert!(at.len() > 10 && at.iter().all(|t| *t < 1.0), "{at:?}");
    }

    #[test]
    fn the_bell_rings_twice_for_each_press_and_in_the_left_hand() {
        for seed in 1..20 {
            let mut bell = Hub::new(seed).bell;
            let mut of = vec![[0.0; 2]; 24_000];
            bell.begin(1.0);
            for block in of.chunks_mut(240) {
                bell.add(block);
                block.iter_mut().for_each(|x| *x = x.map(|x| x * LOUDER));
            }
            assert!(bell.grains.rests() && of.iter().flatten().all(|x| x.abs() < 1.0));
            let hand = |i: usize| of.iter().map(|x| x[i]).collect::<Vec<f32>>();
            let level = felt::levels(&hand(0), 3);
            let most = |from: usize, to: usize| level[from..to].iter().copied().fold(f32::MIN, f32::max);
            let least = |from: usize, to: usize| level[from..to].iter().copied().fold(f32::MAX, f32::min);
            assert!((29.0..34.0).contains(&most(30, 60)) && (27.0..33.0).contains(&most(215, 250)), "{} {}", most(30, 60), most(215, 250));
            assert!(least(150, 215) < most(30, 60) - 12.0, "a gap between the two rings: {}", least(150, 215));
            assert!((4.5..8.0).contains(&(felt::over(&hand(0)) - felt::over(&hand(1)))));
            assert!(most(400, 499) < 12.0, "over after 0.4 s");
        }
        // Presses are counted, so one that comes between two blocks is not lost, and a single one rings once.
        let mut hub = Hub::new(1);
        rings();
        hub.bell.turn(240, 1.0);
        hub.bell.turn(240, 1.0);
        assert_eq!(hub.told().unwrap(), "bicycle: 0 clicks of the hub in 0.0 s, bell 1x");
    }
}
