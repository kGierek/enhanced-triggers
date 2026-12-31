//! Beginnings of the title's sounds in all of its mix groups, and the level of each sound in every frame. Used for
//! events for which the controller receives nothing: a ringtone, leaves that the player brushes against, a lighter. For
//! the sounds in the title's group for the controller see heard.rs.
//!
//! The title adds each voice to each of its groups, up to 84,000 times a second, and all of these calls pass through
//! kinds.rs. A [`Tap`] therefore states the sounds it needs, and all others are skipped; without a tap the entire cost
//! is one comparison. A sound that begins is recorded on the mixer thread, without waiting, and is available to the
//! taps once that frame is complete.
//!
//!     static BELLS: Wants = Wants(&[What::Bank(33), What::Piece(0x0E15_D162)]);
//!     let mut bells = Tap::new(&BELLS);               // active until it is dropped
//!     for bell in bells.by_ref() { rings = Some(bell); }
//!     let loud = rings.map_or(0.0, |bell| bell.loud_at(at));
// Not every function has a caller yet.
#![allow(dead_code)]

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU16, AtomicU32, AtomicU64, Ordering::*, fence};

use super::heard::{What, height};
use super::{FRAME, RING};

/// The sounds that a tap receives; empty: all sounds.
pub(crate) struct Wants(pub(crate) &'static [What]);

/// The type of a mix group.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Part {
    /// Everything that happens around the player.
    Effects,
    Speech,
    Music,
    Radio,
    /// `PadHaptics`, the group for the controller.
    Pad,
    /// Reverberation and reflections: the same sounds a second time.
    Echo,
}

/// The names of the title's groups, and how many groups have that name with an index after it (0: one group, without an
/// index).
const NAMES: [(&str, u8, Part); 31] = [
    ("SFX Mix", 0, Part::Effects),
    ("Bed Channels", 0, Part::Effects),
    ("Dyn", 32, Part::Effects),
    ("DynStereo", 16, Part::Effects),
    ("DynQuad", 16, Part::Effects),
    ("Filtered Bandpass", 0, Part::Effects),
    ("Arcade_Game_FE_Stereo", 0, Part::Effects),
    ("Arcade_Game_Stereo", 0, Part::Effects),
    ("Speech", 0, Part::Speech),
    ("SpchDsp_", 8, Part::Speech),
    ("PublicAnnouncements", 0, Part::Speech),
    ("ScannerPos", 0, Part::Speech),
    ("ScannerFE", 0, Part::Speech),
    ("HdSt", 0, Part::Speech),
    ("Music", 0, Part::Music),
    ("ScoreDSP_", 4, Part::Music),
    ("Radio", 0, Part::Radio),
    ("Radio_M_", 8, Part::Radio),
    ("Radio_S_", 8, Part::Radio),
    ("RadioDjSc_", 8, Part::Radio),
    ("RadioDSP_", 8, Part::Radio),
    ("PadHaptics", 0, Part::Pad),
    ("Spatial_Reverb", 0, Part::Echo),
    ("NonEnv_Small", 0, Part::Echo),
    ("NonEnv_Medium", 0, Part::Echo),
    ("NonEnv_Large", 0, Part::Echo),
    ("Convolution_Reverb", 0, Part::Echo),
    ("Convolution_ER", 0, Part::Echo),
    ("Delay_Reflection", 0, Part::Echo),
    ("VehReflections", 0, Part::Echo),
    ("Master", 0, Part::Echo),
];
const GROUPS: usize = 130;

/// One of the title's mix groups: its index in [`GROUPS_ARE`] plus 1; 0: an unknown group.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Group(u8);

/// For each group: hash of its full name, index of the name in [`NAMES`], and the index after the name.
static GROUPS_ARE: [(u32, u8, u8); GROUPS] = groups();
/// Hash table with linear probing, from the hash of a name to its [`Group`]. It has about four times as many slots as
/// there are groups.
static PLACES: [u8; 512] = places();

const fn mixed(mut h: u32, c: u8) -> u32 {
    h = h.wrapping_add(c.to_ascii_lowercase() as u32);
    h = h.wrapping_add(h << 10);
    h ^ h >> 6
}

/// The title's hash of a name (joaat); `nth`: the index after the name.
pub(super) const fn number(name: &str, nth: Option<u8>) -> u32 {
    let (name, mut h, mut i) = (name.as_bytes(), 0, 0);
    while i < name.len() {
        h = mixed(h, name[i]);
        i += 1;
    }
    if let Some(n) = nth {
        if n > 9 {
            h = mixed(h, b'0' + n / 10);
        }
        h = mixed(h, b'0' + n % 10);
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

const fn groups() -> [(u32, u8, u8); GROUPS] {
    let (mut all, mut n, mut i) = ([(0, 0, 0); GROUPS], 0, 0);
    while i < NAMES.len() {
        let (name, many, _) = NAMES[i];
        let mut nth = 0;
        while nth < if many == 0 { 1 } else { many } {
            all[n] = (number(name, if many == 0 { None } else { Some(nth) }), i as u8, nth);
            n += 1;
            nth += 1;
        }
        i += 1;
    }
    assert!(n == GROUPS);
    all
}

const fn places() -> [u8; 512] {
    let (all, mut to, mut i) = (groups(), [0; 512], 0);
    while i < GROUPS {
        let mut at = all[i].0 as usize % 512;
        while to[at] != 0 {
            at = (at + 1) % 512;
        }
        to[at] = i as u8 + 1;
        i += 1;
    }
    to
}

impl Group {
    /// The group whose name has this hash.
    pub(crate) fn of(name: u32) -> Self {
        let mut at = name as usize % 512;
        loop {
            match PLACES[at] {
                0 => return Self(0),
                n if GROUPS_ARE[usize::from(n) - 1].0 == name => return Self(n),
                _ => at = (at + 1) % 512,
            }
        }
    }

    fn name(self) -> Option<(&'static (&'static str, u8, Part), u8)> {
        let (_, name, nth) = GROUPS_ARE.get(usize::from(self.0).checked_sub(1)?)?;
        Some((&NAMES[usize::from(*name)], *nth))
    }

    pub(crate) fn part(self) -> Part {
        self.name().map_or(Part::Effects, |(name, _)| name.2)
    }
}

impl std::fmt::Display for Group {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.name() {
            None => to.write_str("a group without a name"),
            Some((&(name, 0, _), _)) => to.write_str(name),
            Some((&(name, ..), nth)) => write!(to, "{name}{nth}"),
        }
    }
}
impl std::fmt::Debug for Group {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(to, "{self}")
    }
}

/// A sound that has begun, with the values of its first frame.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Begun {
    pub(crate) what: What,
    /// Index of the waveform in its bank.
    pub(crate) wave: u16,
    /// The group in which it is the loudest. That for the controller counts only if the sound is in no other one, and
    /// those of the type `Echo` do not count.
    pub(crate) group: Group,
    /// Its peak level in that group, as mixed by the title. In the first frame it is often close to zero, and a click
    /// may follow after 60 ms: [`Begun::loud`] returns the current peak, [`Begun::loud_at`] the level in a certain
    /// frame.
    pub(crate) loud: f32,
    /// Its frequency in that frame (Hz, see `height` in heard.rs).
    pub(crate) hz: f32,
    /// Position of its first sample, as counted by the ring buffer (`Ring::got`).
    pub(crate) at: u64,
    /// It is also in the group for the controller.
    pub(crate) pad: bool,
    /// It was active before any tap needed it: when it began is not known.
    pub(crate) already: bool,
    /// Sequence number of the sound; id of its source; sequence number of the sound within that source.
    n: u64,
    id: u16,
    run: u32,
}

impl Begun {
    /// Its peak level so far, or until its end.
    pub(crate) fn loud(&self) -> f32 {
        let (kept, of) = (&BEGUN[self.n as usize % MOST], &SOURCES[usize::from(self.id)]);
        let [written, now] = [kept.is[HOW].load(Relaxed), of.top.load(Relaxed)];
        fence(Acquire);
        // The slot may have been reused for another sound in the meantime.
        let written = if kept.n.load(Relaxed) == self.n + 1 { f32::from_bits(written as u32) } else { 0.0 };
        self.loud.max(written).max(if of.run.load(Relaxed) == self.run { f32::from_bits(now as u32) } else { 0.0 })
    }

    /// Its peak level in the mixer frame that contains the position `at` of the ring. 0 if it was not active then, if
    /// it has ended and its source plays another one, or if that frame is more than [`KEEPS`] frames ago.
    pub(crate) fn loud_at(&self, at: u64) -> f32 {
        let (of, frame) = (&SOURCES[usize::from(self.id)], at / FRAME as u64);
        let is = of.loud[frame as usize % KEEPS].load(Acquire);
        // The next sound of the same source changes `run` before its first level is stored.
        if of.run.load(Relaxed) == self.run && (is >> 32) as u32 == frame as u32 { f32::from_bits(is as u32) } else { 0.0 }
    }

    /// Its level in the last complete frame of the mixer.
    pub(crate) fn now(&self) -> f32 {
        RING.got().checked_sub(1).map_or(0.0, |at| self.loud_at(at))
    }

    /// Whether it was absent from the last complete frame of the mixer.
    pub(crate) fn over(&self) -> bool {
        let of = &SOURCES[usize::from(self.id)];
        RING.got() + 1 >= of.last.load(Relaxed) + 2 * FRAME as u64 || of.run.load(Acquire) != self.run
    }
}

impl std::fmt::Display for Begun {
    /// Text form for the diagnostic output.
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.what {
            What::Bank(bank) => write!(to, "bank {bank} no {}", self.wave)?,
            What::Piece(piece) => write!(to, "piece {piece:08X}")?,
            What::Made => write!(to, "made")?,
        }
        write!(to, " in {}, {:.4} at {:.0} Hz", self.group, self.loud(), self.hz)?;
        to.write_str(if self.pad { ", pad" } else { "" })?;
        to.write_str(if self.already { ", was there" } else { "" })
    }
}

/// Number of sounds that are kept: more than the number of simultaneous voices (231).
const MOST: usize = 512;

/// Slot for one sound. `n`: sequence number plus 1; 0 while the slot is being written. `is`: see [`pack`].
struct Kept {
    n: AtomicU64,
    is: [AtomicU64; 5],
}
static BEGUN: [Kept; MOST] = [const { Kept { n: AtomicU64::new(0), is: [const { AtomicU64::new(0) }; 5] } }; MOST];
/// Number of sounds that have begun, for the mixer thread; and number of those that are available to the taps, as their
/// first frame is complete.
static NEXT: AtomicU64 = AtomicU64::new(0);
static ALL: AtomicU64 = AtomicU64::new(0);

/// A sound, the taps that receive it (one bit each), and the value of [`TURN`] at which this was determined. The
/// element [`HOW`] contains its level and its frequency.
fn pack(b: &Begun, to: u16, turn: u32) -> [u64; 5] {
    let flags = u64::from(b.pad) | u64::from(b.already) << 1;
    let is = u64::from(b.id) | u64::from(b.wave) << 16 | u64::from(b.group.0) << 32 | u64::from(to) << 40 | flags << 56;
    [b.what.number(), b.at, how(b.loud, b.hz), u64::from(b.run) | u64::from(turn) << 32, is]
}
const HOW: usize = 2;

fn how(loud: f32, hz: f32) -> u64 {
    u64::from(loud.to_bits()) | u64::from(hz.to_bits()) << 32
}

fn unpack(n: u64, [what, at, how, runs, is]: [u64; 5]) -> (Begun, u16, u32) {
    let [loud, hz] = [how, how >> 32].map(|x| f32::from_bits(x as u32));
    let [pad, already] = [56, 57].map(|bit| is >> bit & 1 != 0);
    let begun = Begun { what: What::of(what), wave: (is >> 16) as u16, group: Group((is >> 32) as u8), loud, hz, at, pad, already, n, id: is as u16, run: runs as u32 };
    (begun, (is >> 40) as u16, (runs >> 32) as u32)
}

/// Maximum number of taps.
const TAPS: usize = 16;
/// The sounds that each tap needs (null: the place is free), and the value of [`TURN`] at which it was created.
static WANTS: [AtomicPtr<Wants>; TAPS] = [const { AtomicPtr::new(std::ptr::null_mut()) }; TAPS];
static SINCE: [AtomicU32; TAPS] = [const { AtomicU32::new(0) }; TAPS];
/// Increased by one whenever a tap is created or dropped; and the number of taps.
static TURN: AtomicU32 = AtomicU32::new(0);
static THERE: AtomicU32 = AtomicU32::new(0);
/// Held only while a tap is created or dropped.
static COMES: Mutex<()> = Mutex::new(());

/// Receives each of its sounds when it begins, from the creation of the tap until it is dropped. It has to be read at
/// least ten times a second, as a reader that is too slow misses the oldest sounds. It is meant to be kept, not to be
/// created for each read, and must not be created on the mixer thread.
pub(crate) struct Tap {
    /// Its place. None: all are taken, and it receives nothing.
    place: Option<usize>,
    turn: u32,
    next: u64,
}

impl Tap {
    pub(crate) fn new(wants: &'static Wants) -> Self {
        let _one = COMES.lock().unwrap_or_else(|e| e.into_inner());
        let turn = TURN.load(Relaxed) + 1;
        let place = WANTS.iter().position(|w| w.load(Relaxed).is_null());
        let next = NEXT.load(Acquire);
        if let Some(i) = place {
            SINCE[i].store(turn, Relaxed);
            WANTS[i].store(std::ptr::from_ref(wants).cast_mut(), Release);
            TURN.store(turn, Release);
            THERE.fetch_add(1, Release);
        }
        Self { place, turn, next }
    }

    /// A tap for all sounds in every group.
    pub(crate) fn all() -> Self {
        static EVERYTHING: Wants = Wants(&[]);
        Self::new(&EVERYTHING)
    }

    /// The next sound that began before the position `at` of the ring. None: there is no further one at present, but
    /// there may be on a later call.
    pub(crate) fn before(&mut self, at: u64) -> Option<Begun> {
        let own = 1 << self.place?;
        loop {
            let all = ALL.load(Acquire);
            if self.next >= all {
                return None;
            }
            let n = self.next.max(all.saturating_sub(MOST as u64));
            let of = &BEGUN[n as usize % MOST];
            let whole = of.n.load(Acquire) == n + 1;
            let (begun, to, turn) = unpack(n, of.is.each_ref().map(|w| w.load(Relaxed)));
            fence(Acquire);
            if whole && of.n.load(Relaxed) == n + 1 && to & own != 0 && turn >= self.turn {
                if begun.at >= at {
                    self.next = n;
                    return None;
                }
                self.next = n + 1;
                return Some(begun);
            }
            self.next = n + 1;
        }
    }
}

impl Iterator for Tap {
    type Item = Begun;

    fn next(&mut self) -> Option<Begun> {
        self.before(u64::MAX)
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        let Some(i) = self.place else { return };
        let _one = COMES.lock().unwrap_or_else(|e| e.into_inner());
        WANTS[i].store(std::ptr::null_mut(), Release);
        TURN.fetch_add(1, Release);
        THERE.fetch_sub(1, Release);
    }
}

/// Number of frames for which the level of a source is kept (85 ms).
pub(crate) const KEEPS: usize = 16;

/// What a source plays, as of the last frame in which it was active. Written only on the mixer thread.
struct Source {
    what: AtomicU64,
    wave: AtomicU32,
    /// The value of [`TURN`] for which its taps were determined, and these taps (one bit each).
    turn: AtomicU32,
    to: AtomicU16,
    /// Sequence number of its current sound within this source.
    run: AtomicU32,
    /// Sequence number of that sound in [`BEGUN`].
    n: AtomicU64,
    /// Position of the last frame in which it was active, plus 1 (0: never).
    last: AtomicU64,
    /// Whether it was only in the group for the controller so far, in that frame.
    pads: AtomicBool,
    /// Its peak level so far, and its level in each frame, with the number of the frame in the upper half.
    top: AtomicU64,
    loud: [AtomicU64; KEEPS],
}
const SOURCES_ARE: usize = 4096;
static SOURCES: [Source; SOURCES_ARE] = [const {
    Source {
        what: AtomicU64::new(0), wave: AtomicU32::new(0), turn: AtomicU32::new(0), to: AtomicU16::new(0), run: AtomicU32::new(0), n: AtomicU64::new(0), last: AtomicU64::new(0),
        pads: AtomicBool::new(false), top: AtomicU64::new(0), loud: [const { AtomicU64::new(0) }; KEEPS],
    }
}; SOURCES_ARE];

/// Position of the last frame that was processed, plus 1; and whether there was none directly before it.
static LOOKED: AtomicU64 = AtomicU64::new(0);
static BLIND: AtomicBool = AtomicBool::new(false);

/// The taps that need this sound (one bit each), and those among them that were created after `turn`.
fn wanted(what: What, turn: u32) -> [u16; 2] {
    let (mut to, mut new) = (0, 0);
    for (i, (wants, since)) in WANTS.iter().zip(&SINCE).enumerate() {
        // SAFETY: a static (`Tap::new`), or null.
        let Some(wants) = (unsafe { wants.load(Acquire).as_ref() }) else { continue };
        if wants.0.is_empty() || wants.0.contains(&what) {
            to |= 1 << i;
            new |= if since.load(Relaxed) > turn { 1 << i } else { 0 };
        }
    }
    [to, new]
}

/// Peak of a voice's samples. Compared as integers, which have the same order as the magnitudes and are much faster.
pub(super) fn highest(samples: &[f32; FRAME]) -> f32 {
    f32::from_bits(samples.iter().fold(0, |top, x| top.max(x.abs().to_bits() as i32)) as u32)
}

/// Offset of the hash of its name in the title's structure of a group.
const NAME: usize = 0x810;

/// The type of a group of the title.
///
/// # Safety
///
/// The title is adding a voice to `group` at the moment, and this is called on the mixer thread.
pub(super) unsafe fn part(group: usize) -> Part {
    // SAFETY: guaranteed by the caller.
    Group::of(unsafe { ((group + NAME) as *const u32).read() }).part()
}

/// Called by kinds.rs on the mixer thread for each voice in each of its groups. `source`: id of the voice, its sound
/// and its waveform. The other parameters are those of the title's call: number of channels of the group, samples,
/// group, and gain per channel.
///
/// # Safety
///
/// The pointers are those of the title's call, which uses them itself afterwards.
#[inline]
pub(super) unsafe fn gives(source: impl FnOnce() -> Option<(u16, What, u32)>, channels: u32, samples: *const c_void, group: usize, now: *const [f32; 16]) {
    // SAFETY: guaranteed by the caller; the title itself reads that many channels.
    unsafe {
        if THERE.load(Relaxed) == 0 || !super::plays() || crate::unload::gone() {
            return;
        }
        let (Some((id, what, wave)), Some(samples)) = (source(), samples.cast::<[f32; FRAME]>().as_ref()) else { return };
        let name = || ((group + NAME) as *const u32).read();
        let gains = || (*now).iter().take(channels as usize).fold(0.0f32, |top, g| top.max(g.abs()));
        hears(id, what, wave, samples, name, gains, RING.got());
        // For thunder the samples are needed, not only the level.
        if what == super::thunder::CLAPS && Group::of(name()).part() == Part::Effects {
            super::thunder::hears(id, wave as u16, samples, &(&*now)[..(channels as usize).min(16)], RING.got());
        }
    }
}

/// One voice in one of its groups, in the frame that begins at the position `at` of the ring.
fn hears(id: u16, what: What, wave: u32, samples: &[f32; FRAME], name: impl FnOnce() -> u32, gains: impl FnOnce() -> f32, at: u64) {
    let Some(of) = SOURCES.get(usize::from(id)) else { return };
    if LOOKED.load(Relaxed) != at + 1 {
        let looked = LOOKED.swap(at + 1, Relaxed);
        BLIND.store(looked == 0 || at + 1 > looked + FRAME as u64, Relaxed);
    }
    let (turn, last) = (TURN.load(Acquire), of.last.swap(at + 1, Relaxed));
    let same = of.what.load(Relaxed) == what.number() && of.wave.load(Relaxed) == wave && last != 0 && at + 1 <= last + FRAME as u64;
    if !same || of.turn.load(Relaxed) != turn {
        let [to, new] = wanted(what, if same { of.turn.load(Relaxed) } else { 0 });
        of.turn.store(turn, Relaxed);
        of.to.store(to, Relaxed);
        if !same {
            of.what.store(what.number(), Relaxed);
            of.wave.store(wave, Relaxed);
            of.run.store(of.run.load(Relaxed).wrapping_add(1), Relaxed);
            fence(Release);
            of.top.store(0, Relaxed);
        }
        if new != 0 {
            let already = same || BLIND.load(Relaxed);
            let begun = Begun { what, wave: wave as u16, group: Group(0), loud: 0.0, hz: height(samples), at, pad: false, already, n: 0, id, run: of.run.load(Relaxed) };
            of.n.store(begins(&begun, new, turn), Relaxed);
            of.pads.store(false, Relaxed);
        }
    }
    if of.to.load(Relaxed) == 0 {
        return;
    }
    let group = Group::of(name());
    let (part, frame) = (group.part(), at / FRAME as u64);
    if part == Part::Echo {
        return;
    }
    let (loud, to) = (highest(samples) * gains(), &of.loud[frame as usize % KEEPS]);
    let was = to.load(Relaxed);
    let first = was >> 32 != u64::from(frame as u32);
    // The group for the controller counts only if the voice is in no other one.
    let louder = first || part != Part::Pad && (of.pads.load(Relaxed) || loud > f32::from_bits(was as u32));
    if louder {
        of.pads.store(part == Part::Pad, Relaxed);
        to.store(u64::from(frame as u32) << 32 | u64::from(loud.to_bits()), Release);
    }
    let n = of.n.load(Relaxed);
    let kept = &BEGUN[n as usize % MOST];
    if NEXT.load(Relaxed) > n + MOST as u64 {
        // It began so long ago that its slot has been reused.
        if louder && loud > f32::from_bits(of.top.load(Relaxed) as u32) {
            of.top.store(u64::from(loud.to_bits()), Relaxed);
        }
        return;
    }
    if n >= ALL.load(Relaxed) {
        // Its first frame, which is not available to the taps yet.
        let (mut begun, to, turn) = unpack(n, kept.is.each_ref().map(|w| w.load(Relaxed)));
        begun.pad |= part == Part::Pad;
        if louder {
            (begun.loud, begun.group) = (loud, group);
        }
        kept.is.iter().zip(pack(&begun, to, turn)).for_each(|(to, w)| to.store(w, Relaxed));
        of.top.store(u64::from(begun.loud.to_bits()), Relaxed);
    } else if louder && loud > f32::from_bits(of.top.load(Relaxed) as u32) {
        of.top.store(u64::from(loud.to_bits()), Relaxed);
        let hz = f32::from_bits((kept.is[HOW].load(Relaxed) >> 32) as u32);
        kept.is[HOW].store(how(loud, hz), Relaxed);
    }
}

/// One voice in the title's group of all effects.
#[cfg(test)]
pub(super) fn heard_in_tests(id: u16, what: What, wave: u32, loud: f32, at: u64) {
    hears(id, what, wave, &[loud; FRAME], || number("SFX Mix", None), || 1.0, at);
}

/// The same in the group for the controller.
#[cfg(test)]
pub(super) fn pad_in_tests(id: u16, what: What, wave: u32, loud: f32, at: u64) {
    hears(id, what, wave, &[loud; FRAME], || number("PadHaptics", None), || 1.0, at);
}

/// Records a sound that begins. It is not available to the taps before its frame is complete. Returns its sequence
/// number.
fn begins(begun: &Begun, to: u16, turn: u32) -> u64 {
    let n = NEXT.load(Relaxed);
    let kept = &BEGUN[n as usize % MOST];
    kept.n.store(0, Relaxed);
    // A reader that sees any part of the new sound also sees that the old one is gone.
    fence(Release);
    kept.is.iter().zip(pack(begun, to, turn)).for_each(|(to, w)| to.store(w, Relaxed));
    NEXT.store(n + 1, Release);
    n
}

/// Called on the mixer thread when a frame is complete: the sounds that began in it are available to the taps from now
/// on.
pub(super) fn frame() {
    let (told, next) = (ALL.load(Relaxed), NEXT.load(Relaxed));
    if told != next {
        for n in told.max(next.saturating_sub(MOST as u64))..next {
            BEGUN[n as usize % MOST].n.store(n + 1, Release);
        }
        ALL.store(next, Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One frame of the title's mixer with these voices: id, sound, waveform, level, and the groups with their gains.
    fn mixes(voices: &[(u16, What, u32, f32, &[(&str, f32)])]) -> u64 {
        let at = RING.got();
        for &(id, what, wave, loud, groups) in voices {
            let samples = std::array::from_fn(|i| loud * (std::f32::consts::TAU * 200.0 * i as f32 / 48_000.0).sin());
            for &(group, gain) in groups {
                hears(id, what, wave, &samples, || number(group, None), || gain, at);
            }
        }
        RING.push(&[0.0; FRAME], &[0.0; FRAME]);
        frame();
        at
    }
    const SFX: &[(&str, f32)] = &[("SFX Mix", 0.5), ("Convolution_Reverb", 0.9)];
    const BOTH: &[(&str, f32)] = &[("PadHaptics", 1.0), ("sfx mix", 0.5), ("Dyn12", 0.25)];
    const PAD: &[(&str, f32)] = &[("PadHaptics", 1.0)];
    const BELL: What = What::Bank(33);
    const LEAF: What = What::Piece(0x1234_5678);
    static BELLS: Wants = Wants(&[BELL, What::Piece(7)]);
    static LEAVES: Wants = Wants(&[LEAF]);

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01 * b
    }

    #[test]
    fn the_groups_have_their_names() {
        // The title's hashes of these names.
        for (name, is, part) in [(0x8047_4388, "SFX Mix", Part::Effects), (0xC990_C3A7, "Bed Channels", Part::Effects), (0x245C_4B73, "Dyn3", Part::Effects), (0x09BB_F7C4, "Speech", Part::Speech), (0xDAD8_9C8F, "Convolution_Reverb", Part::Echo)] {
            let group = Group::of(name);
            assert_eq!((group.to_string(), group.part()), (is.to_string(), part));
        }
        assert_eq!((Group::of(5).0, Group::of(5).part()), (0, Part::Effects));
        let all: Vec<String> = (1..=GROUPS as u8).map(|n| Group(n).to_string()).collect();
        assert!((1..=GROUPS as u8).all(|n| Group::of(GROUPS_ARE[usize::from(n) - 1].0) == Group(n)), "no two alike");
        assert!(["Dyn31", "DynQuad15", "RadioDSP_7", "ScoreDSP_3", "PadHaptics"].iter().all(|n| all.iter().any(|a| a == n)));
    }

    #[test]
    fn a_tap_receives_only_the_sounds_that_it_requests() {
        let _one = super::super::tests::one();
        let mut bells = Tap::new(&BELLS);
        mixes(&[(1, What::Bank(9), 0, 0.5, SFX)]);
        let at = mixes(&[(1, What::Bank(9), 0, 0.5, SFX), (2, BELL, 5 << 16 | 3, 0.2, SFX), (3, LEAF, 0, 0.5, SFX)]);
        let bell = bells.next().unwrap();
        assert_eq!((bell.what, bell.wave, bell.group.to_string(), bell.at, bell.pad, bell.already), (BELL, 3, "SFX Mix".to_string(), at, false, false));
        assert!(near(bell.loud, 0.1) && (150.0..250.0).contains(&bell.hz), "{bell}: as loud as in that group, and not in the echo");
        assert_eq!(bells.next(), None);
        // Another tap with a sound of its own, and one for all sounds: each receives its own ones. Sounds that were
        // active before are marked as such.
        let (mut leaves, mut all) = (Tap::new(&LEAVES), Tap::all());
        mixes(&[(1, What::Bank(9), 0, 0.5, SFX), (2, BELL, 5 << 16 | 3, 0.6, SFX), (3, LEAF, 0, 0.5, SFX)]);
        mixes(&[(2, BELL, 5 << 16 | 3, 0.4, SFX), (3, LEAF, 1, 0.5, SFX)]);
        assert_eq!(leaves.by_ref().map(|b| (b.wave, b.already)).collect::<Vec<_>>(), [(0, true), (1, false)]);
        assert_eq!(all.by_ref().map(|b| (b.what, b.already)).collect::<Vec<_>>(), [(What::Bank(9), true), (BELL, true), (LEAF, true), (LEAF, false)]);
        assert_eq!(bells.next(), None, "this sound has been reported already");
        // Its level in each frame, and its peak.
        let loud: Vec<f32> = (0..4).map(|n| bell.loud_at(at + 256 * n + 100)).collect();
        assert!(near(loud[0], 0.1) && near(loud[1], 0.3) && near(loud[2], 0.2) && loud[3] == 0.0 && near(bell.now(), 0.2) && !bell.over(), "{loud:?}");
        assert!(near(bell.loud(), 0.3) && near(bell.loud, 0.1));
        mixes(&[(3, LEAF, 1, 0.5, SFX)]);
        assert!(bell.over() && bell.now() == 0.0 && near(bell.loud_at(at + 512), 0.2), "until the source is needed again it is still known");
        // The same source with another sound.
        mixes(&[(2, BELL, 5 << 16 | 4, 0.7, SFX)]);
        mixes(&[(2, BELL, 5 << 16 | 4, 0.8, SFX)]);
        let other = bells.next().unwrap();
        assert!(other.wave == 4 && !other.over() && bell.over() && bell.loud_at(at + 512) == 0.0 && bell.loud_at(other.at) == 0.0);
        assert!(near(other.loud(), 0.4) && near(other.loud, 0.4), "reported late: with its highest level so far");
        mixes(&[(2, BELL, 5 << 16 | 5, 0.1, SFX)]);
        assert!(near(other.loud(), 0.4), "over, and still known");
        drop((leaves, all));
        assert_eq!(THERE.load(Relaxed), 1);
        drop(bells);
        assert_eq!(THERE.load(Relaxed), 0);
    }

    #[test]
    fn the_controllers_group_is_distinguished_from_the_others() {
        let _one = super::super::tests::one();
        let mut all = Tap::all();
        mixes(&[]);
        mixes(&[(9, LEAF, 0, 0.5, PAD)]);
        mixes(&[(9, LEAF, 0, 0.5, PAD), (10, LEAF, 0, 0.5, PAD), (11, LEAF, 0, 0.5, BOTH), (12, LEAF, 0, 0.5, SFX)]);
        let told: Vec<_> = all.by_ref().map(|b| (b.id, b.group.to_string(), b.pad, (b.loud * 100.0).round())).collect();
        let is = |id: u16, group: &str, pad: bool, loud: f32| (id, group.to_string(), pad, loud);
        assert_eq!(told, [is(9, "PadHaptics", true, 50.0), is(10, "PadHaptics", true, 50.0), is(11, "SFX Mix", true, 25.0), is(12, "SFX Mix", false, 25.0)]);
    }

    #[test]
    fn a_new_tap_receives_nothing_of_the_previous_one() {
        let _one = super::super::tests::one();
        let bells = Tap::new(&BELLS);
        mixes(&[]);
        mixes(&[(20, BELL, 0, 0.5, SFX), (21, LEAF, 0, 0.5, SFX)]);
        drop(bells);
        // A new tap in the same place. Its sound is active already, but was not processed until now.
        let mut leaves = Tap::new(&LEAVES);
        mixes(&[(20, BELL, 0, 0.5, SFX), (21, LEAF, 0, 0.5, SFX)]);
        assert_eq!(leaves.by_ref().map(|b| (b.what, b.already)).collect::<Vec<_>>(), [(LEAF, true)]);
        drop(leaves);
        (0..5).for_each(|_| { mixes(&[]); });
        let mut leaves = Tap::new(&LEAVES);
        mixes(&[(22, LEAF, 0, 0.5, SFX)]);
        mixes(&[(23, LEAF, 0, 0.5, SFX)]);
        assert_eq!(leaves.by_ref().map(|b| (b.id, b.already)).collect::<Vec<_>>(), [(22, true), (23, false)]);
        // More taps than places: the last one receives nothing, without further effects.
        let more: Vec<Tap> = (0..TAPS).map(|_| Tap::all()).collect();
        assert_eq!(more.iter().filter(|t| t.place.is_none()).count(), 1);
        assert!(more.into_iter().last().unwrap().next().is_none());
        drop(leaves);
        assert!(THERE.load(Relaxed) == 0 && WANTS.iter().all(|w| w.load(Relaxed).is_null()));
    }

    #[test]
    fn sounds_can_be_received_up_to_a_given_time() {
        let _one = super::super::tests::one();
        let mut all = Tap::all();
        mixes(&[]);
        let first = mixes(&[(30, LEAF, 0, 0.5, SFX)]);
        mixes(&[(31, LEAF, 0, 0.5, SFX)]);
        assert_eq!(all.before(first), None);
        assert_eq!(all.before(first + 1).map(|b| b.id), Some(30));
        assert_eq!((all.before(first + 256), all.before(first + 257).map(|b| b.id), all.next()), (None, Some(31), None));
        // A tap that is not read for too long misses the oldest sounds.
        for n in 0..MOST as u32 + 20 {
            mixes(&[(32, LEAF, n, 0.5, SFX)]);
        }
        let left: Vec<u16> = all.by_ref().map(|b| b.wave).collect();
        assert_eq!((left.len(), left[0]), (MOST, 20));
        // The title has a source beyond the size of the table: it is ignored.
        mixes(&[(SOURCES_ARE as u16, LEAF, 0, 0.5, SFX)]);
        assert_eq!(all.next(), None);
    }

    /// The mixer thread does not wait: a slot that is overwritten while it is read is skipped, and never returned in
    /// part.
    #[test]
    fn nothing_is_read_half_written() {
        let _one = super::super::tests::one();
        let mut all = Tap::all();
        mixes(&[]);
        let (done, both) = (AtomicBool::new(false), std::sync::Barrier::new(2));
        std::thread::scope(|s| {
            s.spawn(|| {
                both.wait();
                for n in 1..60_000u32 {
                    mixes(&[(40 + (n % 7) as u16, What::Piece(n), n, 1.0, &[("SFX Mix", 0.5)])]);
                }
                done.store(true, Release);
            });
            let (mut last, mut read, mut heard) = (0, 0, 0);
            both.wait();
            while !done.load(Acquire) || last < 59_999 {
                for b in all.by_ref() {
                    let What::Piece(n) = b.what else { panic!("{b}") };
                    assert!(n > last && b.wave == n as u16 && b.id == 40 + (n % 7) as u16 && near(b.loud, 0.5) && near(b.loud(), 0.5) && b.group.to_string() == "SFX Mix" && !b.pad, "{last} {b:?}");
                    let loud = b.loud_at(b.at);
                    assert!(loud == 0.0 || near(loud, 0.5), "{loud}");
                    (last, read, heard) = (n, read + 1, heard + usize::from(loud > 0.0));
                }
            }
            assert!(read >= MOST && heard > 0, "{read} {heard}");
        });
    }
}
