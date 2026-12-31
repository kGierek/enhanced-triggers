//! Fishing: single events for the cast, the lure on the water, the bite, the pull of the fish and the end of the line,
//! and one click per tooth of the reel. Nothing between them.
//!
//! While the rod is in use the title's own sounds of it are muted (level.rs), whatever kind they are filed under: the
//! tug of a fish is one of the loudest sounds of the title and would saturate the actuators, and the click of the reel
//! is too faint to be noticed. They are evaluated before (kinds.rs), as they show best what happens:
//!
//! - the reel has one click per tooth ([`TOOTH`]), 8 per turn and up to 14 per second: ours are played at the same
//!   positions, and are stronger at a fast reel ([`FASTER`]),
//! - a hiss while the fish takes line (kind `Parachute`),
//! - a whirr when the line goes out ([`WHIRRS`]),
//! - the tug of a fish, by its level alone (src/fishing.rs).
//!
//! All other events are reported by src/fishing.rs and src/tackle.rs.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};

use super::grain::{Grains, Shape::*};
use super::heard::{Begun, Reader, What};
use super::kinds::Kind;
use super::rain::{RATE, mix};
use super::{FRAME, LOUDER, RING};

/// An event on the line.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Event {
    /// The line goes out.
    Cast,
    /// The lure reaches the water.
    Splash,
    /// A fish tests the bait: too early to strike.
    Nibble,
    /// It bites.
    Bite,
    /// Another tug after the bite, until the strike.
    Tug,
    /// The strike has hooked it.
    Hooked,
    /// It pulls: strength from 0 to 1, side from -1 (left) to 1 (right).
    Pull { strength: f32, side: f32 },
    /// The line breaks under too much tension.
    Breaks,
    /// The player cuts the line.
    Cut,
    /// The fish is out of the water; its size from 0 to 1.
    Landed(f32),
}

impl Event {
    /// As a number of 12 bits, never 0: the event, its strength or size (0 to 15), and its side (1 to 15, 8: both).
    fn number(self) -> u64 {
        let (is, part, side) = match self {
            Event::Cast => (1, 0.0, 0.0),
            Event::Splash => (2, 0.0, 0.0),
            Event::Nibble => (3, 0.0, 0.0),
            Event::Bite => (4, 0.0, 0.0),
            Event::Tug => (5, 0.0, 0.0),
            Event::Hooked => (6, 0.0, 0.0),
            Event::Pull { strength, side } => (7, strength, side),
            Event::Breaks => (8, 0.0, 0.0),
            Event::Cut => (9, 0.0, 0.0),
            Event::Landed(size) => (10, size, 0.0),
        };
        is | ((part.clamp(0.0, 1.0) * 15.0).round() as u64) << 4 | ((side.clamp(-1.0, 1.0) * 7.0 + 8.0).round() as u64) << 8
    }

    fn of(number: u64) -> Option<Self> {
        let (part, side) = ((number >> 4 & 15) as f32 / 15.0, ((number >> 8 & 15) as f32 - 8.0) / 7.0);
        Some(match number & 15 {
            1 => Event::Cast,
            2 => Event::Splash,
            3 => Event::Nibble,
            4 => Event::Bite,
            5 => Event::Tug,
            6 => Event::Hooked,
            7 => Event::Pull { strength: part, side },
            8 => Event::Breaks,
            9 => Event::Cut,
            10 => Event::Landed(part),
            _ => return None,
        })
    }
}

/// Events on their way to the sound thread: the event in bits 0 to 11, the mixer frame from bit 16 on; 0: free.
static EVENTS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

/// From src/fishing.rs (sending thread) and src/tackle.rs (script threads).
pub(crate) fn happens(event: Event) {
    let is = event.number() | RING.got() << 16;
    let _ = EVENTS.iter().any(|to| to.compare_exchange(0, is, Release, Relaxed).is_ok());
}

/// The oldest event that has not been handled yet.
fn next() -> Option<Event> {
    let oldest = EVENTS.iter().filter(|e| e.load(Relaxed) != 0).min_by_key(|e| e.load(Relaxed) >> 16)?;
    Event::of(oldest.swap(0, Acquire))
}

/// For the tests of fishing.rs and tackle.rs: all events that have not been handled yet, the oldest first; and the lock
/// of all tests that use the mixer's clock or these events.
#[cfg(test)]
pub(crate) fn waiting() -> Vec<Event> {
    std::iter::from_fn(next).collect()
}
#[cfg(test)]
pub(crate) fn alone() -> std::sync::MutexGuard<'static, ()> {
    super::tests::one()
}

/// Speed of the reel as a share of its full speed (negative: line runs out), and tension of the line (0 to 1); and the
/// mixer frame until which both are valid, and with them the rod counts as in use.
static REEL: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static UNTIL: AtomicU64 = AtomicU64::new(0);
/// The reel pulls in a hooked fish.
static LOADED: AtomicBool = AtomicBool::new(false);
/// Validity of one report (frames): the sending thread renews it about every 5 ms.
const VALID: u64 = 24_000;

/// Whether the effects of this module are played: with this feel and with the option enabled.
pub(crate) fn is_on() -> bool {
    crate::settings::haptics_fishing() > 0.0 && super::is_new()
}

/// From src/fishing.rs, on the sending thread: speed of the reel and tension while the rod is in use; None: it is not.
pub(crate) fn state(is: Option<[f32; 2]>) {
    let is = is.filter(|_| is_on());
    REEL.iter().zip(is.unwrap_or_default()).for_each(|(to, x)| to.store(x.to_bits(), Relaxed));
    UNTIL.store(if is.is_some() { RING.got() + VALID } else { 0 }, Relaxed);
}

/// From src/fishing.rs, on the sending thread: whether the reel pulls in a hooked fish.
pub(crate) fn load(is: bool) {
    LOADED.store(is, Relaxed);
}

pub(super) fn in_use() -> bool {
    RING.got() < UNTIL.load(Relaxed)
}

/// Whether a haptic sound of the title is muted when it begins: while the rod is in use, all of the kinds under which
/// its sounds are filed. Steps, water, weather, vehicles and fights go on.
pub(super) fn muted(kind: Kind) -> bool {
    matches!(kind, Kind::Other | Kind::Handling | Kind::Parachute | Kind::Menus) && in_use()
}

/// Whether this sound of the title is that of the reel, which is muted also while the rod is not in use: with a landed fish
/// in the hand the title plays it as the camera is turned.
pub(super) fn reels(what: What) -> bool {
    what == TOOTH && is_on()
}

/// The title's sound of one tooth of the reel: 8 ms, louder at higher speed.
const TOOTH: What = What::Piece(0x22CF_DC29);
/// The title's whirr as the line goes out, about 0.7 s.
const WHIRRS: [What; 2] = [What::Piece(0x13BB_2756), What::Piece(0x31FF_1BC8)];
/// Level in the title's mix from which on a tooth and the hiss of the line count, and the level of the loudest hiss.
const AUDIBLE: f32 = 0.02;
const HISS: [f32; 2] = [0.05, 0.50];
/// Shortest time between two teeth (frames); at full speed it is 70 ms.
const BETWEEN: u64 = 2160;

/// Teeth on their way to the sound thread: the position in the mixer's stream, from 1 on; 0: free. And the position of
/// the last one.
static TEETH: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
static LAST: AtomicU64 = AtomicU64::new(0);
/// Level of the hiss, and the mixer frame of its last report.
static RUNS_AT: (AtomicU32, AtomicU64) = (AtomicU32::new(0), AtomicU64::new(0));
/// The whirr has begun.
static WHIRRED: AtomicBool = AtomicBool::new(false);

/// From kinds.rs, on the mixer's thread, for each voice and frame while the rod is in use: `loud` is its highest sample
/// times `gain`, before any strength of the mod.
pub(super) fn plays(what: What, kind: Kind, samples: &[f32; FRAME], gain: f32, loud: f32) {
    let at = RING.got();
    match what {
        _ if !muted(kind) || !(loud >= AUDIBLE) => {}
        TOOTH => {
            // The position of the click within the frame. A click that began in the previous frame is not a new one.
            let first = samples.iter().position(|x| x.abs() * gain >= 0.5 * loud).unwrap_or(0) as u64;
            let last = LAST.load(Relaxed);
            if last == 0 || at + first + 1 >= last + BETWEEN {
                LAST.store(at + first + 1, Relaxed);
                let _ = TEETH.iter().any(|to| to.compare_exchange(0, at + first + 1, Release, Relaxed).is_ok());
            }
        }
        _ if kind == Kind::Parachute => {
            RUNS_AT.0.store(loud.to_bits(), Relaxed);
            RUNS_AT.1.store(at + 1, Relaxed);
        }
        _ if WHIRRS.contains(&what) => WHIRRED.store(true, Relaxed),
        _ => crate::fishing::hears(loud),
    }
}

/// For src/fishing.rs: whether the title's whirr of a line that goes out has begun since the last call.
pub(crate) fn whirred() -> bool {
    WHIRRED.swap(false, Relaxed)
}

/// How fast the fish takes line, by the title's hiss: a share of the fastest; 0: not at all.
fn hiss() -> f32 {
    let at = RUNS_AT.1.load(Relaxed);
    if at == 0 || RING.got() > at + 4800 {
        return 0.0;
    }
    let level = f32::from_bits(RUNS_AT.0.load(Relaxed));
    if level < HISS[0] { 0.0 } else { (level / HISS[1]).min(1.0) }
}

/// Shortest time between two clicks (s). The teeth of a fast reel follow every 70 to 80 ms.
const APART: f32 = 0.055;
/// Amplitude of a click (1: full scale), and its lean to the right hand, which turns the reel: without load, and with a
/// fish on the hook. The amplitude rises by [`FASTER`] while the time between two clicks falls from the first to the second
/// of these values (s): the hand that turns the stick quickly notices less.
const LEVEL: [f32; 2] = [0.250, 0.480];
const FASTER: (f32, [f32; 2]) = (0.45, [0.15, 0.075]);
const REEL_SIDE: [f32; 2] = [0.5, 0.15];
/// One click: frequency (Hz) without and with full tension.
const CLICK: [f32; 2] = [172.0, 208.0];
/// Line that runs out: clicks per second at the lowest and at the highest speed, amplitude, and frequency relative to
/// that of reeling in. At higher rates single clicks would merge into a hum.
const RUNS: [f32; 2] = [6.0, 13.0];
const RUN: f32 = 0.111;
const HIGHER: f32 = 1.12;
/// Without the title's sound of the teeth: clicks per second at the lowest and at full speed, by the speed that the
/// script reports, and time (s) of reeling after which this applies.
const CLICKS: [f32; 2] = [2.5, 14.0];
const ALONE: f32 = 0.7;
/// Speed below which the reel counts as stopped.
const STILL: f32 = 0.04;
/// Pause of the clicks after an event (s), so that it stands alone; after the line has broken or has been cut, or the
/// fish has been landed, the longer one.
const PAUSES: [f32; 2] = [0.12, 0.60];
/// Highest lean of an event to one side: the other hand still has half the level (6 dB less).
const LEAN: f32 = 0.6;

/// Factor of the amplitude of a click `since` seconds after the last one.
fn faster(since: f32) -> f32 {
    let (more, [from, to]) = FASTER;
    1.0 + more * ((from - since) / (from - to)).clamp(0.0, 1.0)
}

/// Fishing on the sound thread.
pub(super) struct Fishing {
    grains: Grains,
    /// Teeth that are still to be played (positions in the mixer's stream), the position of the last one, and that of
    /// the last one with a click.
    teeth: Vec<u64>,
    last: u64,
    clicked: u64,
    /// Without teeth: progress to the next click (in clicks), and time (s) for which the reel has been turning.
    turned: f32,
    turns: f32,
    /// Remaining pause of the clicks (s).
    pause: f32,
    /// Counted for the log file: events and clicks.
    count: [u32; 2],
    trace: Trace,
}

/// Only used in diagnostic builds: writes the title's haptic sounds while the line is out to the log file, to identify those
/// of the rod.
struct Trace {
    heard: Reader,
    /// Sounds that have begun: written down once they have reached their peak.
    begun: Vec<Begun>,
    /// Sounds and waveforms written so far, and how often each.
    known: Vec<(u64, u16, u8)>,
}

impl Trace {
    /// Time (s) after which a sound has reached its peak, and how often each one is written down.
    const PEAK: f32 = 0.25;
    const OFTEN: u8 = 6;

    fn step(&mut self, out: bool) {
        self.begun.extend(self.heard.by_ref().filter(|_| out));
        while self.begun.first().is_some_and(|b| b.ago() >= Self::PEAK) {
            let sound = self.begun.remove(0);
            let (what, wave) = (sound.what.number(), sound.wave);
            let i = self.known.iter().position(|k| (k.0, k.1) == (what, wave)).unwrap_or_else(|| {
                self.known.push((what, wave, 0));
                self.known.len() - 1
            });
            if self.known[i].2 < Self::OFTEN {
                self.known[i].2 += 1;
                let [left, right] = sound.loud();
                tracing::info!("TEST fishing: {:?} no {wave} {:?}, peak {left:.3} {right:.3}, {:.0} Hz, {:.2} s ago", sound.what, sound.kind, sound.hz, sound.ago());
            }
        }
    }
}

impl Fishing {
    pub(super) fn new(seed: u64) -> Self {
        // Events from before the start are outdated.
        while next().is_some() {}
        TEETH.iter().for_each(|t| t.store(0, Relaxed));
        Self { grains: Grains::new(seed), teeth: vec![], last: 0, clicked: 0, turned: 0.0, turns: 0.0, pause: 0.0, count: [0; 2], trace: Trace { heard: Reader::new(), begun: vec![], known: vec![] } }
    }

    /// Before each block of `frames` at the position `from` of the mixer's stream: new events and the clicks of the
    /// reel. `share`: configured strength; None: not with this feel.
    pub(super) fn hears(&mut self, from: u64, frames: usize, share: Option<f32>) {
        let (out, share, passed) = (in_use(), share.unwrap_or(0.0), frames as f32 / RATE);
        self.pause = (self.pause - passed).max(0.0);
        while let Some(event) = next() {
            if share > 0.0 {
                if super::measure::ON {
                    tracing::info!("fishing: {event:.2?}");
                }
                self.event(event, share);
            }
        }
        let mut teeth: Vec<u64> = std::mem::take(&mut self.teeth);
        teeth.extend(TEETH.iter().filter(|t| t.load(Relaxed) != 0).map(|t| t.swap(0, Acquire) - 1));
        teeth.sort_unstable();
        for at in teeth {
            if at >= from + frames as u64 {
                self.teeth.push(at);
            } else if out && share > 0.0 {
                self.tooth(at, at.saturating_sub(from) as f32 / RATE, share);
            }
        }
        let [speed, tension] = [0, 1].map(|i| f32::from_bits(REEL[i].load(Relaxed)));
        if out && share > 0.0 && from.saturating_sub(self.last) as f32 > 0.2 * RATE {
            self.runs(passed, speed, hiss().max(-speed), tension, share);
        } else {
            (self.turned, self.turns) = (0.8, 0.0);
        }
        if super::measure::ON {
            self.trace.step(out);
        }
    }

    /// A tooth of the reel, `after` this many seconds.
    fn tooth(&mut self, at: u64, after: f32, share: f32) {
        self.last = at;
        if self.pause > 0.0 || (at.saturating_sub(self.clicked) as f32) < APART * RATE {
            return;
        }
        let since = at.saturating_sub(std::mem::replace(&mut self.clicked, at)) as f32 / RATE;
        let tension = f32::from_bits(REEL[1].load(Relaxed)).clamp(0.0, 1.0);
        self.click(after, mix(CLICK, tension), LEVEL[usize::from(LOADED.load(Relaxed))] * faster(since) * share);
    }

    fn click(&mut self, after: f32, hz: f32, loud: f32) {
        self.count[1] += 1;
        let [hz, loud] = [(hz, 0.03), (loud, 0.05)].map(|(x, by)| x * self.grains.unlike(by));
        self.grains.hit(after, hz, Crisp, loud, REEL_SIDE[usize::from(LOADED.load(Relaxed))]);
    }

    /// Clicks without the title's teeth, at most one per block: while the fish takes line (`out`: share of the
    /// fastest), or while the player reels in and the title does not play its sound of it.
    fn runs(&mut self, passed: f32, speed: f32, out: f32, tension: f32, share: f32) {
        let alone = self.last == 0 && speed >= STILL;
        self.turns = if alone { self.turns + passed } else { 0.0 };
        let (rate, hz, loud) = if out > 0.0 {
            (mix(RUNS, out.min(1.0)), HIGHER * CLICK[0], RUN)
        } else if self.turns > ALONE {
            let rate = mix(CLICKS, speed.min(1.0));
            (rate, mix(CLICK, tension.clamp(0.0, 1.0)), LEVEL[usize::from(LOADED.load(Relaxed))] * faster(1.0 / rate))
        } else {
            // The first click follows shortly after the reel starts to turn.
            self.turned = 0.8;
            return;
        };
        let left = (1.0 - self.turned) / rate;
        if left > passed || self.pause > 0.0 {
            self.turned = (self.turned + rate * passed).min(1.0);
            return;
        }
        self.turned = rate * (passed - left.max(0.0));
        self.click(left.max(0.0), hz, loud * share);
    }

    /// The sound of an event. Frequencies in Hz, amplitudes as a share of full scale at 100%.
    fn event(&mut self, event: Event, share: f32) {
        self.count[0] += 1;
        let ends = matches!(event, Event::Breaks | Event::Cut | Event::Landed(_));
        self.pause = PAUSES[usize::from(ends)];
        let g = &mut self.grains;
        let [hz, time] = [0.05, 0.10].map(|by| g.unlike(by));
        match event {
            // The tip of the rod snaps forward: a click, then a lighter low pulse.
            Event::Cast => g.strike(0.0, (190.0 * hz, Crisp, 0.34 * share), (84.0 * hz, Round, 0.21 * share), 0.010, 0.0),
            // Soft, with the weight in the second pulse.
            Event::Splash => g.strike(0.0, (118.0 * hz, Round, 0.102 * share), (70.0 * hz, Round, 0.213 * share), 0.011, 0.0),
            // One or two light taps.
            Event::Nibble => {
                let taps = 1 + usize::from(g.dice.roll() < 0.5);
                for (at, part) in [(0.0, 1.0), (0.115 * time, 0.8)].into_iter().take(taps) {
                    g.strike(at, (128.0 * hz, Round, 0.108 * part * share), (82.0 * hz, Round, 0.120 * part * share), 0.009, 0.0);
                }
            }
            // Two tugs, the second one stronger.
            Event::Bite => {
                g.strike(0.0, (132.0 * hz, Round, 0.12 * share), (62.0 * hz, Thud, 0.26 * share), 0.004, 0.0);
                g.strike(0.145 * time, (132.0 * hz, Round, 0.15 * share), (59.0 * hz, Thud, 0.33 * share), 0.004, 0.0);
            }
            Event::Tug => g.strike(0.0, (132.0 * hz, Round, 0.12 * share), (61.0 * hz, Thud, 0.26 * share), 0.004, 0.0),
            // The rod bends under the weight of the fish: the longest of the pulses.
            Event::Hooked => g.strike(0.0, (128.0 * hz, Round, 0.15 * share), (58.0 * hz, Heavy, 0.33 * share), 0.004, 0.0),
            Event::Pull { strength, side } => {
                let loud = mix([0.145, 0.30], strength) * share;
                g.strike(0.0, (124.0 * hz, Round, 0.4 * loud), (mix([68.0, 60.0], strength) * hz, Thud, loud), 0.004, side.clamp(-1.0, 1.0) * LEAN);
            }
            // A hard, short crack, and the rod springs back.
            Event::Breaks => {
                g.call_off();
                g.strike(0.0, (236.0 * hz, Crisp, 0.54 * share), (152.0 * hz, Crisp, 0.38 * share), 0.004, 0.0);
                g.hit(0.015, 98.0 * hz, Round, 0.21 * share, 0.0);
            }
            // Two snips, at the interval of the two pulses in the triggers (`trigger::SNIP`, 5 Hz).
            Event::Cut => {
                g.call_off();
                g.hit(0.0, 224.0 * hz, Crisp, 0.36 * share, 0.0);
                g.hit(0.2, 210.0 * hz, Crisp, 0.40 * share, 0.0);
            }
            Event::Landed(size) => {
                g.call_off();
                let loud = mix([0.215, 0.33], size) * share;
                g.strike(0.0, (104.0 * hz, Round, 0.35 * loud), (mix([66.0, 57.0], size) * hz, Thud, loud), 0.004, 0.0);
            }
        }
    }

    /// Adds events and clicks to `block`; returns how strong they are going to be soon (order.rs).
    pub(super) fn add(&mut self, block: &mut [[f32; 2]]) -> f32 {
        self.grains.blend(block);
        self.grains.soon(super::order::AHEAD) / LOUDER
    }

    /// Line for the log file: events and clicks since the last call; None: none.
    pub(super) fn told(&mut self) -> Option<String> {
        let [events, clicks] = std::mem::take(&mut self.count);
        (events + clicks > 0).then(|| format!("fishing: {events} events, {clicks} clicks of the reel"))
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::{PI, TAU};

    use super::super::felt;
    use super::*;

    /// Frames that the title's mixer produces at once.
    const BLOCK: usize = 256;

    /// The title's mixer and the sound thread behind it, reserved for one test.
    struct Pad {
        fishing: Fishing,
        _one: std::sync::MutexGuard<'static, ()>,
    }

    impl Drop for Pad {
        fn drop(&mut self) {
            state(None);
            crate::settings::to_default(crate::settings::HAPTICS_FEEL);
        }
    }

    impl Pad {
        /// With the feel "clear", the only one that has these sounds.
        fn new() -> Self {
            let one = super::super::tests::one();
            crate::settings::read_for_tests("haptics_feel = clear\r\n");
            RING.push(&[0.0; BLOCK], &[0.0; BLOCK]);
            state(None);
            LAST.store(0, Relaxed);
            RUNS_AT.1.store(0, Relaxed);
            load(false);
            Self { fishing: Fishing::new(7), _one: one }
        }

        /// Runs this many blocks and returns the output, 1 being full scale of the actuators; `each` is called before
        /// each of them.
        fn goes(&mut self, blocks: usize, share: Option<f32>, mut each: impl FnMut(usize)) -> Vec<[f32; 2]> {
            let mut all = Vec::new();
            for n in 0..blocks {
                each(n);
                RING.push(&[0.0; BLOCK], &[0.0; BLOCK]);
                self.fishing.hears(RING.got() - BLOCK as u64, BLOCK, share);
                let mut block = [[0.0; 2]; BLOCK];
                block.chunks_mut(128).for_each(|piece| _ = self.fishing.add(piece));
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
            }
            all
        }

        /// A single event, with half a second after it.
        fn one(&mut self, event: Event) -> Vec<[f32; 2]> {
            self.goes(20, Some(1.0), |_| state(None));
            self.goes(94, Some(1.0), |n| if n == 0 { happens(event) })
        }

        /// The reel at this speed for so many seconds, without the title's sound of its teeth.
        fn reel(&mut self, speed: f32, tension: f32, seconds: f32) -> Vec<[f32; 2]> {
            self.goes((seconds * 187.5) as usize, Some(1.0), |_| state(Some([speed, tension])))
        }

        /// The title's sound of teeth at these times (s): clicks of 8 ms with this level in its mix.
        fn teeth(&mut self, times: &[f32], level: f32, seconds: f32) -> Vec<[f32; 2]> {
            self.goes((seconds * 187.5) as usize, Some(1.0), |n| {
                state(Some([0.0; 2]));
                let samples: [f32; BLOCK] = std::array::from_fn(|i| {
                    let t = (n * BLOCK + i) as f32 / RATE;
                    times.iter().map(|at| t - at).filter(|t| (0.0..0.008).contains(t)).map(|t| (TAU * 300.0 * t).sin() * (PI * t / 0.008).sin().powi(2)).sum()
                });
                let loud = level * samples.iter().fold(0.0f32, |m, x| m.max(x.abs()));
                plays(TOOTH, Kind::Other, &samples, level, loud);
            })
        }
    }

    const PULL: Event = Event::Pull { strength: 1.0, side: 0.0 };
    const ALL: [Event; 10] =
        [Event::Cast, Event::Splash, Event::Nibble, Event::Bite, Event::Tug, Event::Hooked, PULL, Event::Breaks, Event::Cut, Event::Landed(0.4)];

    fn hand(of: &[[f32; 2]], i: usize) -> Vec<f32> {
        of.iter().map(|x| x[i]).collect()
    }

    /// Sections (s) in which there is sound, separated by at least `apart` seconds of silence.
    fn sections(of: &[[f32; 2]], apart: f32) -> Vec<[f32; 2]> {
        let mut all: Vec<[f32; 2]> = vec![];
        for (i, _) in of.iter().enumerate().filter(|(_, x)| x[0].abs().max(x[1].abs()) > 0.004) {
            let at = i as f32 / RATE;
            match all.last_mut().filter(|l| at - l[1] < apart) {
                Some(last) => last[1] = at,
                None => all.push([at; 2]),
            }
        }
        all
    }

    #[test]
    fn events_are_transferred_unchanged() {
        let _pad = Pad::new();
        for event in ALL.into_iter().chain([-1.0, -0.43, 0.0, 1.0].map(|side| Event::Pull { strength: 0.6, side })) {
            happens(event);
            match (next(), event) {
                (Some(Event::Pull { strength: a, side: x }), Event::Pull { strength: b, side: y }) => assert!((a - b).abs() < 0.04 && (x - y).abs() < 0.08, "{a} {b}, {x} {y}"),
                (Some(Event::Landed(a)), Event::Landed(b)) => assert!((a - b).abs() < 0.04),
                (is, meant) => assert_eq!(is, Some(meant)),
            }
        }
        assert_eq!(next(), None);
        // The oldest one first, and more of them than there is room for.
        happens(Event::Bite);
        RING.push(&[0.0; BLOCK], &[0.0; BLOCK]);
        (0..20).for_each(|_| happens(Event::Tug));
        assert_eq!((next(), std::iter::from_fn(next).count()), (Some(Event::Bite), EVENTS.len() - 1));
    }

    /// Strength in dB above the threshold (felt.rs), length and balance of each event. A nibble is clearly weaker than
    /// a bite; no single event is shorter than 25 ms or in one hand only.
    #[test]
    fn each_event_has_its_strength() {
        let mut pad = Pad::new();
        let pull = |strength: f32, side: f32| Event::Pull { strength, side };
        let mut far = vec![];
        for (event, expected) in [
            (Event::Cast, 32.5), (Event::Splash, 32.5), (Event::Nibble, 27.7), (Event::Bite, 35.7), (Event::Tug, 34.0), (Event::Hooked, 36.5),
            (pull(0.0, 0.0), 29.5), (pull(1.0, 0.0), 35.0), (pull(1.0, -1.0), 35.0), (Event::Breaks, 34.0), (Event::Cut, 32.0), (Event::Landed(0.0), 32.3), (Event::Landed(1.0), 35.5),
        ] {
            let all: Vec<_> = (0..10).map(|_| pad.one(event)).collect();
            let [left, right] = [0, 1].map(|i| all.iter().map(|of| felt::over(&hand(of, i))).sum::<f32>() / 10.0);
            let (is, apart) = (left.max(right), (left - right).abs());
            let long = all.iter().map(|of| { let s = sections(of, 0.3); s.last().unwrap()[1] - s[0][0] }).fold(f32::MAX, f32::min);
            println!("{event:?}: {is:.1} dB, {apart:.1} dB between the hands, {:.0} ms at least", long * 1000.0);
            if (is - expected).abs() > 1.0 || apart > 6.5 || !(0.025..0.35).contains(&long) {
                far.push(format!("{event:?}: {is:.1}, not {expected}; {apart:.1} between the hands; {long:.3} s"));
            }
        }
        assert!(far.is_empty(), "{}", far.join("; "));
    }

    /// A bite is two separate tugs, a nibble one or two taps, and cutting the line two snips 0.2 s apart.
    #[test]
    fn a_bite_is_two_tugs() {
        let mut pad = Pad::new();
        for _ in 0..10 {
            let [bite, nibble, cut] = [Event::Bite, Event::Nibble, Event::Cut].map(|event| sections(&pad.one(event), 0.03));
            assert!(bite.len() == 2 && (0.12..0.17).contains(&(bite[1][0] - bite[0][0])), "{bite:?}");
            assert!((1..=2).contains(&nibble.len()), "{nibble:?}");
            assert!(cut.len() == 2 && (0.198..0.202).contains(&(cut[1][0] - cut[0][0])), "{cut:?}");
        }
    }

    /// Measured times (s) of the teeth: a reel that is turned slowly, then faster and faster up to 14 per second.
    const TURNED: [f32; 26] = [
        0.10, 0.30, 0.44, 0.555, 0.651, 0.739, 0.821, 0.901, 0.977, 1.053, 1.128, 1.201, 1.273, 1.346, 1.417, 1.489, 1.560, 1.631, 1.702, 1.773, 1.843, 1.914, 1.984, 2.055, 2.125, 2.196,
    ];

    /// One click per tooth, at its position, whatever the speed of the reel: about 29 dB above the threshold and 4 to 5 dB
    /// less in the left hand, with a fish 5 dB more and 2 dB less in the left; at full speed 3 dB more.
    #[test]
    fn each_tooth_of_the_reel_is_one_click() {
        let mut pad = Pad::new();
        for (level, fish) in [(0.115, false), (0.25, false), (0.25, true)] {
            (pad.fishing.last, pad.fishing.clicked) = (0, 0);
            LAST.store(0, Relaxed);
            load(fish);
            let of = pad.teeth(&TURNED, level, 2.6);
            let at: Vec<f32> = sections(&of, 0.02).iter().map(|s| s[0]).collect();
            let teeth = TURNED.to_vec();
            assert!(at.len() == teeth.len() && at.iter().zip(&teeth).all(|(is, tooth)| (0.0..0.006).contains(&(is - tooth))), "{level}: {at:.3?}");
            let strong = |hand_of: usize, from: usize, to: usize| {
                let one = |i: usize| felt::over(&hand(&of[(teeth[i] * RATE) as usize..((teeth[i] + 0.055) * RATE) as usize], hand_of));
                (from..to).map(one).sum::<f32>() / (to - from) as f32
            };
            let [slow, fast, left] = [strong(1, 0, 3), strong(1, 14, 25), strong(0, 14, 25)];
            println!("teeth at level {level}, fish {fish}: slow {slow:.1} dB, fast {fast:.1} dB, left hand {left:.1} dB");
            let (is, less) = if fish { (33.5..35.5, 0.7..2.5) } else { (28.5..30.0, 3.5..5.5) };
            assert!(is.contains(&slow) && (2.0..4.5).contains(&(fast - slow)) && less.contains(&(fast - left)), "{slow} {fast} {left}");
        }
        load(false);
        // A click that lies across two frames of the mixer is one; a faint noise is none.
        let across: Vec<f32> = (1..10).map(|i| (i as f32 * 37.0 * BLOCK as f32 - 90.0) / RATE).collect();
        assert_eq!(sections(&pad.teeth(&across, 0.2, 2.0), 0.02).len(), across.len());
        assert_eq!(sections(&pad.teeth(&TURNED, 0.015, 2.6), 0.02).len(), 0);
    }

    /// Without the title's sound of the teeth the clicks follow the speed that the script reports.
    #[test]
    fn without_teeth_the_reel_clicks_by_its_speed() {
        let mut pad = Pad::new();
        let mut clicks = |speed: f32| {
            pad.reel(0.0, 0.0, 0.5);
            let of = pad.reel(speed, 0.0, 4.7);
            let at: Vec<f32> = sections(&of, 0.02).iter().map(|s| s[0]).collect();
            let least = at.windows(2).map(|w| w[1] - w[0]).fold(f32::MAX, f32::min);
            (at.len() as f32 / 4.0, least, at.first().copied().unwrap_or(9.0), felt::over(&hand(&of, 1)))
        };
        let [slow, half, fast] = [0.05, 0.5, 1.0].map(&mut clicks);
        println!("clicks per second, least interval, first one, dB: {slow:.3?} {half:.3?} {fast:.3?}");
        assert!((2.9..4.0).contains(&slow.0) && (7.9..9.0).contains(&half.0) && (13.4..14.6).contains(&fast.0) && fast.1 > 0.065, "{slow:?} {half:?} {fast:?}");
        assert!([slow, half, fast].iter().all(|c| (0.7..0.9).contains(&c.2)) && (28.5..30.2).contains(&slow.3) && (30.5..34.5).contains(&fast.3), "{slow:?} {half:?} {fast:?}");
        assert_eq!([0.0, 0.03, f32::NAN].map(|speed| clicks(speed).0), [0.0; 3], "it stands still");
        // As soon as the title has played a tooth, only its teeth count.
        pad.teeth(&TURNED[..3], 0.2, 1.0);
        assert!(sections(&pad.reel(1.0, 0.0, 3.0), 0.02).is_empty());
    }

    /// While the fish takes line there are more and weaker clicks, by the title's hiss or by the speed of the fish; the
    /// teeth of a reel that is turned at the same time have priority.
    #[test]
    fn a_fish_that_takes_line_is_a_faster_and_lighter_reel() {
        let mut pad = Pad::new();
        let count = |of: &[[f32; 2]]| (sections(of, 0.02).len() as f32 / 2.0, felt::over(&hand(of, 1)));
        let mut run = |speed: f32, level: f32, teeth: &[f32]| {
            pad.goes(100, Some(1.0), |_| state(None));
            let samples = [0.5f32; BLOCK];
            let of = pad.goes(375, Some(1.0), |n| {
                state(Some([speed, 0.5]));
                if level > 0.0 {
                    plays(What::Piece(0xE71B_D32A), Kind::Parachute, &samples, 2.0 * level, level);
                }
                if let Some(tooth) = teeth.iter().find(|t| ((**t * 187.5) as usize) == n) {
                    let mut samples = [0.0f32; BLOCK];
                    samples[((tooth * 187.5).fract() * BLOCK as f32) as usize] = 1.0;
                    plays(TOOTH, Kind::Other, &samples, 0.2, 0.2);
                }
            });
            count(&of)
        };
        let [faint, loud, away] = [run(0.0, 0.10, &[]), run(0.0, 0.50, &[]), run(-1.0, 0.0, &[])];
        println!("hiss 0.10 and 0.50, fish at full speed: {faint:.2?} {loud:.2?} {away:.2?}");
        assert!((6.4..8.5).contains(&faint.0) && (12.0..13.6).contains(&loud.0) && (12.0..13.6).contains(&away.0) && [faint, loud, away].iter().all(|c| (20.8..22.3).contains(&c.1)));
        assert_eq!(run(0.0, 0.03, &[]).0, 0.0, "a faint one does not count");
        let teeth: Vec<f32> = (0..20).map(|i| 0.01 + 0.1 * i as f32).collect();
        assert_eq!(run(0.0, 0.5, &teeth).0, 10.0, "only the teeth");
    }

    /// After the line has broken there is nothing for a while, and an event is never mixed with a click.
    #[test]
    fn nothing_follows_a_broken_line() {
        let mut pad = Pad::new();
        for (event, pause) in [(Event::Breaks, PAUSES[1]), (PULL, PAUSES[0])] {
            pad.reel(1.0, 1.0, 1.5);
            let of = pad.goes(187, Some(1.0), |n| {
                state(Some([1.0, 1.0]));
                if n == 0 {
                    happens(event);
                }
            });
            let all = sections(&of, 0.02);
            let after = all.iter().map(|s| s[0]).find(|at| *at > 0.05).unwrap();
            assert!((pause..pause + 0.12).contains(&after), "{event:?}: {all:?}");
        }
    }

    #[test]
    fn it_belongs_to_the_option_and_the_feel() {
        let mut pad = Pad::new();
        let out = || state(Some([1.0, 0.0]));
        let quiet = |of: Vec<[f32; 2]>| of.as_flattened().iter().all(|x| *x == 0.0);
        out();
        let kinds = [Kind::Other, Kind::Handling, Kind::Parachute, Kind::Menus, Kind::Water, Kind::Steps, Kind::Weather, Kind::Engines, Kind::Phone];
        assert_eq!(kinds.map(muted), [true, true, true, true, false, false, false, false, false], "all of the rod's, and nothing else");
        // Off, or another feel: neither a sound nor muting.
        assert!(quiet(pad.goes(94, Some(0.0), |n| if n == 0 { ALL.into_iter().for_each(happens) })) && quiet(pad.goes(94, None, |n| if n == 0 { ALL.into_iter().for_each(happens) })));
        crate::settings::read_for_tests("haptics_feel = smooth\r\n");
        out();
        assert!(!muted(Kind::Other) && quiet(pad.goes(94, Some(1.0), |_| out())), "another feel has the title's own sounds");
        crate::settings::read_for_tests("haptics_feel = clear\r\n");
        // Without a new report the state expires.
        out();
        pad.goes(100, Some(1.0), |_| ());
        assert!(!muted(Kind::Other) && quiet(pad.goes(94, Some(1.0), |_| ())));
        pad.one(Event::Tug);
        assert_eq!((pad.fishing.told().as_deref(), pad.fishing.told()), (Some("fishing: 1 events, 0 clicks of the reel"), None));
    }
}
