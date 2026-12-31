//! What follows an impact of the vehicle: sheet metal, glass, parts, and the object that was struck. The title plays each
//! of them as a voice of its own, up to 40 within half a second. A listener notices the voices that begin or rise
//! distinctly above the others: each of these moments becomes one dry grain, with a strength that follows its level.
//! The impact itself is rendered by crash.rs. What begins together with it is a part of it.
//!
//! ahead.rs supplies the level of each voice up to 100 ms before it is mixed, but that of a new voice only as it begins.
//! In shared mode, a grain at the beginning of a voice is therefore late by the lead that the output needs
//! ([`scenes::sooner`], about 50 ms), as all haptics that are made from a sound of the title. All others are in time.
//!
//! - Only banks with impacts and debris are used ([`BANKS`]). The engine, tyres, the radio and speech have others.
//! - An onset is distinct if the sum of all voices of the impact rises by [`DISTINCT`] with it, and if it is not masked by the
//!   mix of all effects. A rise of a single voice alone is hardly ever noticed.
//! - Most impacts sound like a decaying crunch after the blow, without a distinct onset. For as long as this crunch is a large
//!   part of the mix, up to [`FILLS`] grains are rendered at the rises of single voices. They follow its level and its
//!   duration, but no particular moment that is heard.
//! - There are at most 12 per second, as many weak pulses in a row are perceived as a rumble. Of several at once the
//!   strongest one is rendered.
//!
//! Without a usable sound (missing, or too quiet) crash.rs renders its generated crunch.
//!
//! The sounds of the player's own vehicle are rendered themselves instead of single grains (contacts.rs), if this is selected and the
//! title has any of the impact.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use super::ahead::{self, LOOK, Reader, SOURCES, Told};
use super::crash::Follows;
use super::grain::{self, Grains, Shape::{Crisp, Thud}};
use super::heard::What;
use super::rain::{RATE, mix};
use super::scenes::{self, PART};
use super::{FRAME, LOUDER, RING, contacts::{self, Contacts}, measure, power, things, waves};

/// Metal that deforms, drags or falls (704, 711, 885, 1503, 1561, 1642); glass and its pieces (39, 1603, 1637 to 1640);
/// posts, signs, fences and other objects that are struck (all others). Further ones: [`things::PROPS`].
const BANKS: [u32; 29] =
    [30, 39, 257, 532, 575, 576, 603, 670, 692, 697, 701, 704, 706, 707, 709, 711, 712, 718, 753, 885, 1500, 1503, 1561, 1603, 1637, 1638, 1639, 1640, 1642];
/// Wood and metal that is struck: a sound that is composed of pieces.
const STRUCK: u32 = 0x2601_4BE2;

/// Whether a sound belongs to an impact or to its debris.
pub(super) fn sort(what: What) -> bool {
    match what {
        What::Bank(bank) => BANKS.binary_search(&bank).is_ok() || things::PROPS.contains(&bank) || contacts::of(what),
        What::Piece(piece) => piece == STRUCK,
        What::Made => false,
    }
}

// ---- On the title's mixer thread -------------------------------------------

/// Whether the voices are analysed (in a vehicle, with the option on), and whether the level of the mix is needed.
static LISTENS: AtomicBool = AtomicBool::new(false);
static OPEN: AtomicBool = AtomicBool::new(false);
/// Peak of all effects in each frame of the mixer, with the number of the frame in the upper half.
static MIXED: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];

pub(super) fn listens() -> bool {
    LISTENS.load(Relaxed)
}

/// Whether the samples of this sound are needed: it is rendered here, and not from the title's own copy on the pad (level.rs).
pub(super) fn wants(what: What) -> bool {
    listens() && contacts::of(what)
}

/// Whether [`mixed`] is to be called with each frame: for a moment after an impact.
pub(super) fn open() -> bool {
    OPEN.load(Relaxed)
}

/// The sum of all effects in the frame that begins at `at`.
pub(super) fn mixed(effects: &[[f32; 2]; PART], at: u64) {
    let (frame, top) = (at / FRAME as u64, effects.as_flattened().iter().fold(0.0f32, |top, x| top.max(x.abs())));
    MIXED[frame as usize % MIXED.len()].store(u64::from(frame as u32) << 32 | u64::from(top.to_bits()), Relaxed);
}

/// Highest level of all effects within 32 ms before `at`, or before now if that is earlier; 0: not known.
fn mixed_before(at: u64) -> f32 {
    let frame = at.min(RING.got()) / FRAME as u64;
    let of = |frame: u64| Some(MIXED[frame as usize % MIXED.len()].load(Relaxed)).filter(|is| is >> 32 == u64::from(frame as u32));
    (1..=6).filter_map(|ago| of(frame.checked_sub(ago)?)).map(|is| f32::from_bits(is as u32)).fold(0.0, f32::max)
}

// ---- Onsets in the single voices -------------------------------------------

/// Minimum level of an onset, and that of a sound that makes an impact usable.
const LEAST: f32 = 0.060;
const USABLE: f32 = 0.100;
/// An onset is kept from this share of that level on, as the voice may not be at its full level yet.
const QUIET: f32 = 0.25;
/// The level of a voice is the mean peak of `NEAR` windows (5 ms), as the single peaks of a steady noise vary by a factor
/// of 1.6. It has to rise above its highest value before these windows, which decays by 36 dB in 100 ms (per window). The
/// same for the sum of all voices of the impact, 26 dB in 100 ms, up to `MASKS` windows before.
const NEAR: usize = 4;
const FADES: f32 = 0.9462;
const FADES_ALL: f32 = 0.9608;
const MASKS: u64 = 75;
/// Within this time after an onset (frames of the ring) its peak is determined, and the voice has no other one.
const GROWS: u64 = 768;
/// An onset within this time after the start of its voice (frames of the ring) is the beginning of that voice.
const BEGINS: u64 = 1024;
/// Number of windows for which the sum of the voices is kept: 340 ms.
const SLOTS: usize = 256;

#[derive(Clone, Copy)]
struct Voice {
    run: u16,
    /// Its latest windows: their peaks, and the mean levels up to each of them; and the highest mean level before them,
    /// decaying.
    near: [f32; NEAR],
    means: [f32; NEAR],
    was: f32,
    /// Number of its windows so far.
    n: u32,
    /// End of its present onset (frames of the ring).
    until: u64,
}
const SILENT: Voice = Voice { run: 0, near: [0.0; NEAR], means: [0.0; NEAR], was: 0.0, n: 0, until: 0 };

impl Voice {
    /// Processes one window with this peak. Returns its level relative to the one before, and how many windows ago it began to
    /// rise.
    fn step(&mut self, top: f32, fades: f32) -> (f32, usize) {
        let place = self.n as usize % NEAR;
        self.near[place] = top;
        self.n += 1;
        let mean = self.near.iter().sum::<f32>() / NEAR.min(self.n as usize) as f32;
        self.was = (self.was * fades).max(std::mem::replace(&mut self.means[place], mean));
        let top = self.near.iter().fold(0.0f32, |top, x| top.max(*x));
        let ago = (0..NEAR.min(self.n as usize)).rev().find(|ago| self.near[(place + NEAR - ago) % NEAR] >= 0.5 * top).unwrap_or(0);
        (mean / self.was.max(1e-6), ago)
    }
}

#[derive(Clone, Copy, Debug)]
struct Onset {
    id: u16,
    run: u16,
    /// Its time (frames of the ring), up to 100 ms ahead.
    at: u64,
    /// Its peak as mixed, and the level of the voice at that time; and its side (-1 to 1).
    loud: f32,
    gain: f32,
    side: f32,
    /// Sums for the pitch, weighted by the square of the level.
    hz: [f32; 2],
    /// It is the beginning of its voice.
    begins: bool,
    /// It has been rendered or left out.
    done: bool,
    /// For the log.
    what: What,
    wave: u16,
}

impl Onset {
    fn adds(&mut self, loud: f32, hz: f32) {
        self.loud = self.loud.max(loud);
        self.hz = [self.hz[0] + loud * loud * hz, self.hz[1] + loud * loud];
    }

    /// Its peak at the present level of the voice: many voices are not at their full level yet when they begin.
    fn now(&self) -> f32 {
        ahead::gains(self.id, self.run, self.at).map_or(self.loud, |gains| self.loud * (gains[0].max(gains[1]) / self.gain).clamp(0.25, 8.0))
    }

    /// Its pitch (Hz).
    fn hz(&self) -> f32 {
        self.hz[0] / self.hz[1].max(1e-12)
    }
}

// ---- Selection -------------------------------------------------------------

/// Time after an impact within which its debris is rendered (s).
const LONG: f32 = 0.62;
/// The sound of an impact begins within this range around it (s): with the first onset that has this share of the level of
/// the strongest one there. What begins at most `WITH_IT` later is part of the impact.
const FROM: f32 = 0.040;
const UNTIL: f32 = 0.110;
const MAIN: f32 = 0.6;
const WITH_IT: f32 = 0.045;
/// Without a sound until then (s) crash.rs renders its own crunch.
const DECIDES: f32 = 0.090;
/// Minimum time from one grain to the next (s), and the shorter one if the next is this many times as strong. A grain is
/// left out if a stronger one follows within `SOON` (s).
const APART: f32 = 0.080;
const CLOSE: f32 = 0.045;
const STRONGER: f32 = 1.6;
const SOON: f32 = 0.045;
const A_LITTLE: f32 = 1.25;
/// Required level of a voice relative to the mix of all effects, for its beginning and for a rise within it; and relative to
/// the sum of the voices of the impact before it. The rise of the voice itself, and that of the sum for a distinct onset.
const BEGINNING: f32 = 0.25;
const INSIDE: f32 = 0.38;
const SHARE: f32 = 0.5;
const RISES: f32 = 1.3;
const DISTINCT: f32 = 1.7;
/// Other onsets: their maximum number for each impact, the level of the sum relative to the mix, its rise, and the minimum
/// time since the last grain or the end of the blow (s).
const FILLS: u32 = 2;
const LARGE: f32 = 0.50;
const A_RISE: f32 = 1.15;
const PAUSE: f32 = 0.14;
/// A grain that would be later than this is left out (s).
const LATE: f32 = 0.070;

/// Strength in the stronger hand for an onset of the lower and of the higher level (dB above the perception threshold), and
/// by how much the latter is lower after the lightest impact.
const LEVELS: [f32; 2] = [0.060, 0.40];
const FELT: [f32; 2] = [28.0, 36.0];
const LIGHTER: f32 = 5.0;
/// Severity from which on this reduction ends.
const HARD: f32 = 0.60;
/// Range of the pitch (Hz), and the pitch from which on a grain is a click: glass and small parts. Below it, it is a knock.
const PITCH: [f32; 2] = [135.0, 240.0];
const CLICKS: f32 = 195.0;
/// Highest level of a grain: 1 is the full scale of the actuators.
const MOST: f32 = 0.95;
const UNLIKE: f32 = 0.05;

/// Strength of a grain of this pitch (Hz) at full scale (dB above the perception threshold, see felt.rs).
fn full(hz: f32) -> f32 {
    if hz < CLICKS { 50.8 - 0.0455 * hz } else { 48.45 - 0.0422 * hz }
}

/// Level from which on a sound of the player's own vehicle belongs to an impact, whose generated crunch is left out then.
const OWN: f32 = 0.020;
/// An impact with nothing after it.
const LIGHTEST: Follows = Follows { hard: 0.0, over: 0.030, side: 0.0 };

/// The impact whose debris is rendered.
struct Blow {
    /// Its time (frames of the ring).
    at: u64,
    of: Follows,
    /// The time at which its sound began (frames of the ring); and whether the sounds of the player's own vehicle are rendered for it.
    sound: Option<u64>,
    own: bool,
    /// Time of the last grain after the impact (s), and the level of its onset; and the number of grains without a distinct
    /// onset.
    last: (f32, f32),
    fills: u32,
    /// For the log.
    line: String,
    left: u32,
}

pub(super) struct Debris {
    told: Reader,
    voices: Vec<Voice>,
    /// Sum of the squared levels of all voices per window, with the number of the window.
    all: [(u64, f32); SLOTS],
    onsets: Vec<Onset>,
    blow: Option<Blow>,
    grains: Grains,
    pieces: waves::Reader,
    contacts: Contacts,
    /// The last impact, and its time (frames of the ring).
    struck: Option<(u64, Follows)>,
    lines: u32,
}

impl Debris {
    pub(super) fn new(seed: u64) -> Self {
        LISTENS.store(false, Relaxed);
        OPEN.store(false, Relaxed);
        Self { told: Reader::new(), voices: vec![SILENT; SOURCES], all: [(0, 0.0); SLOTS], onsets: Vec::with_capacity(256), blow: None, grains: Grains::new(seed), pieces: waves::Reader::new(), contacts: Contacts::new(contacts::VEHICLE), struck: None, lines: 0 }
    }

    /// Whether the sounds are used at all.
    pub(super) fn on(&self) -> bool {
        listens()
    }

    /// Whether the vehicle is on unpaved ground and has not touched anything for a while ([`Contacts::shakes`]); and whether it touches
    /// nothing now ([`Contacts::free`]).
    pub(super) fn shakes(&mut self, unpaved: bool, free: bool) {
        (self.contacts.shakes, self.contacts.free) = (unpaved, free);
    }

    /// How long after an impact its generated crunch has to wait at least (s).
    pub(super) fn holds(&self) -> f32 {
        if self.on() { DECIDES } else { 0.0 }
    }

    /// Called before each block, whose first sample is frame `from` of the title's mixer and which has `frames` frames.
    /// `strong`: the configured strength; 0 if the option is off, and outside of a vehicle. `new`: an impact begins in this
    /// block, and what follows it, if anything. `side`: where the vehicle was touched last. Returns the time since the impact (s) once its sound turns out to be usable:
    /// its generated crunch is left out from then on.
    pub(super) fn turn(&mut self, from: u64, frames: usize, strong: f32, new: Option<Option<Follows>>, side: f32) -> Option<f32> {
        let on = strong > 0.0;
        if LISTENS.swap(on, Relaxed) != on {
            (self.told, self.blow) = (Reader::new(), None);
            self.onsets.clear();
            self.voices.fill(SILENT);
        }
        if on {
            while let Some(told) = self.told.next() {
                self.takes(&told);
            }
        }
        for piece in self.pieces.by_ref().filter(|piece| wants(piece.what)) {
            self.contacts.takes(&piece);
        }
        if let Some(of) = new.filter(|_| on) {
            self.ends();
            self.grains.call_off();
            self.struck = Some((from, of.unwrap_or(LIGHTEST)));
            self.blow = of.map(|of| Blow { at: from, of, sound: None, own: false, last: (of.over - APART, 0.0), fills: 0, line: String::new(), left: 0 });
        }
        OPEN.store(self.blow.is_some(), Relaxed);
        let sooner = scenes::sooner();
        let mut usable = None;
        if let Some(mut blow) = self.blow.take() {
            let ago = from.saturating_sub(blow.at) as f32 / RATE;
            let near = blow.at.saturating_sub((FROM * RATE) as u64)..blow.at + (UNTIL * RATE) as u64;
            // A stronger onset can follow for as long as this range lasts.
            if from < near.end + frames as u64 {
                let there = || self.onsets.iter().filter(|o| near.contains(&o.at)).map(|o| (o.at, o.now())).filter(|o| o.1 >= USABLE);
                let most = there().fold(0.0f32, |most, o| most.max(o.1));
                let began = there().filter(|o| o.1 >= MAIN * most).map(|o| o.0).min();
                usable = began.filter(|_| blow.sound.is_none()).map(|_| ago);
                blow.sound = began.max(blow.sound);
            }
            if listens() && !blow.own && ago <= DECIDES.max(blow.of.over) && self.has_own(&near) {
                blow.own = true;
                self.grains.call_off();
                usable = Some(ago);
            }
            if !blow.own && let Some(began) = blow.sound {
                self.renders(&mut blow, began, [from, sooner], frames, strong);
            }
            self.blow = Some(blow);
            if ago > LONG {
                self.ends();
            }
        }
        // The sound of the next impact may have begun shortly before it.
        self.onsets.retain(|o| o.at + (FROM * RATE) as u64 + sooner > from);
        // The blow has priority as long as it lasts, and the level that it gives to the whole output is compensated.
        let ago = self.struck.map_or(f32::MAX, |(at, _)| from.saturating_sub(at) as f32 / RATE);
        let (over, level) = self.struck.map_or((1.0, 1.0), |(_, of)| (ago / of.over.max(0.03), power::after(of.hard, ago)));
        self.contacts.turn(from + sooner, frames, if listens() { strong / level } else { 0.0 }, over, side, |sound| contacts::is_own(sound.what, sound.id, sound.run) && !super::wheels::throws(sound.what));
        usable
    }

    /// Whether a sound of the player's own vehicle begins within this time.
    fn has_own(&self, near: &std::ops::Range<u64>) -> bool {
        self.onsets.iter().any(|o| near.contains(&o.at) && o.now() >= OWN && contacts::is_own(o.what, o.id, o.run))
    }

    /// Finds the onsets in these windows of a voice.
    fn takes(&mut self, told: &Told) {
        if !sort(told.what) {
            return;
        }
        let (Some(voice), Some(gains)) = (self.voices.get_mut(usize::from(told.id)), ahead::gains(told.id, told.run, told.at)) else { return };
        if voice.run != told.run {
            *voice = Voice { run: told.run, ..SILENT };
        }
        let gain = gains[0].max(gains[1]);
        let fades = FADES.powf(told.step / LOOK as f32);
        for (i, look) in told.looks[..told.n.min(told.looks.len())].iter().enumerate() {
            let [at, next] = [i, i + 1].map(|i| told.at + (i as f32 * told.step) as u64);
            let loud = gain * look.top;
            // From the wave alone: a change of the voice's level is no onset.
            let (rise, ago) = voice.step(look.top, fades);
            for n in at / LOOK as u64..(next / LOOK as u64).max(at / LOOK as u64 + 1) {
                let slot = &mut self.all[n as usize % SLOTS];
                *slot = (n, if slot.0 == n { slot.1 } else { 0.0 } + loud * loud);
            }
            if at < voice.until {
                if let Some(onset) = self.onsets.iter_mut().rfind(|o| (o.id, o.run) == (told.id, told.run)) {
                    onset.adds(loud, look.hz);
                }
            } else if loud >= QUIET * LEAST && rise >= RISES {
                let at = at.saturating_sub((ago as f32 * told.step) as u64);
                voice.until = at + GROWS;
                let side = grain::side(gains[0].min(gains[1]) / gain.max(1e-6)).copysign(gains[1] - gains[0]);
                let begins = told.began != 0 && at < told.began + BEGINS;
                let mut onset = Onset { id: told.id, run: told.run, at, loud: 0.0, gain: gain.max(1e-6), side, hz: [0.0; 2], begins, done: false, what: told.what, wave: told.wave };
                onset.adds(loud, look.hz);
                self.onsets.push(onset);
            }
        }
    }

    /// Peak of the sum of all voices of the impact before `at`, decaying, and within the time of an onset from there on.
    fn sums(&self, at: u64) -> [f32; 2] {
        let now = at / LOOK as u64;
        let of = |n: u64| Some(self.all[n as usize % SLOTS]).filter(|slot| slot.0 == n).map_or(0.0, |slot| slot.1.sqrt());
        let before = (1..=MASKS).filter(|ago| *ago <= now).map(|ago| of(now - ago) * FADES_ALL.powi(ago as i32));
        [before.fold(0.0, f32::max), (now..now + GROWS / LOOK as u64).map(of).fold(0.0, f32::max)]
    }

    /// Whether an onset is noticed at all, and whether it is distinct.
    fn stands(&self, onset: &Onset) -> [bool; 2] {
        let ([before, now], loud) = (self.sums(onset.at), onset.now());
        let stands = loud >= LEAST && loud >= mixed_before(onset.at) * if onset.begins { BEGINNING } else { INSIDE } && loud >= SHARE * before;
        [stands, stands && now >= DISTINCT * before]
    }

    /// Renders the strongest onset that is due in this block. `began`: the start of the impact's sound; `sooner`: by how much a
    /// grain has to be rendered before its sound.
    fn renders(&mut self, blow: &mut Blow, began: u64, [from, sooner]: [u64; 2], frames: usize, strong: f32) {
        let (start, end) = (from + sooner, from + sooner + frames as u64);
        let mut best: Option<(Onset, f32, f32, bool)> = None;
        for i in 0..self.onsets.len() {
            if self.onsets[i].done || self.onsets[i].at >= end {
                continue;
            }
            self.onsets[i].done = true;
            let onset = self.onsets[i];
            let ([stands, distinct], [before, now]) = (self.stands(&onset), self.sums(onset.at));
            let after = onset.at.saturating_sub(start) as f32 / RATE;
            // Relative to the impact, on the output's clock.
            let ago = from.saturating_sub(blow.at) as f32 / RATE + after;
            if !stands || onset.at < began + (WITH_IT * RATE) as u64 || ago < blow.of.over || ago > LONG || start.saturating_sub(onset.at) > (LATE * RATE) as u64 {
                continue;
            }
            // The voices that begin together count as one.
            let (since, loud) = (ago - blow.last.0, if distinct { now.max(onset.now()) } else { onset.now() });
            let fills = blow.fills == FILLS || since < PAUSE || now < LARGE * mixed_before(onset.at) || now < A_RISE * before;
            let apart = if loud >= STRONGER * blow.last.1 { CLOSE } else { APART };
            let soon = onset.at..onset.at + (SOON * RATE) as u64;
            let covered = self.onsets.iter().any(|o| !o.done && soon.contains(&o.at) && o.now() > A_LITTLE * loud && self.stands(o)[1]);
            if since < apart || !distinct && fills || covered || best.is_some_and(|(o, .., d)| (d, o.loud) >= (distinct, loud)) {
                blow.left += 1;
            } else {
                best = Some((Onset { loud, ..onset }, after, ago, distinct));
            }
        }
        let Some((onset, after, ago, distinct)) = best else { return };
        (blow.last, blow.fills) = ((ago, onset.loud), blow.fills + u32::from(!distinct));
        let hz = mix(PITCH, scenes::sharp(onset.hz())) * self.grains.unlike(UNLIKE);
        let lighter = LIGHTER * (1.0 - blow.of.hard / HARD).clamp(0.0, 1.0);
        let part = (onset.loud / LEVELS[0]).ln() / (LEVELS[1] / LEVELS[0]).ln();
        let felt = mix([FELT[0], FELT[1] - lighter], part.clamp(0.0, 1.0));
        // The level that the impact gives to the whole output is compensated.
        let level = 10f32.powf((felt - full(hz)) / 20.0) / power::after(blow.of.hard, ago) * strong;
        self.grains.hit(after, hz, if hz < CLICKS { Thud } else { Crisp }, level.min(MOST), onset.side);
        if measure::ON {
            let late = start.saturating_sub(onset.at) / 48;
            blow.line += &format!("; {} at {:.0} ms ({late} ms late) {felt:.0} dB at {hz:.0} Hz, {:?} no {} at {:.3}", if distinct { "distinct" } else { "filling" }, ago * 1000.0, onset.what, onset.wave, onset.loud);
        }
    }

    /// Ends the present impact.
    fn ends(&mut self) {
        if let Some(blow) = self.blow.take() && measure::ON && self.lines < 300 {
            self.lines += 1;
            match blow.sound {
                Some(at) => tracing::info!("debris: of {:.2}, sound after {} ms, {} left out{}; {}", blow.of.hard, (at as i64 - blow.at as i64) / 48, blow.left, blow.line, ahead::told()),
                None => tracing::info!("debris: of {:.2}, no sound", blow.of.hard),
            }
        }
        OPEN.store(false, Relaxed);
    }

    /// The sounds of the player's own vehicle.
    pub(super) fn contacts(&self) -> &Contacts {
        &self.contacts
    }

    /// Summary for the log since the last call.
    pub(super) fn told(&mut self) -> Option<String> {
        self.contacts.told()
    }

    /// Resets the state when the player leaves the vehicle.
    pub(super) fn rests(&mut self) {
        self.ends();
        self.contacts.leaves();
    }

    /// Expected level within the next `frames`, at the level of the title's mix (for order.rs).
    pub(super) fn soon(&self, frames: i32) -> f32 {
        (self.grains.soon(frames) / LOUDER).max(self.contacts.level())
    }

    /// Adds the grains to `block`, at the level of the title's mix.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]]) {
        self.grains.blend(block);
        self.contacts.add(block);
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::tests::{Player, title};
    use super::super::crash::{Crash, Met};
    use super::super::{felt, latency};
    use super::*;

    const METAL: What = What::Bank(704);
    const GLASS: What = What::Bank(1640);

    /// Noise from the generator of the grains, with this level at each time.
    fn noise(seed: u64, seconds: f32, level: impl Fn(f32) -> f32) -> Vec<f32> {
        let mut dice = Grains::new(seed).dice;
        (0..(seconds * RATE) as usize).map(|i| (2.0 * dice.roll() - 1.0) * level(i as f32 / RATE)).collect()
    }

    /// Hits at these times (s) with these levels, each of which decays within 30 ms, over a rattling that decays.
    fn hits(seed: u64, all: &'static [(f32, f32)]) -> Vec<f32> {
        noise(seed, 0.9, |t| all.iter().filter(|(at, _)| t >= *at).map(|(at, by)| by * (-(t - at) / 0.03).exp()).fold(0.06 * (-t / 0.3).exp(), f32::max))
    }

    /// A voice: its start (s), its sound, its wave, and its level left and right.
    type Sounds = (f32, What, Vec<f32>, [f32; 2]);

    /// Plays the voices, with impacts at these times (s), over a mix of this level, and an output that is `delay` ms late.
    /// Returns the output at 100% as at the actuators, and the times at which the sound of an impact was usable (s).
    fn plays(delay: f32, mix_is: f32, blows: &[(f32, Option<Follows>)], sounds: Vec<Sounds>) -> (Vec<[f32; 2]>, Vec<f32>) {
        let _title = title();
        latency::reset(delay);
        let mut debris = Debris::new(5);
        let mut players: Vec<_> = sounds.into_iter().enumerate().map(|(i, (at, what, wave, by))| (at, by, Player::one(40 + i as u16, what, wave))).collect();
        let (first, mut fed, mut all, mut usable) = (RING.got(), RING.got(), vec![], vec![]);
        for n in 0..300usize {
            let now = (n * FRAME) as f32 / RATE;
            for (at, by, player) in &mut players {
                if now >= *at {
                    player.frame(*by);
                }
            }
            if open() {
                mixed(&[[mix_is; 2]; PART], RING.got());
            }
            ahead::frame([usize::from(listens()), 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            // The output is 5 to 10 ms behind the mixer.
            while fed + 720 <= RING.got() {
                let when = |at: f32| first + (at * RATE) as u64;
                let new = blows.iter().find(|(at, _)| (fed..fed + 480).contains(&when(*at))).map(|(_, of)| *of);
                usable.extend(debris.turn(fed, 480, 1.0, new, 0.0).map(|_| (fed - first) as f32 / RATE));
                let mut block = [[0.0; 2]; 480];
                debris.add(&mut block);
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
                fed += 480;
            }
        }
        debris.turn(fed, 480, 0.0, None, 0.0);
        latency::reset(0.0);
        (all, usable)
    }

    /// Times (s) and strengths (dB) of the grains in the left hand.
    fn grains(of: &[[f32; 2]]) -> Vec<(f32, f32)> {
        in_hand(of, 0)
    }

    fn in_hand(of: &[[f32; 2]], hand: usize) -> Vec<(f32, f32)> {
        // One value per ms.
        let levels = felt::levels(&of.iter().map(|x| x[hand]).collect::<Vec<_>>(), 3);
        let (mut all, mut last) = (Vec::<(f32, f32)>::new(), 0);
        for (i, x) in levels.iter().enumerate().filter(|(_, x)| **x > 18.0) {
            if i - last > 20 || all.is_empty() {
                all.push((i as f32 / 1000.0, *x));
            } else if let Some(top) = all.last_mut() {
                top.1 = top.1.max(*x);
            }
            last = i;
        }
        all
    }

    /// The hits of an impact at 0.30 s, whose sound begins 50 ms later: two within the impact, then five more in two
    /// voices, and one in a voice that begins last.
    const FIRST: &[(f32, f32)] = &[(0.0, 0.9), (0.03, 0.7), (0.10, 0.6), (0.28, 0.5), (0.46, 0.35)];
    const SECOND: &[(f32, f32)] = &[(0.19, 0.8), (0.37, 0.6)];
    const LAST: &[(f32, f32)] = &[(0.0, 0.5)];
    const DUE: [f32; 6] = [0.45, 0.54, 0.63, 0.72, 0.81, 0.90];
    const HIT: Follows = Follows { hard: 0.5, over: 0.085, side: 0.0 };

    fn impact(seed: u64, from: f32, by: f32) -> Vec<Sounds> {
        let of = |after: f32, what, wave, level: f32| (from + after, what, wave, [level * by; 2]);
        vec![of(0.05, METAL, hits(seed, FIRST), 0.6), of(0.05, What::Bank(603), hits(seed + 1, SECOND), 0.4), of(0.60, GLASS, hits(seed + 2, LAST), 0.5)]
    }

    /// In shared mode the hits within a voice are rendered earlier by the lead that the output needs, and the beginning of a
    /// voice as soon as it is known.
    #[test]
    fn each_hit_after_the_blow_is_one_grain_at_its_time() {
        for (delay, lead) in [(20.0, 0.0), (72.0, 0.052)] {
            for seed in 1..6 {
                let (all, usable) = plays(delay, 0.1, &[(0.30, Some(HIT))], impact(seed, 0.30, 1.0));
                let made = grains(&all);
                assert!(made.len() == DUE.len() && usable.len() == 1 && usable[0] < 0.37, "{delay} {seed}: {made:?} {usable:?}");
                for (n, ((at, felt), due)) in made.iter().zip(DUE).enumerate() {
                    let late = at - (due - lead);
                    assert!((0.0..if n == 5 { lead + 0.006 } else { 0.006 }).contains(&late) && (29.0..37.0).contains(felt), "{delay} {seed}: {n} is {late} s late, {felt} dB");
                }
                // The strength follows that of the sound.
                assert!(made[0].1 > made[4].1 + 1.0, "{made:?}");
            }
        }
    }

    /// A voice that reaches its full level only after its first frame: its hits are known before that, and have the full level.
    #[test]
    fn a_voice_that_fades_in_has_its_hits() {
        let _title = title();
        latency::reset(20.0);
        let (mut debris, mut player, mut all) = (Debris::new(5), Player::one(41, METAL, hits(1, FIRST)), vec![]);
        let (first, mut fed) = (RING.got(), RING.got());
        for n in 0..240usize {
            if n >= 60 {
                player.frame([if n < 63 { 0.05 } else { 0.6 }; 2]);
            }
            ahead::frame([usize::from(listens()), 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            while fed + 720 <= RING.got() {
                // The impact at 0.29 s, the voice from 0.32 s on.
                debris.turn(fed, 480, 1.0, (fed - first == 29 * 480).then_some(Some(HIT)), 0.0);
                let mut block = [[0.0; 2]; 480];
                debris.add(&mut block);
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
                fed += 480;
            }
        }
        debris.turn(fed, 480, 0.0, None, 0.0);
        latency::reset(0.0);
        let made = grains(&all);
        assert!([0.42, 0.60, 0.78].iter().all(|due| made.iter().any(|(at, felt)| (at - due).abs() < 0.006 && *felt > 31.0)), "{made:?}");
    }

    #[test]
    fn a_steady_sound_and_an_engine_have_no_grains() {
        for seed in 1..13 {
            // The mean of eight: a normal distribution, whose single peaks vary most.
            let parts: Vec<Vec<f32>> = (0..8).map(|n| noise(100 * seed + n, 1.2, |_| 0.9)).collect();
            let steady = (0..parts[0].len()).map(|i| parts.iter().map(|p| p[i]).sum::<f32>() / 3.0).collect();
            let steady = vec![(0.35, METAL, steady, [0.5; 2])];
            let (all, usable) = plays(20.0, 0.2, &[(0.30, Some(HIT))], steady);
            assert!(grains(&all).is_empty() && usable.len() == 1, "{seed}: {:?}", grains(&all));
        }
        let strokes = |t: f32| 0.9 * (-(t % 0.033) / 0.006).exp();
        for bank in [31, 45, 886, 907, 923] {
            let (all, usable) = plays(20.0, 0.2, &[(0.30, Some(HIT))], vec![(0.30, What::Bank(bank), noise(3, 1.2, strokes), [0.8; 2])]);
            assert!(grains(&all).is_empty() && usable.is_empty(), "{bank}");
        }
        // Without an impact, or after one that has nothing after it, nothing is rendered.
        for blows in [&[][..], &[(0.30, None)]] {
            assert!(grains(&plays(20.0, 0.1, blows, impact(1, 0.30, 1.0)).0).is_empty());
        }
    }

    #[test]
    fn a_sound_that_is_too_quiet_is_not_used() {
        let (all, usable) = plays(20.0, 0.1, &[(0.30, Some(HIT))], impact(1, 0.30, 0.15));
        assert!(grains(&all).is_empty() && usable.is_empty(), "{usable:?}");
        // Usable, but masked by the engine and the wind from there on.
        let (all, usable) = plays(20.0, 1.0, &[(0.30, Some(HIT))], impact(1, 0.30, 0.35));
        assert!(grains(&all).is_empty() && usable.len() == 1, "{:?}", grains(&all));
    }

    /// Hits in one voice under a louder, steady one: the sum hardly rises, so that none is distinct, and only a few are rendered.
    /// Under a mix in which the impact is only a small part, there are none.
    #[test]
    fn hits_that_are_covered_are_not_distinct() {
        const MANY: &[(f32, f32)] = &[(0.0, 0.5), (0.09, 0.5), (0.18, 0.5), (0.27, 0.5), (0.36, 0.5), (0.45, 0.5), (0.54, 0.5)];
        for seed in 1..8 {
            for (mix_is, most) in [(0.2, FILLS as usize), (1.4, 0)] {
                let covers = vec![(0.35, METAL, noise(seed, 1.2, |_| 0.9), [0.6; 2]), (0.35, What::Bank(603), hits(seed, MANY), [0.8; 2])];
                let made = grains(&plays(20.0, mix_is, &[(0.30, Some(HIT))], covers).0);
                assert!(made.len() <= most, "{seed}, {mix_is}: {made:?}");
            }
        }
    }

    /// The next impact ends the debris of the previous one, and has its own.
    #[test]
    fn two_impacts_in_a_row_do_not_mix() {
        for second in [None, Some(HIT)] {
            let sounds = [impact(1, 0.30, 1.0), impact(7, 0.585, 1.0)].into_iter().flatten().collect();
            let (all, _) = plays(20.0, 0.1, &[(0.30, Some(HIT)), (0.585, second)], sounds);
            let made: Vec<f32> = grains(&all).iter().map(|(at, _)| *at).collect();
            let [before, during, after] = [(0.0, 0.585), (0.585, 0.67), (0.67, 1.6)].map(|(from, to)| made.iter().filter(|at| (from..to).contains(*at)).count());
            assert_eq!((before, during), (2, 0), "{made:?}");
            assert!(if second.is_some() { (5..=7).contains(&after) } else { after == 0 }, "{made:?}");
        }
    }

    /// At most 12 in a second, however many hits there are, and the strongest ones among them.
    #[test]
    fn many_hits_are_reduced_to_the_strongest() {
        for seed in 1..8u64 {
            let mut dice = Grains::new(seed).dice;
            let each: Vec<(f32, f32)> = (0..30).map(|i| (0.027 * i as f32 + 0.005 * dice.roll(), if i % 7 == 6 { 0.9 } else { 0.25 + 0.25 * dice.roll() })).collect();
            let wave = noise(seed, 0.9, |t| each.iter().filter(|(at, _)| t >= *at).map(|(at, by)| by * (-(t - at) / 0.007).exp()).fold(0.0, f32::max));
            let (all, _) = plays(20.0, 0.1, &[(0.30, Some(HIT))], vec![(0.35, METAL, wave, [0.6; 2])]);
            let made = grains(&all);
            assert!((4..=7).contains(&made.len()) && made.windows(2).all(|w| w[1].0 - w[0].0 > 0.044), "{seed}: {made:?}");
            let strong = each.iter().filter(|(at, by)| *by > 0.8 && (0.10..0.55).contains(at));
            for (at, _) in strong {
                assert!(made.iter().any(|(is, _)| (is - 0.35 - at).abs() < 0.008), "{seed}: {at} {made:?}");
            }
        }
    }

    #[test]
    fn a_grain_has_the_side_and_the_strength_of_its_sound() {
        let felt = |level: f32, gains: [f32; 2], of: Follows| {
            let (all, _) = plays(20.0, 0.02, &[(0.30, Some(of))], vec![(0.35, METAL, hits(1, FIRST), gains.map(|g| g * level))]);
            [0, 1].map(|hand| in_hand(&all, hand)[0].1)
        };
        let [left, right] = felt(0.6, [0.5, 1.0], HIT);
        assert!((3.0..7.0).contains(&(right - left)), "{left} {right}");
        let [loud, _] = felt(0.8, [1.0; 2], HIT);
        let [quiet, _] = felt(0.25, [1.0; 2], HIT);
        assert!((34.0..37.0).contains(&loud) && (26.0..loud - 3.0).contains(&quiet), "{loud} {quiet}");
        // Weaker after a light impact, whose level for the whole output (power.rs) is compensated.
        let light = Follows { hard: 0.25, ..HIT };
        let [of_light, _] = felt(0.8, [1.0; 2], light);
        let by = 20.0 * power::after(0.25, 0.15).log10();
        assert!((1.0..5.0).contains(&(loud - of_light - by)), "{loud} {of_light} {by}");
    }

    #[test]
    fn the_strength_at_full_scale_is_known() {
        for hz in [110.0, 140.0, 170.0, 190.0, 200.0, 220.0, 240.0] {
            let mut one = Grains::new(1);
            one.hit(0.01, hz, if hz < CLICKS { Thud } else { Crisp }, 1.0, 0.0);
            let mut all = [[0.0; 2]; 4800];
            one.add(&mut all, 1.0);
            assert!((felt::best(&all) - full(hz)).abs() < 0.6, "{hz} Hz: {} {}", felt::best(&all), full(hz));
        }
    }

    /// The sounds of the player's own vehicle are rendered instead of single grains, whatever the script knows of the impact. Without
    /// them there are grains.
    #[test]
    fn the_sounds_of_the_own_vehicle_replace_the_grains() {
        use super::super::contacts::tests::{Sound, clangs, plays as played};
        let of = |pad: bool, blow: bool| {
            let _title = title();
            latency::reset(20.0);
            crate::settings::read_for_tests("haptics_feel = clear\r\n");
            let mut debris = Debris::new(5);
            _ = debris.turn(RING.got(), 240, 1.0, None, 0.0);
            ahead::frame([1, 0, 0], true);
            let (first, mut usable) = (RING.got(), 0);
            let sound: Sound = (0.05, METAL, clangs(0.9, 0.004, &[(0.0, 0.9), (0.20, 0.8), (0.45, 0.7)]), 0.7, pad);
            let all = played(1.2, vec![sound], |from, block| {
                let new = (blow && from == first).then_some(Some(HIT));
                usable += u32::from(debris.turn(from, block.len(), 1.0, new, 0.0).is_some());
                debris.add(block);
            });
            let (plays, plastic) = (debris.contacts().plays(), debris.contacts().plastic());
            _ = debris.turn(RING.got(), 240, 0.0, None, 0.0);
            (0..3).for_each(|_| { ahead::frame([0, 0, 0], true); RING.push(&[0.0; FRAME], &[0.0; FRAME]) });
            latency::reset(0.0);
            let loud = felt::levels(&all.iter().map(|x| x[0]).collect::<Vec<_>>(), 25);
            (usable, loud.iter().filter(|db| **db > 20.0).count(), plays || plastic)
        };
        let (own, grains, unseen) = (of(true, true), of(false, true), of(true, false));
        assert!(own.0 == 1 && own.1 > 300 && !own.2, "{own:?}");
        assert!(grains.0 == 1 && (20..200).contains(&grains.1), "{grains:?}");
        assert!(unseen.0 == 0 && unseen.1 > 300, "an impact that the script does not report: {unseen:?}");
    }

    /// The generated crunch is left out from the moment on at which the sound turns out to be usable. The blow stays.
    #[test]
    fn the_generated_crunch_gives_way() {
        let made = |at: Option<usize>| {
            let mut crash = Crash::new(3);
            crash.holds = DECIDES;
            crash.jolts(2, [0.0, -5.5, 0.0], Met::Metal, true);
            let mut all = vec![];
            for n in 0..60 {
                crash.turn(480, 1.0, 1.0);
                assert_eq!(crash.begun().map(|of| of.is_some()), (n == 0).then_some(true));
                if at == Some(n) {
                    crash.gives_way(n as f32 * 0.01);
                }
                let mut block = [[0.0; 2]; 480];
                crash.add(&mut block);
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
            }
            all
        };
        let (own, not) = (made(None), made(Some(7)));
        assert!(own[..4000] == not[..4000] && felt::best(&own[..4000]) > 38.0);
        let [with, without] = [&own, &not].map(|of| felt::best(&of[4800..]));
        assert!(with > 32.0 && without < 15.0, "{with} {without}");
    }
}
