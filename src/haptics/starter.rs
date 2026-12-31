//! Haptics for the start of an engine. The title's own effect is a blast: a tone of 50 to 110 Hz that stays at the
//! limiter for half a second, with nearly all of its energy at the resonance of the controller. The result is strong
//! shaking without anything sharp. A starter, however, is sharp: its pinion engages with a snap and grinds under the
//! load of one piston after the other, the engine catches with a dry kick, and its shaking fades out.
//!
//! This module therefore does two things, both to an extent that follows the configured strength. It removes the blast
//! from the title's own sounds and emphasizes what is sharp in them ([`Thin`], called by soft.rs on the mixer thread).
//! And it adds a sharp component: short grains of high frequency that do not ring on in the controller ([`dry`]). With
//! the option off, the title's sounds are exactly as with the feel "raw".
//!
//! The timing is taken from the title's sounds, without the script. The sound of the starter becomes louder with each
//! compression stroke, 7 to 11 times per second. The sound of the engine contains a low-frequency wave for each
//! ignition. Both are analysed when the title mixes them, shortly before they are played, so that the added component
//! coincides with them.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering::*};

use super::grain::{Grains, Shape::*, bends};
use super::heard::{SOURCES, What};
use super::rain::{RATE, mix};
use super::shape::clean;
use super::soft::Filter;
use super::{FRAME, LOUDER};
use crate::ride::Kind;

/// The title's sounds of a start: the starter, including any spluttering and banging of the engine meanwhile; and the
/// engine as it catches or is switched off.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(super) enum Part {
    Starter = 1,
    Engine = 2,
}
/// Sound bank of the starter. For the engine there is one bank per type of engine; all of them are in one pack, which
/// contains nothing else.
const STARTER: u32 = 42;
const ENGINES: [u32; 4] = [980, 1026, 1027, 1029];
const PACK: u16 = 214;

/// `pack`: returns the pack that contains the bank.
fn part(what: What, pack: impl FnOnce() -> Option<u16>) -> Option<Part> {
    match what {
        What::Bank(STARTER) => Some(Part::Starter),
        What::Bank(bank) if ENGINES.contains(&bank) || pack() == Some(PACK) => Some(Part::Engine),
        _ => None,
    }
}

/// Which part of a start each source plays (0: another sound), as of the last sound that it began; and, for the log,
/// the last sound of each part: its bank (from bit 16 on) and its waveform.
static PARTS: [AtomicU8; SOURCES] = [const { AtomicU8::new(0) }; SOURCES];
static WHICH: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

/// Called by kinds.rs: the source `id` begins this sound. `wave`: its waveform in the bank; `pack`: returns the pack
/// that contains the bank, if it is the sound of an engine.
pub(super) fn begins(id: u16, what: What, wave: u32, pack: impl FnOnce() -> Option<u16>) {
    let part = part(what, pack);
    if let Some(of) = PARTS.get(usize::from(id)) {
        of.store(part.map_or(0, |p| p as u8), Relaxed);
    }
    if let (Some(part), What::Bank(bank)) = (part, what) {
        WHICH[part as usize - 1].store(bank << 16 | wave & 0xFFFF, Relaxed);
    }
}

/// The part of a start that this source plays.
pub(super) fn plays(id: u16) -> Option<Part> {
    match PARTS.get(usize::from(id))?.load(Relaxed) {
        1 => Some(Part::Starter),
        2 => Some(Part::Engine),
        _ => None,
    }
}

// Processing of the title's own sounds.

/// Resonance of the controller, measured with its accelerometer: frequency (Hz) and quality factor.
const RINGS: [f32; 2] = [57.0, 2.6];
/// Change of the level at the resonance at a strength of 100%, and for each further 100% (dB). The filter is the
/// inverse of the resonance: at -13 dB it cancels it completely, including the ringing after the sound.
const LESS: [f32; 2] = [-15.0, -4.0];
/// The sharp part of the sounds: frequency (Hz) and quality factor of the filter; and its amplification at a strength
/// of 100% and for each further 100% (dB).
const SHARP: [f32; 2] = [210.0, 0.8];
const MORE: [f32; 2] = [10.5, 1.5];
/// When the engine catches, the kick is to be felt by itself: the title's sounds are attenuated to `UNDER` until the
/// first of these times, and are back at their full level by the second one (samples).
const STANDS: [f32; 2] = [2200.0, 3400.0];
const UNDER: f32 = 0.45;
/// When the engine last caught, as counted by the ring buffer (samples); 0: never.
static KICKS: AtomicU64 = AtomicU64::new(0);

/// A parameter at the strength `share`. `each`: its value at 100%, and its increase for each further 100%.
fn much(each: [f32; 2], share: f32) -> f32 {
    each[0] * share.min(1.0) + each[1] * (share - 1.0).max(0.0)
}

/// Filter that changes the level at the resonance by `db`; 0: no change. The stronger the attenuation, the wider its
/// band.
fn opposite(db: f32) -> Filter {
    Filter::hill(RINGS[0], RINGS[1] * 10.0f32.powf(db / 40.0), db)
}

/// Removes the blast from the title's sounds of a start and emphasizes what is sharp in them.
pub(super) struct Thin {
    share: f32,
    filters: [Filter; 2],
    calm: bool,
}

impl Thin {
    pub(super) fn new() -> Self {
        Self { share: 0.0, filters: [opposite(0.0), Filter::hill(SHARP[0], SHARP[1], 0.0)], calm: true }
    }

    /// Processes the next frames of the sum of these sounds. `at`: position of the first one, as counted by the ring
    /// buffer; `share`: strength as configured, 0: the sounds are not changed.
    pub(super) fn step(&mut self, of: &mut [[f32; 2]], at: u64, share: f32) {
        let silent = of.as_flattened().iter().all(|x| *x == 0.0);
        if share == 0.0 || self.calm && silent {
            if !self.calm {
                *self = Self::new();
            }
            return;
        }
        if share != self.share {
            self.share = share;
            let new = [opposite(much(LESS, share)), Filter::hill(SHARP[0], SHARP[1], much(MORE, share))];
            self.filters.iter_mut().zip(new).for_each(|(is, new)| is.becomes(new));
        }
        let kicks = KICKS.load(Relaxed);
        for (i, x) in (at..).zip(of.iter_mut()) {
            let after = i.saturating_sub(kicks) as f32;
            let by = if i < kicks || kicks == 0 || after > STANDS[1] { 1.0 } else { 1.0 - (1.0 - UNDER) * share.min(1.0) * (after / 60.0).min((STANDS[1] - after) / (STANDS[1] - STANDS[0])).min(1.0) };
            *x = [0, 1].map(|side| by * self.filters.iter_mut().fold(clean(x[side]), |x, f| f.step(side, x)));
        }
        // Negligible values are set to 0, as calculations with denormal numbers are slow.
        self.calm = self.filters.iter_mut().fold(true, |calm, f| f.rest() && calm) && silent;
    }
}

// Analysis of the title's sounds.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum Does {
    /// The pinion of the starter engages.
    Snaps,
    /// The starter turns the engine over the compression stroke of the next piston.
    Turns,
    /// The engine catches; and each ignition from then on.
    Catches,
    Fires,
    /// The engine bangs, as a damaged one does.
    Bangs,
}
use Does::*;
const EACH: [Does; 5] = [Snaps, Turns, Catches, Fires, Bangs];

/// Events passed from the mixer thread to the audio thread, each as one number: the type (bits 0 to 7), the intensity
/// in thousandths (bits 8 to 23), and the time as counted by the ring buffer (from bit 24 on). There are more slots
/// than events within half a second.
const MOST: usize = 128;
static SAID: [AtomicU64; MOST] = [const { AtomicU64::new(0) }; MOST];
static ALL: AtomicU64 = AtomicU64::new(0);

fn says(what: Does, at: u64, hard: f32) {
    let n = ALL.load(Relaxed);
    SAID[n as usize % MOST].store(what as u64 | u64::from((hard * 1000.0) as u16) << 8 | at << 24, Relaxed);
    ALL.store(n + 1, Release);
}

// Levels in the title's mix, before any strength of the mod is applied. Measured: starters 0.06 to 0.10, engines that
// catch 0.2 to 0.33, an engine that is switched off 0.004.
/// Level of the starter: below the first value it counts as silent; from the second one on its pinion has engaged. The
/// third one is the usual level of a stroke, and a bang is louder than the last one.
const THERE: f32 = 0.006;
const GOES_IN: f32 = 0.03;
const STROKE: f32 = 0.055;
const BANG: f32 = 0.13;
/// Gain that the title applies to the sound of an engine: from the first value on, the engine is starting; the second
/// one is the usual gain.
const STARTS: f32 = 0.05;
const AS_A_RULE: f32 = 0.28;
/// Peak of a low-frequency wave as a share of the full scale of the samples: from the first value on, the engine has
/// caught (some engines splutter once before that); the second one is the usual peak; waves below the last one are
/// ignored.
const CAUGHT: f32 = 0.22;
const USUAL: f32 = 0.45;
const WEAK: f32 = 0.03;

// Durations in frames of the title's mixer (187.5 per second).
/// If the starter has been silent for this long, the next sound is a new start.
const PAUSE: u32 = 64;
/// The pinion engages after this time at the latest.
const LATEST: u32 = 6;
/// Minimum interval between two strokes; and the interval after which a stroke is assumed even if none is detected.
const STROKES: [u32; 2] = [12, 28];
/// Time after a stroke from which on the minimum of the level is tracked.
const LOUD: u32 = 6;

/// Analysis of the sounds of a start, on the mixer thread.
struct Ear {
    /// In the current frame: level of the starter; waves of the engine as mixed by the title, and the gain that the
    /// title applies to them.
    loud: f32,
    waves: [f32; FRAME],
    strong: f32,
    /// The starter: whether its pinion has engaged; its peak level, its minimum since the last stroke, and its level in
    /// the previous frame; frames since the last stroke, and frames for which it has been silent.
    is_in: bool,
    top: f32,
    dip: f32,
    was: f32,
    since: u32,
    still: u32,
    /// The engine: filters for its low frequencies, their last value, and the peak since the last rising zero crossing;
    /// whether it has caught; when it last fired; and whether the filters are empty.
    low: [Filter; 2],
    last: f32,
    high: f32,
    caught: bool,
    fired: u64,
    calm: bool,
}

/// Range of the low frequencies of an engine (Hz): it fires 40 to 110 times per second.
const LOW: [f32; 2] = [38.0, 125.0];
/// Minimum interval between two ignitions (samples).
const APART: u64 = 340;

impl Ear {
    const fn new() -> Self {
        Self {
            loud: 0.0, waves: [0.0; FRAME], strong: 0.0, is_in: false, top: 0.0, dip: f32::MAX, was: 0.0, since: 0, still: PAUSE, low: [Filter::NOTHING; 2], last: 0.0, high: 0.0,
            caught: false, fired: 0, calm: true,
        }
    }

    /// Evaluates a complete frame. `at`: position of its first sample.
    fn step(&mut self, at: u64) {
        let (loud, strong) = (std::mem::take(&mut self.loud), std::mem::take(&mut self.strong));
        self.starter(at, loud);
        if strong > 0.0 {
            self.engine(at, strong);
        } else if !self.calm {
            (self.low, self.last, self.high, self.calm, self.caught) = ([Filter::NOTHING; 2], 0.0, 0.0, true, false);
        }
    }

    fn starter(&mut self, at: u64, loud: f32) {
        let was = std::mem::replace(&mut self.was, loud);
        if loud < THERE {
            self.still = (self.still + 1).min(PAUSE);
            return;
        }
        if self.still == PAUSE {
            (self.is_in, self.top, self.dip, self.since, self.caught) = (false, 0.0, f32::MAX, 0, false);
        }
        self.still = 0;
        self.since += 1;
        self.top = loud.max(0.992 * self.top);
        if !self.is_in {
            if loud >= GOES_IN || self.since > LATEST {
                self.is_in = true;
                says(Snaps, at, 1.0);
            }
        } else if loud > BANG && loud > 1.4 * was {
            says(Bangs, at, (loud / 0.5).sqrt().min(1.0));
            (self.since, self.dip) = (0, f32::MAX);
        } else if !self.caught {
            let heard = self.since >= STROKES[0] && loud > 2.0 * self.dip && loud > 0.42 * self.top;
            if heard || self.since >= STROKES[1] && loud > 0.2 * self.top {
                says(Turns, at, (loud / STROKE).powf(0.4).clamp(0.7, 1.1));
                (self.since, self.dip) = (0, f32::MAX);
            }
        }
        if self.since >= LOUD {
            self.dip = self.dip.min(loud);
        }
    }

    fn engine(&mut self, at: u64, strong: f32) {
        if self.calm {
            (self.low, self.calm) = ([Filter::new(LOW[0], 0.707_107, true), Filter::new(LOW[1], 0.707_107, false)], false);
        }
        for (i, wave) in (at..).zip(&mut self.waves) {
            let x = self.low.iter_mut().fold(std::mem::take(wave) / strong, |x, f| f.step(0, x));
            self.high = self.high.max(x.abs());
            if std::mem::replace(&mut self.last, x) < 0.0 && x >= 0.0 {
                let high = std::mem::take(&mut self.high);
                let hard = (high / USUAL).powf(0.75).min(1.2) * (strong / AS_A_RULE).sqrt().clamp(0.7, 1.2);
                if !self.caught {
                    if high >= CAUGHT && strong >= STARTS {
                        (self.caught, self.fired) = (true, i);
                        KICKS.store(i, Relaxed);
                        says(Catches, i, (strong / AS_A_RULE).sqrt().clamp(0.7, 1.1));
                    }
                } else if high > WEAK && strong >= STARTS && i - self.fired >= APART {
                    self.fired = i;
                    says(Fires, i, hard);
                }
            }
        }
        self.low.iter_mut().for_each(|f| _ = f.rest());
    }
}

static EAR: Mutex<Ear> = Mutex::new(Ear::new());

/// Called by kinds.rs for each voice of a start in each frame of the title's mixer, on its thread. `loud`: peak of the
/// samples; `strong`: gain that the title applies to them.
pub(super) fn hears(part: Part, samples: &[f32; FRAME], loud: f32, strong: f32) {
    // With the option off, nothing is analysed. No other thread uses the lock; if it is taken nevertheless, this frame
    // is omitted.
    if crate::settings::haptics_start() == 0.0 {
        return;
    }
    let Ok(mut ear) = EAR.try_lock() else { return };
    match part {
        Part::Starter => ear.loud = ear.loud.max(loud * strong),
        Part::Engine => {
            ear.strong = ear.strong.max(strong);
            ear.waves.iter_mut().zip(samples).for_each(|(to, x)| *to += x * strong);
        }
    }
}

/// Called when the title's mixer has completed a frame, on its thread. `at`: position of the first sample.
pub(super) fn frame(at: u64) {
    if let Ok(mut ear) = EAR.try_lock() {
        ear.step(at);
    }
}

// The added sharp component.

/// Filter that removes in advance what would ring on in the controller after a grain, so that the vibration ends with
/// the grain.
pub(super) fn dry() -> Filter {
    opposite(-11.4)
}
/// Level of the low-frequency push in a stroke and in the kick. It does not pass through [`dry`].
const PUSHES: [f32; 2] = [0.5, 1.4];
/// Level of the whirring between two strokes, and of the shaking with which the engine settles (1: full scale of the
/// actuators).
const WHIRRS: f32 = 0.16;
const SHAKES: f32 = 0.50;
/// After the engine has caught (s): until when only the kick is felt; when the shaking begins; its decay time constant;
/// and its end.
const ITS_OWN: f32 = 0.045;
const SETS_IN: f32 = 0.20;
const DIES: f32 = 0.55;
const OVER: f32 = 1.6;
/// Levels of successive ignitions. They differ, as the cylinders of a real engine do.
const CYLINDERS: [f32; 4] = [1.0, 0.50, 0.80, 0.42];
/// Frequency at which the engine rocks in its mounts (Hz).
const ROCKS: f32 = 9.0;
/// Frames processed at once.
const PIECE: usize = 128;

/// Factors for all frequencies and for the level of the pushes, depending on the vehicle: a lorry is low and heavy, a
/// motorcycle high and light.
fn whose() -> [f32; 2] {
    match crate::ride::kind() {
        _ if crate::ride::heavy() => [0.82, 1.3],
        Some(Kind::Motorcycle) => [1.08, 0.8],
        Some(Kind::Boat) => [0.92, 1.1],
        _ => [1.0; 2],
    }
}

/// Generates the sharp component. Audio thread only.
pub(super) struct Starter {
    /// Sequence number of the next event.
    next: u64,
    /// The sharp grains, and the low-frequency pushes.
    edge: Grains,
    push: Grains,
    dry: Filter,
    calm: bool,
    /// Side on which the last stroke was stronger (-1 or 1); number of ignitions; and their current intensity.
    side: f32,
    fires: usize,
    flares: f32,
    /// Seconds since the engine caught ([`OVER`] or more: nothing remains), and until the next pulse of its shaking.
    caught: f32,
    due: f32,
    /// For the log: number of events of each type since the last summary.
    told: [u32; EACH.len()],
}

impl Starter {
    pub(super) fn new(seed: u64) -> Self {
        let next = ALL.load(Acquire);
        Self { next, edge: Grains::new(seed), push: Grains::new(seed.rotate_left(23)), dry: dry(), calm: true, side: 1.0, fires: 0, flares: 0.0, caught: OVER, due: 0.0, told: [0; EACH.len()] }
    }

    /// The next event before the position `until`: type, position and intensity.
    fn heard(&mut self, until: u64) -> Option<(Does, u64, f32)> {
        let all = ALL.load(Acquire);
        self.next = self.next.max(all.saturating_sub(MOST as u64));
        if self.next >= all {
            return None;
        }
        let is = SAID[self.next as usize % MOST].load(Relaxed);
        if is >> 24 >= until {
            return None;
        }
        self.next += 1;
        Some((EACH[usize::from(is as u8) % EACH.len()], is >> 24, f32::from((is >> 8) as u16) / 1000.0))
    }

    /// Called before each block, which contains `frames` of the title's mix from the position `from` on. `strong`:
    /// strength relative to 100%.
    pub(super) fn hears(&mut self, from: u64, frames: usize, strong: f32) {
        while let Some((what, at, hard)) = self.heard(from + frames as u64) {
            // Events more than 50 ms before the block are ignored, such as those from a time in which nothing was
            // played.
            if strong > 0.0 && at + 2400 > from {
                self.does(what, at.saturating_sub(from) as f32 / RATE, hard, strong);
            }
        }
        let seconds = frames as f32 / RATE;
        if self.caught < OVER {
            self.shakes(seconds, strong);
            self.caught += seconds;
            self.flares *= (-seconds / 0.08).exp();
        }
    }

    /// Renders an event that takes place in `after` seconds. `hard`: its intensity; `strong`: strength relative to
    /// 100%.
    fn does(&mut self, what: Does, after: f32, hard: f32, strong: f32) {
        let ([high, heavy], g, push, is) = (whose(), &mut self.edge, &mut self.push, hard);
        let hard = hard * strong;
        let [a, b, c] = [0.08, 0.08, 0.20].map(|by| g.unlike(by));
        match what {
            // Metal on metal.
            Snaps => {
                g.strike(after, (218.0 * a * high, Crisp, hard), (160.0 * a * high, Crisp, 0.95 * hard), 0.0052, 0.3);
                g.hit(after + 0.0135 * c, 240.0 * b * high, Crisp, 0.5 * hard, -0.4);
            }
            // The teeth of the pinion, one after the other, under load; then it runs freely for a moment.
            Turns => {
                self.side = -self.side;
                let side = 0.2 * self.side;
                g.strike(after, (206.0 * a * high, Crisp, 0.95 * hard), (150.0 * b * high, Crisp, 0.9 * hard), 0.0032, side);
                push.hit(after + 0.003, 96.0 * b * high, Crisp, PUSHES[0] * heavy * hard, side);
                let mut at = after + 0.0130 * c;
                for i in 0..4 + usize::from(g.dice.roll() < 0.5) {
                    let (hz, part, aside) = (mix([168.0, 232.0], g.dice.roll()), mix([0.8, 1.0], g.dice.roll()), 0.5 * (g.dice.roll() - 0.5));
                    g.hit(at, hz * high, Crisp, (0.95 - 0.10 * i as f32) * part * hard, 0.35 * self.side + aside);
                    at += 0.0132 * g.unlike(0.25);
                }
                for _ in 0..3 {
                    at += mix([0.010, 0.026], g.dice.roll());
                    let (hz, part, aside) = (mix([196.0, 250.0], g.dice.roll()), mix([0.4, 1.0], g.dice.roll()), 2.0 * g.dice.roll() - 1.0);
                    g.touch(at, hz * high, Crisp, WHIRRS * part * hard, aside);
                }
            }
            // What is still scheduled for the starter is removed. The engine kicks, and is then thrown back in its
            // mounts.
            Catches => {
                g.call_off();
                push.call_off();
                g.strike(after, (204.0 * a * high, Crisp, hard), (158.0 * b * high, Crisp, 0.8 * hard), 0.0045, 0.2 * self.side);
                push.hit(after + 0.0025, 76.0 * b * high, Crisp, PUSHES[1] * heavy * hard, 0.2 * self.side);
                let back = after + 0.030 * c;
                g.strike(back, (218.0 * b * high, Crisp, 0.8 * hard), (158.0 * a * high, Crisp, 0.6 * hard), 0.004, -0.6 * self.side);
                push.hit(back + 0.002, 88.0 * a * high, Crisp, 0.45 * PUSHES[1] * heavy * hard, -0.6 * self.side);
                (self.caught, self.due, self.flares) = (-after, SETS_IN + after, 1.0);
            }
            Fires if self.caught + after < ITS_OWN => return,
            Fires => {
                self.fires += 1;
                let loud = 0.9 * CYLINDERS[self.fires % CYLINDERS.len()] * mix([0.8, 1.0], g.dice.roll()) * hard;
                let side = 0.55 * (std::f32::consts::TAU * ROCKS * (self.caught + after)).sin() + 0.3 * (g.dice.roll() - 0.5);
                let hz = mix([182.0, 244.0], g.dice.roll());
                g.hit(after, hz * high, Crisp, loud, side);
                self.flares = self.flares.max(is);
            }
            Bangs => {
                let side = 0.6 * (g.dice.roll() - 0.5);
                g.strike(after, (196.0 * a * high, Crisp, 0.95 * hard), (118.0 * b * high, Crisp, 0.9 * hard), 0.0035, side);
                push.hit(after + 0.003, 84.0 * b * high, Crisp, 0.6 * heavy * hard, side);
            }
        }
        self.told[what as usize] += 1;
    }

    /// The fine shaking with which the engine settles, over the next `seconds`. It is weaker while the ignitions are
    /// still intense.
    fn shakes(&mut self, seconds: f32, strong: f32) {
        let [high, _] = whose();
        while self.due < seconds {
            let left = (-(self.caught + self.due - SETS_IN).max(0.0) / DIES).exp() * (1.0 - self.flares).max(0.0);
            let g = &mut self.edge;
            let (hz, part, aside) = (mix([132.0, 190.0], g.dice.roll()), mix([0.5, 1.0], g.dice.roll()), g.dice.roll());
            self.side = -self.side;
            g.touch(self.due.max(0.0), hz * high, Crisp, SHAKES * left * part * strong, 0.6 * self.side * aside);
            self.due += (0.7 + 0.3 * g.dice.gap().min(3.0)) / 32.0;
        }
        self.due -= seconds;
    }

    /// Adds the signal to `block`, at the level of the title's mix, which is amplified by [`LOUDER`] on its way to the
    /// actuators. Returns the maximum level within the next `frames`.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], frames: i32) -> f32 {
        if self.edge.rests() && self.push.rests() && self.calm {
            // Only their clocks advance.
            self.edge.add(block, 1.0);
            self.push.add(block, 1.0);
            return 0.0;
        }
        for piece in block.chunks_mut(PIECE) {
            let mut own = [[0.0f32; 2]; PIECE];
            let own = &mut own[..piece.len()];
            self.edge.add(own, 1.0);
            own.iter_mut().for_each(|x| *x = [self.dry.step(0, x[0]), self.dry.step(1, x[1])]);
            self.push.add(own, 1.0);
            piece.iter_mut().zip(own).for_each(|(to, x)| *to = [0, 1].map(|i| to[i] + bends(x[i]) / LOUDER));
        }
        self.calm = self.dry.rest() && self.edge.rests();
        self.edge.soon(frames).max(self.push.soon(frames)).min(1.0) / LOUDER
    }

    /// Summary since the last call. None: no engine was started.
    pub(super) fn told(&mut self) -> Option<String> {
        let [snaps, turns, catches, fires, bangs] = std::mem::take(&mut self.told);
        let [starter, engine] = [0, 1].map(|i| { let n = WHICH[i].load(Relaxed); format!("{} no {}", n >> 16, n & 0xFFFF) });
        (snaps + catches + bangs > 0).then(|| format!("engine starts: {snaps}, {turns} strokes, {catches} caught, fired {fires}x, {bangs} bangs; the last by banks {starter} and {engine}"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::RING;
    use super::super::grain::tests::between;
    use super::*;

    fn top(of: &[[f32; 2]]) -> f32 {
        of.as_flattened().iter().fold(0.0, |t, x| t.max(x.abs()))
    }

    /// Simulates a start. `starter`: level of the starter, and `engine`: amplitude of the engine's waves, both by the
    /// time (s); `strong`: gain that the title applies to the engine. Returns the detected events with their times (s)
    /// and intensities, and the signal at the actuators.
    fn made(own: &mut Starter, seconds: f32, starter: impl Fn(f32) -> f32, engine: impl Fn(f32) -> f32, strong: f32) -> (Vec<(Does, f32, f32)>, Vec<[f32; 2]>) {
        // Silent frames, which reset the analysis.
        (0..=PAUSE).for_each(|_| frame(RING.got()));
        let (begins, mut reads, mut all) = (RING.got(), Starter::new(1), vec![]);
        own.next = reads.next;
        for n in 0..(seconds * RATE) as usize / FRAME {
            let (at, second) = (RING.got(), |i: usize| (n * FRAME + i) as f32 / RATE);
            if starter(second(0)) > 0.0 {
                hears(Part::Starter, &[0.0; FRAME], starter(second(0)) / 0.1, 0.1);
            }
            let wave: [f32; FRAME] = std::array::from_fn(|i| engine(second(i)) * (std::f32::consts::TAU * 80.0 * second(i)).sin());
            if wave.iter().any(|x| *x != 0.0) {
                hears(Part::Engine, &wave, 1.0, strong);
            }
            frame(at);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            // Playback is two frames behind the title's mixer.
            let mut block = [[0.0; 2]; FRAME];
            own.hears(at.saturating_sub(2 * FRAME as u64), FRAME, crate::settings::haptics_start());
            own.add(&mut block, 480);
            all.extend(block.map(|x| x.map(|x| x * LOUDER)));
        }
        let told = std::iter::from_fn(|| reads.heard(u64::MAX)).map(|(what, at, hard)| (what, (at - begins) as f32 / RATE, hard)).collect();
        all.drain(..2 * FRAME);
        (told, all)
    }

    /// Timing of a start (measured): a compression stroke every 0.13 s; the engine catches 0.8 s after the pinion
    /// engages.
    const STROKES_AT: [f32; 5] = [0.25, 0.38, 0.51, 0.64, 0.77];
    fn cranks(t: f32) -> f32 {
        let since = STROKES_AT.iter().map(|s| t - s).filter(|s| *s >= 0.0).fold(f32::MAX, f32::min);
        match t {
            _ if !(0.10..1.2).contains(&t) => 0.0,
            _ if t < 0.13 || since < 0.06 => 0.060,
            _ => 0.017,
        }
    }
    fn catches(t: f32) -> f32 {
        if (0.80..0.90).contains(&t) { 0.02 } else if (0.90..1.9).contains(&t) { 0.6 * (-(t - 0.9) / 0.35).exp() } else { 0.0 }
    }

    #[test]
    fn it_is_in_time_with_what_is_heard() {
        let _one = super::super::tests::one();
        let (told, all) = made(&mut Starter::new(5), 3.2, cranks, catches, 0.28);
        let when = |what: Does| -> Vec<f32> { told.iter().filter(|t| t.0 == what).map(|t| t.1).collect() };
        let near = |a: f32, b: f32| (a - b).abs() < 0.008;
        assert!(when(Snaps).len() == 1 && near(when(Snaps)[0], 0.10), "{told:?}");
        assert!(when(Turns).len() == 5 && when(Turns).iter().zip(STROKES_AT).all(|(a, b)| near(*a, b)), "{told:?}");
        assert!(when(Catches).len() == 1 && (0.900..0.925).contains(&when(Catches)[0]), "{told:?}");
        // The waves of the engine have a frequency of 80 Hz: this is the rate of the ignitions while the waves are
        // present.
        let fires = when(Fires);
        assert!((60..85).contains(&fires.len()) && fires.windows(2).all(|w| (0.011..0.014).contains(&(w[1] - w[0]))) && when(Bangs).is_empty(), "{fires:?}");
        let of = |from: f32, to: f32| top(&all[(from * RATE) as usize..(to * RATE) as usize]);
        assert_eq!(of(0.0, 0.098), 0.0, "nothing before it");
        assert!(of(0.10, 0.12) > 0.7 && STROKES_AT.iter().all(|s| of(*s, s + 0.03) > 0.6 && of(s + 0.09, s + 0.125) < 0.3 * of(*s, s + 0.03)), "each stroke by itself");
        assert!(of(0.90, 0.95) > 0.9 && of(1.0, 1.1) > 0.35 && of(1.6, 2.0) < 0.3 && of(1.6, 2.0) > 0.02, "a kick, the engine, its shake");
        assert_eq!(of(2.8, 3.15), 0.0, "nothing afterwards");
    }

    #[test]
    fn it_is_an_edge_and_no_blast() {
        let _one = super::super::tests::one();
        for seed in [1, 7, 23] {
            let all = made(&mut Starter::new(seed), 2.0, cranks, catches, 0.28).1;
            let part = |from: f32, to: f32| -> Vec<f32> { all[(from * RATE) as usize..(to * RATE) as usize].iter().map(|x| x[0]).collect() };
            for (what, of, low) in [("the starter", part(0.1, 0.9), 0.16), ("the engine", part(0.96, 1.3), 0.10)] {
                let [under, sharp, hiss] = [between(&of, 5, 80), between(&of, 120, 320), between(&of, 400, 800)];
                assert!(under < low && sharp > 0.62 && hiss < 0.12, "{what}: {under} under 80 Hz, {sharp} from 120 to 320, {hiss} above 400");
            }
        }
        // The kick contains a push, and is short.
        let all = made(&mut Starter::new(9), 1.6, |_| 0.0, |t| if t > 0.3 && t < 0.36 { 0.6 } else { 0.0 }, 0.28).1;
        let hull: Vec<f32> = all.chunks(48).map(top).collect();
        assert!(hull[..300].iter().all(|x| *x == 0.0) && hull[300..330].iter().any(|x| *x > 0.9) && hull[375..495].iter().all(|x| *x < 0.03) && hull[520..].iter().all(|x| *x < 0.5), "{hull:?}");
    }

    /// Perceived level on the controller (felt.rs): the engagement of the starter and each stroke are single events,
    /// which are noticed from 25 dB above the perception threshold on.
    #[test]
    fn what_is_small_in_it_is_noticed() {
        let _one = super::super::tests::one();
        let one = |what: Does, hard: f32| {
            let all = (0..16u64).map(|seed| {
                let mut own = Starter::new(3 + 2 * seed);
                own.does(what, 0.01, hard, 1.0);
                let mut all = vec![[0.0f32; 2]; 9600];
                all.chunks_mut(480).for_each(|block| _ = own.add(block, 480));
                super::super::felt::best(&all.iter().map(|x| x.map(|x| x * LOUDER)).collect::<Vec<_>>())
            });
            all.sum::<f32>() / 16.0
        };
        let [key, stroke, weak, kick, bang] = [(Snaps, 1.0), (Turns, 1.0), (Turns, 0.7), (Catches, 0.9), (Bangs, 0.9)].map(|(what, hard)| one(what, hard));
        println!("the key {key:.1} dB, a stroke {stroke:.1}, a weak one {weak:.1}, the kick {kick:.1}, a bang {bang:.1}");
        assert!([key, stroke, weak].iter().all(|x| *x > 25.0) && kick > stroke, "{key} {stroke} {weak} {kick}");
    }

    #[test]
    fn no_two_are_alike() {
        let _one = super::super::tests::one();
        let all: Vec<_> = (0..6).map(|s| made(&mut Starter::new(2 * s + 1), 1.4, cranks, catches, 0.28).1).collect();
        let sum = |a: &[[f32; 2]], b: &[[f32; 2]]| a.iter().zip(b).map(|(a, b)| a[0] * b[0] + a[1] * b[1]).sum::<f32>();
        assert!(all.windows(2).all(|w| sum(&w[0], &w[1]).abs() < 0.6 * (sum(&w[0], &w[0]) * sum(&w[1], &w[1])).sqrt()));
    }

    #[test]
    fn one_that_does_not_catch_turns_on_and_one_that_is_switched_off_is_nothing() {
        let _one = super::super::tests::one();
        let does = |of: &[(Does, f32, f32)], what: Does| of.iter().filter(|t| t.0 == what).count();
        // Even whirring without a detectable stroke: strokes are assumed.
        let (told, all) = made(&mut Starter::new(3), 2.0, |t| if t < 1.0 { 0.05 } else { 0.0 }, |_| 0.0, 0.28);
        assert!(does(&told, Snaps) == 1 && (5..8).contains(&does(&told, Turns)) && told.len() < 9, "{told:?}");
        assert!(top(&all[(1.2 * RATE) as usize..]) == 0.0);
        let (told, all) = made(&mut Starter::new(3), 1.0, |_| 0.0, |t| if t < 0.7 { 0.7 } else { 0.0 }, 0.004);
        assert!(told.is_empty() && top(&all) == 0.0, "{told:?}");
        // The engine splutters before it catches.
        let (told, _) = made(&mut Starter::new(3), 1.0, |_| 0.0, |t| if (0.1..0.14).contains(&t) { 0.18 } else if t > 0.3 { 0.6 } else { 0.0 }, 0.28);
        assert!(does(&told, Catches) == 1 && told[0].0 == Catches && (0.30..0.33).contains(&told[0].1), "{told:?}");
    }

    #[test]
    fn each_bang_of_a_damaged_engine_is_detected() {
        let _one = super::super::tests::one();
        let bangs = |t: f32| if (1.0..1.5).contains(&t) { 0.55 * (-((t - 1.0) % 0.1) / 0.03).exp() } else { cranks(t) };
        let (told, all) = made(&mut Starter::new(3), 2.4, bangs, catches, 0.28);
        assert_eq!(told.iter().filter(|t| t.0 == Bangs).count(), 5, "{told:?}");
        assert!(top(&all) <= 1.0);
    }

    #[test]
    fn it_goes_by_its_strength_and_off_is_nothing() {
        let _one = super::super::tests::one();
        let loud = |line: &str| {
            crate::settings::read_for_tests(line);
            let mut own = Starter::new(3);
            let all = made(&mut own, 1.6, cranks, catches, 0.28).1;
            (all.iter().map(|x| x[0] * x[0]).sum::<f32>().sqrt(), own.told())
        };
        let [off, half, whole, more] = [0, 50, 100, 200].map(|p| loud(&format!("haptics_engine_start = {}\r\n", if p == 0 { "off".to_string() } else { format!("{p}%") })));
        assert_eq!(off, (0.0, None));
        assert!((0.45..0.6).contains(&(half.0 / whole.0)) && (1.3..2.1).contains(&(more.0 / whole.0)), "{} {} {}", half.0, whole.0, more.0);
        assert!(whole.1.is_some_and(|t| t.starts_with("engine starts: 1, 5 strokes, 1 caught, fired ")));
        crate::settings::to_default(crate::settings::HAPTICS_START);
    }

    /// Change of the level of a tone by [`Thin`] (dB).
    fn leaves(hz: f32, share: f32) -> f32 {
        let mut thin = Thin::new();
        let mut all: Vec<[f32; 2]> = (0..48_000).map(|i| [0.1 * (std::f32::consts::TAU * hz * i as f32 / RATE).sin(); 2]).collect();
        all.chunks_mut(FRAME).for_each(|of| thin.step(of, 0, share));
        20.0 * (top(&all[24_000..]) / 0.1).log10()
    }

    #[test]
    fn the_blast_is_taken_out_and_what_is_sharp_comes_forward() {
        for (hz, share, is) in [(57.0, 1.0, -13.5), (210.0, 1.0, 9.8), (57.0, 0.5, -6.8), (210.0, 0.5, 4.9), (57.0, 3.0, -21.5), (210.0, 3.0, 8.0)] {
            let now = leaves(hz, share);
            assert!((now - is).abs() < 1.0, "{hz} Hz at {share}: {now} dB");
        }
        assert!(leaves(80.0, 1.0) < -5.0 && (0.0..3.0).contains(&leaves(800.0, 1.0)));
        // Off: the samples are not changed. And nothing of an earlier signal or of invalid samples remains in the
        // filters.
        let mut thin = Thin::new();
        let mut of = [[0.3, -7.0]; FRAME];
        thin.step(&mut of, 0, 0.0);
        assert_eq!(of, [[0.3, -7.0]; FRAME]);
        thin.step(&mut [[f32::NAN, 0.5]; FRAME], 0, 1.0);
        let last = (0..60).map(|_| { let mut of = [[0.0; 2]; FRAME]; thin.step(&mut of, 0, 1.0); top(&of) }).last();
        assert!(last == Some(0.0) && thin.calm);
        thin.step(&mut of, 0, 1.0);
        thin.step(&mut of, 0, 0.0);
        assert!(thin.calm);
    }

    /// When the engine catches, the title's sounds are attenuated for the kick, and are back at their full level 70 ms
    /// later.
    #[test]
    fn the_kick_stands_alone() {
        let _one = super::super::tests::one();
        let goes = |share: f32| -> Vec<f32> {
            let (mut thin, mut all) = (Thin::new(), vec![]);
            KICKS.store(50_000, Relaxed);
            for at in (0..100_000).step_by(FRAME) {
                let mut of: [[f32; 2]; FRAME] = std::array::from_fn(|i| [0.1 * (std::f32::consts::TAU * 600.0 * (at as usize + i) as f32 / RATE).sin(); 2]);
                thin.step(&mut of, at, share);
                all.extend(of.map(|x| x[0]));
            }
            KICKS.store(0, Relaxed);
            all.chunks(160).map(|c| c.iter().fold(0.0f32, |t, x| t.max(x.abs()))).collect()
        };
        let (whole, half) = (goes(1.0), goes(0.5));
        let part = |of: &[f32], from: f32| of[((50_000.0 + from * RATE) / 160.0) as usize] / of[250];
        assert!([-0.01, 0.08].iter().all(|t| (part(&whole, *t) - 1.0).abs() < 0.03) && (part(&whole, 0.02) - UNDER).abs() < 0.03 && (0.6..0.95).contains(&part(&whole, 0.058)), "{whole:?}");
        assert!((part(&half, 0.02) - 0.5 * (1.0 + UNDER)).abs() < 0.03 && goes(0.0).iter().skip(1).all(|x| (x - 0.1).abs() < 0.002));
    }

    /// With the measured resonance of the controller applied to the signal, the vibration ends with the grain.
    #[test]
    fn it_does_not_ring() {
        let rings = |dries: bool| {
            let mut grains = Grains::new(3);
            grains.hit(0.0, 170.0, Crisp, 1.0, 0.0);
            let mut all = vec![[0.0f32; 2]; 4800];
            grains.add(&mut all, 1.0);
            let (mut dry, mut pad) = (dry(), Filter::hill(RINGS[0], RINGS[1] * 10.0f32.powf(-11.4 / 40.0), -11.4));
            // The inverse of [`dry`]: it corresponds to the resonance, except far below it.
            pad.becomes(Filter::hill(RINGS[0], RINGS[1] / 10.0f32.powf(11.4 / 40.0), 11.4));
            let of: Vec<f32> = all.iter().map(|x| pad.step(0, if dries { dry.step(0, x[0]) } else { x[0] })).collect();
            of[480..].iter().map(|x| x * x).sum::<f32>().sqrt() / of[..480].iter().map(|x| x * x).sum::<f32>().sqrt()
        };
        assert!(rings(true) < 0.02 && rings(false) > 5.0 * rings(true), "{} {}", rings(true), rings(false));
    }

    #[test]
    fn each_sound_is_the_part_that_it_is() {
        let of = |bank: u32, pack: u16| part(What::Bank(bank), || Some(pack));
        assert_eq!([of(42, 204), of(1027, 214), of(1041, 214), of(877, 215), of(907, 215), of(35, 204)], [Some(Part::Starter), Some(Part::Engine), Some(Part::Engine), None, None, None]);
        assert_eq!((part(What::Made, || Some(214)), part(What::Piece(42), || Some(214))), (None, None));
        begins(77, What::Bank(1027), 5 << 16 | 3, || None);
        assert_eq!(plays(77), Some(Part::Engine));
        begins(77, What::Bank(433), 0, || None);
        assert_eq!((plays(77), plays(u16::MAX)), (None, None));
    }
}
