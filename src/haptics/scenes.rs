//! Haptics in cutscenes. The title has none there, as its haptic sounds belong to the player's own actions. The mix of
//! a cutscene is not suited as a haptic signal, because it consists mostly of speech and music. It is only analysed,
//! and each event found in it is rendered as one contact (grain.rs): a short click or knock with the pitch and on the
//! side of the sound. Continuous sounds have no haptics. Few and certain events are preferred to many: a false contact
//! during quiet speech is worse than a missing one.
//!
//! Small events (a bottle, a palm on a door, fingers) are found in the single sounds before they are heard (things.rs).
//! Large ones (a blow, a shot, an explosion) are found here, in the sum of all effects. The title mixes these into one
//! group, separate from speech and music. A cutscene whose sound is one long stream bypasses that group, and the stream
//! is added to it. The title's mixer thread stores the sum at a quarter of the sampling rate (12 kHz), and the sound
//! thread analyses it shortly before it is played.
//!
//! Two measured properties distinguish a blow from a word: above 1400 Hz it reaches its peak within 5 ms, and it has a
//! part below 160 Hz. A word takes 10 ms or more, and has almost nothing below 160 Hz.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::*, fence};

use super::grain::{Grains, Shape::{Crisp, Heavy, Round, Thud}};
use super::heard::{Reader, What};
use super::kinds::Kind;
use super::rain::{RATE, mix};
use super::things::{Thing, Things};
use super::{BASE, FRAME, LOUDER, ahead, measure};

// ---- Input, on the title's mixer thread ------------------------------------

/// Offsets in the title's image (build 1.0.2.1): number of the cutscene that is playing, 0 if there is none; and the
/// numbers of the groups.
const SCENE: usize = 0x800_2EDC;
pub(super) const EFFECTS: usize = 0xAA3_6932;
pub(super) const SPEECH: usize = 0xAA3_6934;
pub(super) const MUSIC: usize = 0xAA3_692A;
/// Offsets in a group: number of channels, whether each channel has a buffer of its own, and the pointers to the
/// buffers; and the size of a group.
pub(super) const CHANNELS: usize = 0x7D0;
pub(super) const APART: usize = 0x7F8;
pub(super) const WHERE: usize = 0x670;
pub(super) const GROUP: usize = 0x820;

/// Number of the title's samples that are averaged into one: 12 kHz. And the number of the resulting samples per frame.
const EACH: usize = 4;
pub(super) const PART: usize = FRAME / EACH;
/// Weight of each of the title's 16 channels for the left and for the right side. Their order is front left, front
/// right, centre, low frequencies, then pairs of left and right: a sound in the middle has the same level in the first
/// two. (The title's final conversion from 16 channels to two uses another order, with the centre second.) Each side
/// adds half of its level to the other one, so a sound in the middle counts 1.5 on both sides, and a sound on one side
/// only counts twice as much there.
pub(super) const SIDES: [[f32; 2]; 16] = [
    [1.0, 0.5], [0.5, 1.0], [0.707, 0.707], [0.5, 0.5], [0.707, 0.354], [0.354, 0.707], [0.707, 0.354], [0.354, 0.707],
    [0.5, 0.25], [0.25, 0.5], [0.5, 0.25], [0.25, 0.5], [0.5, 0.25], [0.25, 0.5], [0.5, 0.25], [0.25, 0.5],
];
/// What bypasses the group of the effects counts for this much in the detection of large events. The speech of a
/// cutscene is there, and a word after a pause has the onset of a blow (level 0.28 to 0.33). An explosion of twice that
/// level is still detected.
pub(super) const PAST: f32 = 0.5;

/// Number of samples that are kept: a third of a second.
const KEEPS: usize = 4096;
/// The sum of the effects, left and right, indexed by the number of the sample (a quarter of the ring's count).
static HEARD: [[AtomicU32; 2]; KEEPS] = [const { [const { AtomicU32::new(0) }; 2] }; KEEPS];
/// Number of the first sample from which on there is no gap, and the end of the stored samples.
static FROM: AtomicU64 = AtomicU64::new(0);
static UP_TO: AtomicU64 = AtomicU64::new(0);

/// Level of the speech (peak) in each frame of the mixer. The effects contain only its reverberation.
static TALK: [AtomicU32; 64] = [const { AtomicU32::new(0) }; 64];

/// Address of the output group, into which all others are mixed, while a cutscene is analysed (0: none). Sounds that
/// are played directly into it bypass the effects. They are summed here and added to them.
static LAST: AtomicUsize = AtomicUsize::new(0);
static BESIDE: [[AtomicU32; 2]; PART] = [const { [const { AtomicU32::new(0) }; 2] }; PART];

/// Whether a cutscene is playing, or a scene of a script that is rendered like one (stage.rs).
pub(crate) fn plays() -> bool {
    by_number() || crate::stage::scene()
}

/// Whether the title has a cutscene playing.
pub(super) fn by_number() -> bool {
    let base = BASE.load(Relaxed);
    // SAFETY: a number in the title's image, which stays loaded.
    base != 0 && unsafe { ((base + SCENE) as *const u32).read_volatile() } != 0
}

/// Whether the haptics of cutscenes are switched on.
pub(crate) fn wanted() -> bool {
    super::soft::anew(crate::settings::haptics_feel()) && crate::settings::haptics_scenes() > 0.0
}

/// Whether the haptics of a cutscene are active. Those of the player's surroundings (grass, passing vehicles, road) are
/// then silent: their sounds are part of the analysed mix, and the camera can be elsewhere.
pub(crate) fn felt() -> bool {
    plays() && wanted()
}

/// Times of the player's last footfalls in a cutscene (frames of the ring). No step is rendered in
/// a cutscene, so a sound at these times must not be taken for a contact.
static STEPS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Called by steps.rs: a foot of the player comes down in `after` seconds.
pub(crate) fn steps(after: f32) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    if plays() {
        STEPS[NEXT.fetch_add(1, Relaxed) % STEPS.len()].store(super::RING.got() + (after.max(0.0) * RATE) as u64, Relaxed);
    }
}

/// Reduces a channel to a quarter of its samples, each of them the mean of four.
pub(super) fn quarter(of: &[f32; FRAME], mut to: impl FnMut(usize, f32)) {
    for (i, four) in of.as_chunks::<EACH>().0.iter().enumerate() {
        to(i, (four[0] + four[1] + four[2] + four[3]) * (1.0 / EACH as f32));
    }
}

/// The title's group with this number, mixed down to left and right.
///
/// # Safety
/// Only on the mixer's own thread, with its groups, at the end of its frame.
pub(super) unsafe fn two_of(groups: usize, number: usize, count: usize) -> Option<[[f32; 2]; PART]> {
    if number >= count {
        return None;
    }
    let group = groups + number * GROUP;
    let mut two = [[0.0f32; 2]; PART];
    // SAFETY: the title has just used these buffers itself.
    unsafe {
        if ((group + CHANNELS) as *const u32).read() as usize != SIDES.len() || ((group + APART) as *const u32).read() != 1 {
            return None;
        }
        for (i, [left, right]) in SIDES.iter().enumerate() {
            let channel = ((group + WHERE + i * 8) as *const *const [f32; FRAME]).read().as_ref()?;
            quarter(channel, |i, x| two[i] = [two[i][0] + left * x, two[i][1] + right * x]);
        }
    }
    Some(two)
}

/// Peak level of the title's group with this number.
///
/// # Safety
/// As for [`two_of`].
pub(super) unsafe fn top_of(groups: usize, number: usize, count: usize) -> f32 {
    if number >= count {
        return 0.0;
    }
    let group = groups + number * GROUP;
    // SAFETY: by contract.
    unsafe {
        let channels = ((group + CHANNELS) as *const u32).read().min(SIDES.len() as u32) as usize;
        let each = (0..channels).filter_map(|i| ((group + WHERE + i * 8) as *const *const [f32; FRAME]).read().as_ref());
        each.flatten().fold(0.0f32, |top, x| top.max(x.abs()))
    }
}

/// Level of the speech around this time, from 150 ms before it on, so that a gap between two words does not count as
/// silence.
fn talk(at: u64) -> f32 {
    let now = at / FRAME as u64;
    (now.saturating_sub(28)..=now + 1).map(|f| f32::from_bits(TALK[f as usize % TALK.len()].load(Relaxed))).fold(0.0, f32::max)
}

/// Address of the title's group whose number is at this offset of the image; 0: there is none.
///
/// # Safety
/// As for [`frame`].
unsafe fn group(mixer: usize, at: usize) -> usize {
    // SAFETY: by contract; the number is in the title's image.
    let (groups, count, number) = unsafe { (((mixer + 0x18) as *const usize).read(), ((mixer + 0x14) as *const u32).read(), ((BASE.load(Relaxed) + at) as *const u16).read()) };
    if groups != 0 && u32::from(number) < count { groups + usize::from(number) * GROUP } else { 0 }
}

/// Called by haptics.rs at the end of each frame of the title's mixer. `at`: number of its first sample in the ring.
///
/// # Safety
/// Only on the mixer's own thread, with its mixer.
pub(super) unsafe fn frame(mixer: usize, at: u64) {
    if !plays() || !wanted() {
        if LAST.swap(0, Relaxed) != 0 {
            BESIDE.as_flattened().iter().chain(&TALK).for_each(|b| b.store(0, Relaxed));
        }
        if super::debris::open() {
            // SAFETY: by contract; the number is in the title's image.
            let effects = unsafe {
                let (groups, count) = (((mixer + 0x18) as *const usize).read(), ((mixer + 0x14) as *const u32).read() as usize);
                two_of(groups, usize::from(((BASE.load(Relaxed) + EFFECTS) as *const u16).read()), count).unwrap_or([[0.0; 2]; PART])
            };
            super::debris::mixed(&effects, at);
        }
        // Outside of cutscenes only the sounds of the items that the player uses, of a fish that is thrown back, of
        // purchases in the workshop, of a vehicle's impacts and the music of loudspeakers are analysed.
        // SAFETY: by contract; the number is in the title's image.
        let effects = if super::items::listens() || super::rod::listens() || super::shop::listens() || super::fittings::listens() || super::debris::listens() || super::wet::listens() || super::splash::listens() || super::leaves::listens() || super::wires::listens() || super::bang::listens() || super::exhaust::listens() || super::flames::listens() || super::reload::listens() || super::rack::listens() || super::hub::listens() || super::ticks::listens() { unsafe { group(mixer, EFFECTS) } } else { 0 };
        return ahead::frame([effects, super::clubs::streams(), 0], true);
    }
    // SAFETY: by contract; the number is in the title's image.
    unsafe {
        let (groups, count) = (((mixer + 0x18) as *const usize).read(), ((mixer + 0x14) as *const u32).read() as usize);
        LAST.store(groups, Relaxed);
        let number = |at: usize| usize::from(((BASE.load(Relaxed) + at) as *const u16).read());
        ahead::frame([group(mixer, EFFECTS), 0, groups], false);
        let effects = two_of(groups, number(EFFECTS), count).unwrap_or([[0.0; 2]; PART]);
        TALK[(at / FRAME as u64) as usize % TALK.len()].store(top_of(groups, number(SPEECH), count).to_bits(), Relaxed);
        let mut past = BESIDE.each_ref().map(|both| both.each_ref().map(|b| f32::from_bits(b.swap(0, Relaxed))));
        if UP_TO.load(Relaxed) != at / EACH as u64 {
            // The analysis was paused: the stored sum is from earlier frames.
            past = [[0.0; 2]; PART];
        }
        tell(&std::array::from_fn(|i| [0, 1].map(|side| effects[i][side] + PAST * past[i][side])), at);
    }
}

/// Stores one frame of the sum.
pub(super) fn tell(heard: &[[f32; 2]; PART], at: u64) {
    let from = at / EACH as u64;
    if UP_TO.load(Relaxed) != from {
        FROM.store(from, Relaxed);
    }
    // `FROM` becomes visible before the samples that replace the oldest ones.
    fence(Release);
    for (i, x) in (from as usize..).zip(heard) {
        HEARD[i % KEEPS].iter().zip(x).for_each(|(to, x)| to.store(x.to_bits(), Relaxed));
    }
    UP_TO.store(from + PART as u64, Release);
}

/// Level of a voice left and right, from its level in each of its channels.
pub(super) fn both(channels: u32, gains: &[f32; 16]) -> [f32; 2] {
    let each = gains.iter().zip(&SIDES).take(channels as usize);
    each.fold([0.0; 2], |both, (gain, sides)| [both[0] + gain * sides[0], both[1] + gain * sides[1]])
}

/// Called by kinds.rs on the mixer's thread, for each voice in each of its groups. Only voices that are played directly
/// into the output group are used here. `made`: whether the title generates the sound itself: it is music, and not
/// used. While no cutscene is analysed, the cost is one comparison.
///
/// # Safety
/// The arguments are those of the title.
#[inline]
pub(super) unsafe fn gives(made: impl FnOnce() -> bool, channels: u32, samples: *const c_void, group: usize, now: *const [f32; 16]) {
    if LAST.load(Relaxed) != group || group == 0 {
        return;
    }
    // SAFETY: by contract.
    let (Some(samples), both) = (unsafe { samples.cast::<[f32; FRAME]>().as_ref() }, both(channels, unsafe { &*now })) else { return };
    if made() {
        return;
    }
    quarter(samples, |i, x| {
        for (to, gain) in BESIDE[i].iter().zip(both) {
            to.store((f32::from_bits(to.load(Relaxed)) + gain * x).to_bits(), Relaxed);
        }
    });
}

// ---- Large events in the sum of the effects --------------------------------

/// Sampling rate of the analysis (Hz).
const HERE: f32 = RATE / EACH as f32;
/// Number of samples in one analysis window, and its length (s): 1.33 ms.
const LOOK: usize = 16;
const SECONDS: f32 = LOOK as f32 / HERE;

/// Splits a signal into the parts below and above a frequency (second order).
#[derive(Clone, Copy)]
pub(super) struct Split {
    by: [f32; 3],
    kept: [f32; 2],
}

impl Split {
    pub(super) fn at(hz: f32) -> Self {
        let g = (std::f32::consts::PI * hz / HERE).tan();
        let a = 1.0 / (1.0 + g * (g + std::f32::consts::SQRT_2));
        Self { by: [a, g * a, g * g * a], kept: [0.0; 2] }
    }

    /// Returns the part below and the part above the frequency.
    pub(super) fn step(&mut self, x: f32) -> [f32; 2] {
        let ([a, b, c], [one, two]) = (self.by, self.kept);
        let rest = x - two;
        let (band, low) = (a * one + b * rest, two + b * one + c * rest);
        self.kept = [2.0 * band - one, 2.0 * low - two];
        [low, x - std::f32::consts::SQRT_2 * band - low]
    }
}

/// Limits of the bands (Hz): the low band is below the first value, the high band above the second one.
const LOW: f32 = 160.0;
const HIGH: f32 = 1400.0;
/// One analysis window: energy of the low, the middle and the high band (mean squares, the sum of both sides), and the
/// peak on each side.
#[derive(Clone, Copy, Default)]
struct Look {
    parts: [f32; 3],
    top: [f32; 2],
}
/// Number of windows that are kept.
const LOOKS: usize = 64;

/// Criteria for the onset of an event: of a crack in the high band, and of a boom in the low band. Each has two limits
/// (dB): above the level just before ([`BEFORE`]), and above the usual level.
struct Way {
    crack: [f32; 2],
    boom: [f32; 2],
    /// Minimum peak level. A quieter event is a small one (things.rs).
    from: f32,
    /// Minimum level of the two lower bands in a crack (root mean square), and minimum share of the low band in its
    /// energy.
    under: f32,
    lows: f32,
    /// Minimum level of the low band in a boom (root mean square), the number of windows within which it is reached,
    /// and the minimum share of the low band in the energy.
    deep: f32,
    within: u64,
    mostly: f32,
    /// An event without a distinct onset: minimum level of the two lower bands (root mean square), and the minimum
    /// difference from the usual level (dB).
    grown: f32,
    over: f32,
}
const WAY: Way = Way { crack: [12.0, 6.0], boom: [15.0, 12.0], from: 0.28, under: 0.012, lows: 0.003, deep: 0.08, within: 24, mostly: 0.12, grown: 0.20, over: 14.0 };

/// Range of the earlier windows with which the current one is compared: for a crack, and for a boom, whose onset can
/// take 25 ms.
const BEFORE: [[u64; 2]; 2] = [[4, 30], [20, 50]];
/// A crack reaches its peak within `SHARP` windows: the energy of its high band is then at least `NEARLY` times any
/// later one, whereas a word continues to rise. Its other bands are evaluated after `KNOWN` windows (the first value is
/// for a peak above `PLAIN`), and after `LATEST` windows it is discarded.
const SHARP: u64 = 4;
const NEARLY: f32 = 0.63;
const KNOWN: [u64; 2] = [2, 5];
const LATEST: u64 = 9;
/// Peak level from which on the shorter time applies.
const PLAIN: f32 = 0.30;
/// Number of windows for a recent average. `ANEW`: minimum number of windows between an event and one without a
/// distinct onset.
const OF_LATE: u64 = 16;
/// Half a period of 38 Hz (windows). Over a shorter time, the level of a low sound fluctuates with its waveform.
const HALF: u64 = 10;
const ANEW: u64 = 225;
/// Time constant of the usual level (s).
const USUAL: f32 = 0.8;
/// Negligible energy (mean square).
const NOTHING: f32 = 1e-9;

/// A large event.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Happens {
    /// Its time (frames of the ring).
    pub at: u64,
    /// Peak level left and right, as mixed (1: full scale).
    pub loud: [f32; 2],
    /// Share of the low and of the high band in its energy.
    pub low: f32,
    pub high: f32,
    /// Ratio of its level to the usual one.
    pub over: f32,
    /// A swell in the low band without a crack.
    pub boom: bool,
}

/// A possible event: the window in which it began, and the highest energy of the high band in its first windows.
#[derive(Clone, Copy)]
struct Maybe {
    since: u64,
    first: f32,
}

/// Finds the large events in the sum of all effects.
pub(super) struct Ear {
    split: [[Split; 2]; 2],
    /// The current window, and the number of samples in it.
    look: Look,
    n: usize,
    looks: [Look; LOOKS],
    /// Number of windows so far.
    all: u64,
    usual: [f32; 3],
    crack: Option<Maybe>,
    boom: Option<Maybe>,
    /// The windows until which a crack and a boom still belong to the previous event; and the window of the last event.
    same: [u64; 2],
    last: u64,
    /// Number of the next sample, as in [`HEARD`].
    next: u64,
}

impl Ear {
    pub(super) fn new() -> Self {
        Self { split: [[Split::at(LOW), Split::at(HIGH)]; 2], look: Look::default(), n: 0, looks: [Look::default(); LOOKS], all: 0, usual: [0.0; 3], crack: None, boom: None, same: [0; 2], last: 0, next: 0 }
    }

    fn ago(&self, n: u64) -> &Look {
        &self.looks[(self.all - 1).wrapping_sub(n) as usize % LOOKS]
    }

    /// Energy of a band `n` windows ago, averaged over two windows.
    fn part(&self, n: u64, part: usize) -> f32 {
        0.5 * (self.ago(n).parts[part] + self.ago(n + 1).parts[part])
    }

    /// Processes one sample. An event is returned as soon as its criteria are met.
    pub(super) fn step(&mut self, x: [f32; 2]) -> Option<Happens> {
        for side in 0..2 {
            let x = if x[side].is_finite() { x[side] } else { 0.0 };
            let [low, rest] = self.split[side][0].step(x);
            let [body, high] = self.split[side][1].step(rest);
            for (to, x) in self.look.parts.iter_mut().zip([low, body, high]) {
                *to += x * x / LOOK as f32;
            }
            self.look.top[side] = self.look.top[side].max(x.abs());
        }
        self.n += 1;
        if self.n < LOOK {
            return None;
        }
        self.looks[self.all as usize % LOOKS] = std::mem::take(&mut self.look);
        (self.n, self.all) = (0, self.all + 1);
        // Denormal numbers slow the filters down.
        self.split.as_flattened_mut().iter_mut().flat_map(|s| &mut s.kept).for_each(|k| if k.abs() < 1e-15 { *k = 0.0 });
        // There are not enough earlier windows yet.
        if self.all <= BEFORE[1][1] + 1 {
            (0..3).for_each(|i| self.usual[i] = self.usual[i].max(self.ago(0).parts[i]));
            return None;
        }
        let happens = self.looks();
        if happens.is_some() {
            self.last = self.all;
        }
        for i in 0..3 {
            self.usual[i] += (self.ago(3).parts[i] - self.usual[i]) * (SECONDS / USUAL);
        }
        happens
    }

    /// Whether the energy of a band exceeds that of the earlier windows in this range and the usual one, each by its
    /// limit (dB).
    fn begins(&self, part: usize, by: [f32; 2], [from, to]: [u64; 2]) -> bool {
        let before = (from..=to).fold(0.0f32, |top, n| top.max(self.part(n, part)));
        let times = by.map(|db| 10f32.powf(0.1 * db));
        self.part(0, part) > (times[0] * (before + NOTHING)).max(times[1] * (self.usual[part] + NOTHING))
    }

    fn looks(&mut self) -> Option<Happens> {
        let now = self.all - 1;
        if self.crack.is_none() && now >= self.same[0] && self.begins(2, WAY.crack, BEFORE[0]) {
            self.crack = Some(Maybe { since: now, first: 0.0 });
        }
        if self.boom.is_none() && now >= self.same[1] && self.begins(0, WAY.boom, BEFORE[1]) {
            self.boom = Some(Maybe { since: now, first: 0.0 });
        }
        if let Some(mut maybe) = self.crack {
            let age = now - maybe.since;
            let high = self.part(0, 2);
            if age < SHARP {
                maybe.first = maybe.first.max(high);
            }
            self.crack = Some(maybe);
            let is = self.is(age + 1, false);
            let (loud, under) = (is.loud[0].max(is.loud[1]), (0..=age).fold(0.0f32, |top, n| top.max(self.ago(n).parts[0] + self.ago(n).parts[1])).sqrt());
            if NEARLY * high > maybe.first || age > LATEST {
                self.crack = None;
            } else if (age >= KNOWN[1] || age >= KNOWN[0] && loud > PLAIN) && loud > WAY.from && under > WAY.under && is.low > WAY.lows {
                // A swell in the low band that follows is part of the crack.
                (self.crack, self.boom, self.same) = (None, None, [now + BEFORE[0][0] + 2, now + BEFORE[1][1]]);
                return Some(is);
            }
        }
        // Only once a crack is ruled out.
        if let Some(maybe) = self.boom && self.crack.is_none() {
            let age = now - maybe.since;
            let is = self.is(age + 1, true);
            if self.part(0, 0).sqrt() > WAY.deep && is.low > WAY.mostly && is.loud[0].max(is.loud[1]) > WAY.from {
                (self.boom, self.same[1]) = (None, now + BEFORE[1][1]);
                return Some(is);
            }
            self.boom = self.boom.filter(|_| age < WAY.within);
        }
        // Neither a crack nor a boom, but the level has risen so far that it is an event.
        let grown = self.of_late(0, OF_LATE) + self.of_late(1, OF_LATE);
        if self.crack.is_none() && self.boom.is_none() && now >= self.last + ANEW && grown.sqrt() > WAY.grown && grown > 10f32.powf(0.1 * WAY.over) * (self.usual[0] + self.usual[1]) {
            (self.crack, self.boom, self.same) = (None, None, [now + BEFORE[0][0] + 2, now + BEFORE[1][1]]);
            return Some(self.is(OF_LATE, true));
        }
        None
    }

    /// Mean energy of a band in the latest windows.
    fn of_late(&self, part: usize, looks: u64) -> f32 {
        (0..looks).map(|n| self.ago(n).parts[part]).sum::<f32>() / looks as f32
    }

    /// The event that began `long` windows ago.
    fn is(&self, long: u64, boom: bool) -> Happens {
        let (mut loud, mut parts) = ([0.0f32; 2], [0.0f32; 3]);
        for n in 0..=long {
            let look = self.ago(n);
            loud = [0, 1].map(|i| loud[i].max(look.top[i]));
            parts = [0, 1, 2].map(|i| parts[i] + look.parts[i]);
        }
        let all = parts.iter().sum::<f32>() + NOTHING;
        Happens { at: (self.next.saturating_sub(long * LOOK as u64)) * EACH as u64, loud, low: parts[0] / all, high: parts[2] / all, over: loud[0].max(loud[1]) / (0.5 * self.usual.iter().sum::<f32>() + NOTHING).sqrt(), boom }
    }

    /// Recent level of the two lower bands together, and of the low band alone (root mean squares).
    fn now(&self) -> [f32; 2] {
        let [low, body] = if self.all < HALF { [0.0; 2] } else { [0, 1].map(|part| self.of_late(part, HALF)) };
        [(low + body).sqrt(), low.sqrt()]
    }

    /// Recent level of the low band above the usual one (root mean square).
    fn swells(&self) -> f32 {
        (self.of_late(0, OF_LATE) - 2.0 * self.usual[0]).max(0.0).sqrt()
    }

    /// Processes all samples stored since the last call; `each` is called after each window. Returns false if nothing
    /// is stored.
    fn hears(&mut self, mut each: impl FnMut(&Self, Option<Happens>)) -> bool {
        let up_to = UP_TO.load(Acquire);
        let from = FROM.load(Relaxed);
        // After a gap, or if samples were missed, the analysis starts anew.
        if self.next < from || self.next > up_to || up_to - self.next > (KEEPS - 2 * PART) as u64 {
            *self = Self { next: from.max(up_to.saturating_sub(PART as u64)), ..Self::new() };
        }
        while self.next < up_to {
            let x = HEARD[self.next as usize % KEEPS].each_ref().map(|x| f32::from_bits(x.load(Relaxed)));
            self.next += 1;
            let happens = self.step(x);
            if self.n == 0 {
                each(self, happens);
            }
        }
        up_to > from
    }
}

// ---- Contacts --------------------------------------------------------------

/// Level of a small event (share of the actuators' range at 100%): lowest loudness, the level for it, and the exponent
/// by which the level grows with the loudness. From the first value of `SLAMS` on, the exponent is the second one, up
/// to the loudness in the third. Results in dB above the perception threshold (felt.rs): 23.5 for the faintest sounds,
/// 26 to 31 for a can, a hand or a bottle, 33 at a loudness of 0.5, about 37 for a car door. 19 dB are not noticed
/// during the game, 26.6 dB are clearly perceptible.
const A_THING: [f32; 3] = [0.016, 0.115, 0.285];
const SLAMS: [f32; 3] = [0.5, 0.35, 1.6];
/// Minimum level of a contact that is attenuated by repetition (21 dB).
const AT_LEAST: f32 = 0.086;
/// A door is heavier than a bottle of the same loudness: factor for the level, and maximum pitch (0 to 1,
/// `Contact::sharp`).
const DOOR: (f32, f32) = (1.25, 0.35);
/// Factor for the level of a bottle or a glass (+1.2 dB), and of a clap of hands, which has the same level in both
/// hands (32 dB).
const PROP: f32 = 1.15;
const CLAPS: f32 = 1.25;
/// Level of a large event: a loudness, the level for it, and the exponent by which the level grows up to the first
/// value of `LOUD`. From there on the exponent is its second value, up to `STRONGEST`. Above 1 a contact becomes longer
/// instead of higher (grain.rs).
const STRONG: [f32; 3] = [0.10, 0.18, 0.64];
const LOUD: [f32; 2] = [0.35, 1.25];
const STRONGEST: f32 = 1.5;
/// Pitch of the sounds (Hz) that give the lowest and the highest contact: a palm on a door, and a snap of fingers.
/// Knuckles, a bottle on a counter and a clap of hands are in between. `FELT_AT`: frequencies of these two contacts
/// (Hz). `HIGHER`: factor for the level of the highest one, for a small and for a large event, as the hand is less
/// sensitive to it.
const HEARD_AT: [f32; 2] = [250.0, 5000.0];
pub(super) const FELT_AT: [f32; 2] = [110.0, 240.0];
const HIGHER: [f32; 2] = [1.70, 1.25];
/// The low-frequency pulse behind a contact: its frequency as a share of the contact's; and its level as a share of the
/// contact's, for the lowest and for the highest one, each for a small and for a large event.
pub(super) const LOWER: f32 = 0.64;
const BELOW: [[f32; 2]; 2] = [[0.30, 0.40], [0.30, 0.0]];
/// Range of loudness in which the pulse rises to the level `WEIGHT` (share of the contact's level, for a small and for
/// a large event).
const HEAVY: [f32; 2] = [0.35, 1.0];
const WEIGHT: [f32; 2] = [0.5, 1.0];
/// Ratio of a large event to the usual level: below the first value it is omitted, up to the second it has the share
/// `LEAST` of its level, from the third on all of it. This attenuation ends in the range `TRULY` of the loudness.
const STANDS_OUT: [f32; 3] = [2.5, 4.5, 9.0];
const LEAST: f32 = 0.35;
const TRULY: [f32; 2] = [0.3, 0.7];
/// Largest side of a contact in a scene of a script: the other hand has 6 dB less.
const BOTH: f32 = 0.6;
/// Random variation of the pitch, and of the level of a small and of a large event.
const UNLIKE: f32 = 0.05;
const STRONGER: [f32; 2] = [0.05, 0.10];
/// After a contact there is no other one for this time (frames of the ring) unless it is `TWICE` as loud. Fingers that
/// drum on a table have intervals of 60 ms.
const RESTS: u64 = 2160;
const TWICE: f32 = 2.0;
/// Within this time after a contact, an event below this share of its loudness is a part of it, such as the second
/// click of a lock.
const BEHIND: u64 = 7200;
const PART_OF_IT: f32 = 0.35;
/// A series of contacts: time constant with which their number decays (s). Above `MANY`, only events with this share of
/// the loudness of the loudest one are rendered.
const ROW: f32 = 1.2;
const MANY: f32 = 7.0;
const AS_LOUD: f32 = 0.5;
/// Repeated quiet contacts are attenuated: number from which on they are, attenuation for each further one, and time
/// constant of the recovery (s). `NOT`: range of loudness in which the attenuation ends; blows are not attenuated.
const FIRST: f32 = 4.0;
const WEARS: f32 = 0.6;
const RECOVERS: f32 = 3.0;
const NOT: [f32; 2] = [0.20, 0.45];
/// During speech, a large event below this share of the speech's level is omitted, as it can be its reverberation.
const UNDER: f32 = 0.35;
/// From this time before a footfall of the player to this time after it (frames), a sound below the loudness `STAMPS`
/// is the sound of the step.
const STEP: [u64; 2] = [2400, 4800];
const STAMPS: f32 = 0.30;
/// If a haptic sound of the title above this level begins within this time of an event (frames), the event is not
/// rendered.
const OWN: f32 = 0.008;
const NEAR: u64 = 1680;
/// Latency of the title's own sound (ms), counted from the moment at which the haptics hand over a frame for the same
/// time: 25 to 40 ms from the title's mixer to the ear, minus about 10 ms by which that mixer is ahead of the haptics.
const HEARD_IN: f32 = 20.0;

/// Lead of a contact that is known before its sound (frames): the output latency minus the latency of the sound.
pub(super) fn sooner() -> u64 {
    ((super::latency::output_ms() - HEARD_IN).max(0.0) * RATE / 1000.0) as u64
}

/// A heavy event can swell after its onset. At these times after it (s) the level of the low band is evaluated: a root
/// mean square, `OF_TOP` is its ratio to the peak. Above `SWELLS`, and if it gives more than `MORE` times the present
/// weight, another low-frequency pulse is generated.
const LATER: [f32; 5] = [0.024, 0.048, 0.085, 0.130, 0.190];
const OF_TOP: f32 = 0.60;
const SWELLS: f32 = 0.20;
const MORE: f32 = 1.4;
/// If the level at the second of these times is above this value, the event continues like an explosion: grains at
/// intervals in this range (s), for at most this time (s), and their level as a share of the contact's. `DIES`:
/// exponents by which they decrease with the level of the sound, for a high and for a low one.
const ROLLS: f32 = 0.27;
const GAPS: [f32; 2] = [0.018, 0.046];
const GOES_ON: f32 = 1.2;
const BESIDE_IT: f32 = 0.75;
const DIES: [f32; 2] = [1.5, 0.9];
/// Approximate ratio of the root mean square of a sound to its peak.
const MEAN: f32 = 0.4;

/// An event to be rendered: a large one in the sum of the effects, or a small one in a single sound.
struct Contact {
    at: u64,
    loud: [f32; 2],
    /// Pitch, from a palm on a door (0) to a snap of fingers (1).
    sharp: f32,
    /// Ratio of its level to the usual one.
    over: f32,
    boom: bool,
    /// The small event. If it is that of a hand ([`Thing::hands`]), it can also be a step of the player. None: a large
    /// event.
    thing: Option<Thing>,
}

impl Contact {
    fn large(h: Happens) -> Self {
        Self { at: h.at, loud: h.loud, sharp: (2.0 * h.high).min(1.0), over: h.over, boom: h.boom, thing: None }
    }

    fn small(t: Thing) -> Self {
        Self { at: t.at, loud: t.loud, sharp: sharp(t.hz), over: f32::INFINITY, boom: false, thing: Some(t) }
    }
}

/// For the log.
impl std::fmt::Display for Contact {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let loud = self.loud[0].max(self.loud[1]);
        match self.thing {
            Some(t) => {
                match t.what {
                    What::Bank(bank) => write!(to, "bank {bank} no {}", t.wave)?,
                    What::Piece(piece) => write!(to, "piece {piece:08X}")?,
                    What::Made => write!(to, "made")?,
                }
                write!(to, ", {loud:.3} at {:.0} Hz", t.hz)
            }
            None => write!(to, "{} in all, {loud:.2}, {:.1} times over the rest", if self.boom { "a boom" } else { "a crack" }, self.over),
        }
    }
}

/// State of what can follow the last contact.
#[derive(Clone, Copy)]
struct Tail {
    since: u64,
    next: u64,
    /// Its highest level (root mean square), the level of the contact, and its side.
    top: f32,
    strong: f32,
    side: f32,
    /// Number of evaluations so far ([`LATER`]); level of its low-frequency pulse; ratio of the contact's level to that
    /// for its loudness alone; and whether it continues ([`ROLLS`]).
    asked: usize,
    weight: f32,
    times: f32,
    rolls: bool,
}

/// Reasons to omit an event: the title has a haptic sound of its own, it can be the reverberation of speech, it is a
/// step of the player.
const WHY: [&str; 3] = ["as the title has its own", "small ones under a talk", "steps of the player"];

/// Generates the haptics of cutscenes. Used on the sound thread.
pub(super) struct Scenes {
    ear: Ear,
    things: Things,
    grains: Grains,
    /// The title's own haptic sounds, and the times at which the last ones began.
    pad: Reader,
    own: [u64; 8],
    waits: [Option<Happens>; 4],
    tail: Option<Tail>,
    /// Time and loudness of the last contact; number of recent contacts, the loudness of the loudest of them, and the
    /// number that attenuates repeated ones ([`FIRST`]).
    last: (u64, f32),
    row: f32,
    loudest: f32,
    worn: f32,
    /// Whether a cutscene is analysed. Of the current one: first and latest frame of the ring, number of contacts, and
    /// the highest level.
    on: bool,
    long: [u64; 2],
    made: (u32, f32),
    left: [u32; WHY.len()],
    lines: u32,
}

/// Pitch of the contact for a sound of this pitch (Hz): 0 is the lowest, 1 the highest ([`FELT_AT`]).
pub(super) fn sharp(hz: f32) -> f32 {
    part(hz.max(1.0).ln(), HEARD_AT.map(f32::ln))
}

/// Level of a small event of this loudness at 100%.
pub(super) fn thing(loud: f32) -> f32 {
    let ([quiet, is, power], [slams, faster, most]) = (A_THING, SLAMS);
    is * (loud.clamp(quiet, slams) / quiet).powf(power) * (loud.clamp(slams, most) / slams).powf(faster)
}

/// The same for a large event.
fn by(loud: f32) -> f32 {
    let [at, is, power] = STRONG;
    let small = is * (loud.min(LOUD[0]) / at).powf(power);
    (small * (loud / LOUD[0]).max(1.0).powf(LOUD[1])).min(STRONGEST)
}

fn part(x: f32, [from, to]: [f32; 2]) -> f32 {
    ((x - from) / (to - from)).clamp(0.0, 1.0)
}

impl Scenes {
    pub(super) fn new(seed: u64) -> Self {
        Self {
            ear: Ear::new(), things: Things::new(), grains: Grains::new(seed), pad: Reader::new(), own: [0; 8], waits: [None; 4], tail: None,
            last: (0, 0.0), row: 0.0, loudest: 0.0, worn: 0.0, on: false, long: [0; 2], made: (0, 0.0), left: [0; WHY.len()], lines: 0,
        }
    }

    /// Called before each block, whose first sample is frame `from` of the title's mixer and which has `frames` frames.
    /// `strong`: the configured strength; 0: switched off.
    /// Returns whether events are rendered now.
    pub(super) fn hears(&mut self, from: u64, frames: usize, strong: f32) -> bool {
        while let Some(b) = self.pad.next() {
            // A sound of an unknown kind is played at a very low level (level.rs) and does not replace a contact.
            if b.kind != Kind::Other && b.loud().into_iter().fold(0.0, f32::max) > OWN {
                self.own.rotate_right(1);
                self.own[0] = b.at;
            }
        }
        if !(strong > 0.0) || !plays() {
            self.ends();
            return false;
        }
        if !std::mem::replace(&mut self.on, true) {
            self.long[0] = from;
            self.things.forget();
            tracing::info!("haptics: a cutscene, felt from what is heard");
        }
        let seconds = frames as f32 / RATE;
        let left = |fades: f32| (-seconds / fades).exp();
        let until = from + frames as u64;
        (self.long[1], self.row, self.loudest, self.worn) = (until, self.row * left(ROW), self.loudest * left(ROW), self.worn * left(RECOVERS));
        // Small events are known before they are heard.
        let sooner = sooner();
        let soon = |at: u64| at.saturating_sub(from + sooner) as f32 / RATE;
        self.things.looks();
        while let Some(t) = self.things.next(until + sooner) {
            self.makes(Contact::small(t), soon(t.at), strong);
        }
        // Large events are kept until they are due.
        let mut ear = std::mem::replace(&mut self.ear, Ear::new());
        ear.hears(|ear, happens| {
            if let Some(h) = happens && let Some(to) = self.waits.iter_mut().find(|w| w.is_none()) {
                *to = Some(h);
            }
            self.goes_on(ear, from);
        });
        self.ear = ear;
        for i in 0..self.waits.len() {
            if let Some(h) = self.waits[i].take_if(|h| h.at < until) {
                self.makes(Contact::large(h), h.at.saturating_sub(from) as f32 / RATE, strong);
            }
        }
        true
    }

    /// The cutscene is over, or its haptics have been switched off.
    fn ends(&mut self) {
        if !std::mem::replace(&mut self.on, false) {
            return;
        }
        let ((made, top), left) = (std::mem::take(&mut self.made), std::mem::take(&mut self.left));
        let left = left.iter().zip(WHY).map(|(n, why)| format!("{n} {why}")).collect::<Vec<_>>().join(", ");
        tracing::info!("haptics: the cutscene is over after {:.0} s: {made} contacts, the strongest {top:.2}; left out: {left}, {} in single sounds; {}", self.after(self.long[1]), self.things.left, ahead::told());
        (self.waits, self.tail) = ([None; 4], None);
        (self.ear, self.row, self.loudest, self.worn) = (Ear::new(), 0.0, 0.0, 0.0);
        self.grains.call_off();
    }

    /// Time from the start of the cutscene (s).
    fn after(&self, at: u64) -> f32 {
        at.saturating_sub(self.long[0]) as f32 / RATE
    }

    /// Renders a contact that is due in `after` seconds, unless it is to be omitted.
    fn makes(&mut self, c: Contact, after: f32, strong: f32) {
        let loud = c.loud[0].max(c.loud[1]);
        let near = c.at.abs_diff(self.last.0);
        if near < RESTS && loud < TWICE * self.last.1 || near < BEHIND && loud < PART_OF_IT * self.last.1 || self.row > MANY && loud < AS_LOUD * self.loudest {
            return;
        }
        let foot = c.thing.is_none_or(|t| t.hands) && loud < STAMPS;
        let not = [
            self.own.iter().any(|own| *own != 0 && own.abs_diff(c.at) < NEAR),
            c.thing.is_none() && loud < UNDER * talk(c.at),
            foot && STEPS.iter().map(|s| s.load(Relaxed)).any(|s| s != 0 && c.at + STEP[0] > s && c.at < s + STEP[1]),
        ];
        if let Some(why) = not.iter().position(|not| *not) {
            self.left[why] += 1;
            return;
        }
        let stands = mix([LEAST, 1.0], part(c.over, [STANDS_OUT[1], STANDS_OUT[2]])).max(part(loud, TRULY));
        if c.over < STANDS_OUT[0] && stands <= LEAST {
            return;
        }
        let stands = stands * (1.0 / (1.0 + WEARS * (self.worn - FIRST).max(0.0))).max(part(loud, NOT));
        (self.last, self.row, self.loudest, self.worn) = ((c.at, loud), self.row + 1.0, self.loudest.max(loud), self.worn + 1.0);
        let g = &mut self.grains;
        // 0: a small event, 1: a large one.
        let (all, door, claps) = (usize::from(c.thing.is_none()), c.thing.is_some_and(|t| t.door()), c.thing.is_some_and(|t| t.claps));
        let kind = c.thing.map_or(1.0, |t| if door { DOOR.0 } else if claps { CLAPS } else if t.prop() || t.drop { PROP } else { 1.0 });
        let times = stands * g.unlike(STRONGER[all]);
        let sharp = if door { c.sharp.min(DOOR.1) } else { c.sharp };
        // A drop of water is always a light tick, however loud it is.
        let heard = if c.thing.is_some_and(|t| t.drop) { A_THING[0] } else { loud };
        let is = if all == 0 { (thing(heard) * times).max(AT_LEAST) * kind } else { by(loud) * times };
        let (is, times) = (is * strong * mix([1.0, HIGHER[all]], sharp), times * strong);
        // A sound that is twice as loud on one side is rendered on that side only.
        let side = if claps { 0.0 } else { (3.0 * (c.loud[1] - c.loud[0]) / (c.loud[0] + c.loud[1] + 1e-6)).clamp(-1.0, 1.0) };
        let side = if by_number() { side } else { side.clamp(-BOTH, BOTH) };
        let [a, b] = [0, 1].map(|_| g.unlike(UNLIKE));
        let heavy = part(loud, HEAVY);
        let weight = if c.boom {
            let waves = if heavy > 0.5 { Heavy } else { Thud };
            g.strike(after, (mix([112.0, 88.0], heavy) * a, Round, 0.6 * is), (mix([72.0, 58.0], heavy) * b, waves, is), 0.006, 0.4 * side);
            is
        } else {
            // A short pulse with the pitch of the sound, and a low-frequency pulse behind it.
            let hz = mix(FELT_AT, sharp) * a;
            let weight = mix([mix(BELOW[all], sharp), WEIGHT[all]], heavy) * is;
            // Only a large event can be an explosion, whose pulse has several oscillations.
            let waves = match all {
                0 => Round,
                _ if heavy > 0.75 => Heavy,
                _ if heavy > 0.25 => Thud,
                _ => Round,
            };
            // A heavy event is in both hands, stronger in the one on its side.
            g.strike(after, (hz, if sharp > 0.4 { Crisp } else { Round }, is.min(1.0)), (mix([LOWER * hz, 61.0], (2.0 * heavy).min(1.0)) * b, waves, weight), 0.003, side * mix([1.0, 0.75], heavy));
            weight
        };
        self.made = (self.made.0 + 1, self.made.1.max(is));
        let next = c.at + (mix(GAPS, g.dice.roll()) * RATE) as u64;
        self.tail = Some(Tail { since: c.at, next, top: MEAN * loud, strong: is, side, asked: 0, weight, times, rolls: false });
        if measure::ON && self.lines < 400 {
            self.lines += 1;
            tracing::info!("scene: at {:.2} s a contact of {is:.2} at {:.0} Hz, side {side:.2}: {c}", self.after(c.at), mix(FELT_AT, sharp));
        }
    }

    /// Called after each analysis window: renders the swell behind the last contact, and its continuation.
    fn goes_on(&mut self, ear: &Ear, from: u64) {
        let Some(mut tail) = self.tail else { return };
        let ([loud, low], at) = (ear.now(), ear.next * EACH as u64);
        if at < tail.since {
            return;
        }
        let g = &mut self.grains;
        let after = at.saturating_sub(from) as f32 / RATE;
        tail.top = tail.top.max(loud);
        let (age, still) = ((at - tail.since) as f32 / RATE, loud / (tail.top + 1e-6));
        if tail.asked < LATER.len() && age >= LATER[tail.asked] {
            let swells = ear.swells() / OF_TOP;
            tail.rolls |= tail.asked == 1 && swells > ROLLS;
            tail.asked += 1;
            let weight = tail.times * by(swells);
            if swells > SWELLS && weight > MORE * tail.weight {
                let heavy = part(swells, HEAVY);
                let hz = mix([68.0, 57.0], heavy) * g.unlike(UNLIKE);
                g.hit(after, hz, if heavy > 0.5 { Heavy } else { Thud }, weight, 0.4 * tail.side);
                (tail.weight, tail.strong, self.made.1) = (weight, tail.strong.max(weight), self.made.1.max(weight));
            }
        }
        if at >= tail.next {
            if tail.rolls && still > 0.30 {
                // Share of the low band in the current level.
                let deep = (low / (loud + 1e-6)).min(1.0);
                let by = BESIDE_IT * still.powf(mix(DIES, deep)) * mix([0.35, 1.0], g.dice.roll()) * (1.0 - 0.6 * age / GOES_ON);
                let (hz, side) = (mix([140.0, 60.0], deep) * g.unlike(0.15), mix([1.0, 0.6], deep) * tail.side + 0.4 * (g.dice.roll() - 0.5));
                g.touch(after, hz, if deep > 0.6 { Thud } else { Round }, by * tail.strong, side.clamp(-1.0, 1.0));
            }
            tail.next = at + (mix(GAPS, g.dice.roll()) * RATE) as u64;
        }
        self.tail = Some(tail).filter(|_| age < GOES_ON && (age <= LATER[LATER.len() - 1] || tail.rolls && still > 0.15));
    }

    /// For the tests: number of contacts in this cutscene.
    #[cfg(test)]
    pub(super) fn made(&self) -> u32 {
        self.made.0
    }

    /// Highest level that is due within this number of frames (order.rs), at the scale of the title's mix.
    pub(super) fn soon(&self, frames: i32) -> f32 {
        self.grains.soon(frames).min(1.0) / LOUDER
    }

    /// Adds the contacts to `block`, at the scale of the title's mix, which is amplified on its way to the actuators.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]]) {
        self.grains.blend(block);
    }

}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::ahead::tests::Player;
    use super::super::felt::{best, levels};
    use super::super::grain::tests::{between, force};
    use super::super::things::tests::THINGS;
    use super::*;

    /// A test signal of 12 kHz, the same on both sides: its length (s), and its value at each time.
    pub(crate) fn sound(seconds: f32, at: impl Fn(f32, &mut u32) -> f32) -> Vec<[f32; 2]> {
        let mut dice = 7u32;
        (0..(seconds * HERE) as usize).map(|i| [at(i as f32 / HERE, &mut dice); 2]).collect()
    }
    /// White noise with a peak of 1.
    fn hiss(dice: &mut u32) -> f32 {
        *dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *dice as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
    fn tone(hz: f32, t: f32) -> f32 {
        (std::f32::consts::TAU * hz * t).sin()
    }
    /// A fist or a door at the time `at`: a crack that decays within 15 ms, and a low-frequency part.
    pub(crate) fn blow(t: f32, at: f32, loud: f32, dice: &mut u32) -> f32 {
        let t = t - at;
        if t < 0.0 { 0.0 } else { loud * (0.6 * hiss(dice) * (-t / 0.008).exp() + 0.7 * tone(95.0, t) * (-t / 0.035).exp()) }
    }
    /// A word: a voice of 130 Hz with its harmonics, which takes 25 ms to reach its level, after a sibilant.
    fn word(t: f32, at: f32, loud: f32, dice: &mut u32) -> f32 {
        let s = if (0.0..0.09).contains(&(t - at)) { 0.35 * hiss(dice) * ((t - at) / 0.03).min(1.0) } else { 0.0 };
        let t = t - at - 0.08;
        let voice: f32 = (1..18).map(|n| tone(130.0 * n as f32, t) / (1.0 + 0.4 * (n as f32 - 4.0).abs())).sum();
        loud * (s + if (0.0..0.25).contains(&t) { 0.4 * voice * (t / 0.025).min(1.0) * ((0.25 - t) / 0.05).min(1.0) } else { 0.0 })
    }
    /// Quiet background noise.
    pub(crate) fn street(dice: &mut u32) -> f32 {
        0.004 * hiss(dice)
    }

    fn found(of: &[[f32; 2]]) -> Vec<(f32, Happens)> {
        let mut ear = Ear::new();
        of.iter().enumerate().filter_map(|(i, x)| ear.step(*x).map(|h| (i as f32 / HERE, h))).collect()
    }

    #[test]
    fn a_blow_is_distinguished_from_speech() {
        for loud in [0.45, 0.8, 1.2] {
            let all = found(&sound(3.0, |t, d| street(d) + blow(t, 1.0, loud, d) + blow(t, 2.0, 0.8 * loud, d)));
            assert_eq!(all.len(), 2, "{loud}: {all:?}");
            assert!(all.iter().zip([1.0, 2.0]).all(|((t, h), at)| (0.0..0.016).contains(&(t - at)) && !h.boom && h.low > 0.01 && h.high > 0.2), "{loud}: {all:?}");
        }
        // Speech of four words per second at full level.
        let talk = found(&sound(20.0, |t, d| street(d) + word(t % 0.27, 0.01, 0.4, d)));
        assert!(talk.len() <= 1, "{} in 20 s: {:?}", talk.len(), &talk[..talk.len().min(4)]);
        // Small events are left to things.rs.
        assert_eq!(found(&sound(2.0, |t, d| street(d) + blow(t, 1.0, 0.15, d))), []);
    }

    #[test]
    fn a_continuous_sound_is_no_event() {
        let wind = |t: f32, d: &mut u32| 0.12 * hiss(d) * (0.6 + 0.4 * tone(0.7, t));
        let engine = |t: f32, _: &mut u32| 0.3 * (tone(38.0, t) + 0.5 * tone(76.0, t) + 0.3 * tone(152.0, t)) * (0.7 + 0.3 * tone(9.5, t)) * (t / 0.8).min(1.0);
        assert_eq!(found(&sound(6.0, wind)), []);
        let all = found(&sound(6.0, engine));
        assert!(all.len() <= 1 && all.iter().all(|a| a.0 < 1.0), "nothing except its start: {all:?}");
        // Rain with single drops.
        assert_eq!(found(&sound(6.0, |_, d| 0.05 * hiss(d) + if hiss(d) > 0.9995 { 0.1 } else { 0.0 })), []);
        assert_eq!(found(&[[f32::NAN, f32::INFINITY]; 6000]), []);
    }

    #[test]
    fn a_swelling_low_sound_is_a_single_boom() {
        let far = |t: f32, d: &mut u32| { let t = t - 1.0; street(d) + if t < 0.0 { 0.0 } else { 0.5 * tone(48.0, t) * (t / 0.018).min(1.0) * (-t / 0.4).exp() } };
        let all = found(&sound(3.0, far));
        assert!(all.len() == 1 && all[0].1.boom && (1.0..1.04).contains(&all[0].0) && all[0].1.low > 0.7, "{all:?}");
    }

    // ---- The whole chain with the ring

    /// The signal at the actuators and the number of contacts for a cutscene with this mix, passed on frame by frame as
    /// by the title's mixer.
    pub(crate) fn hands(of: &[[f32; 2]], strong: f32, mut also: impl FnMut(u64)) -> (Vec<[f32; 2]>, u32) {
        let mut image = vec![0u8; 0xB07_0000];
        image[SCENE] = u8::from(!crate::stage::scene());
        BASE.store(image.as_ptr() as usize, Relaxed);
        super::super::latency::reset(60.0);
        let mut scenes = Scenes::new(7);
        let from = super::super::RING.got();
        let (mut all, mut fed) = (Vec::new(), from);
        for part in of.chunks_exact(PART) {
            let at = super::super::RING.got();
            also(at - from);
            tell(part.try_into().unwrap(), at);
            super::super::RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            // The sound thread is 9 ms behind the mixer.
            while fed + 480 + 432 <= at + 256 {
                let mut block = [[0.0; 2]; 480];
                assert_eq!(scenes.hears(fed, 480, strong), strong > 0.0);
                scenes.add(&mut block);
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
                fed += 480;
            }
        }
        let made = scenes.made.0;
        // The cutscene is over: no further contact begins.
        image[SCENE] = 0;
        crate::stage::as_if(false);
        assert!(!plays() && !scenes.hears(fed, 480, strong));
        let mut after = [[0.0; 2]; 4800];
        for _ in 0..2 {
            scenes.add(&mut after);
        }
        assert!(after[2400..].iter().all(|x| *x == [0.0; 2]));
        BASE.store(0, Relaxed);
        (all, made)
    }
    /// A single sound that the title plays: its bank, its samples, and its level left and right. It begins shortly
    /// after the cutscene.
    pub(crate) fn alone(bank: u32, wave: Vec<f32>, gains: [f32; 2], mut also: impl FnMut(u64)) -> (Vec<[f32; 2]>, u32) {
        let quiet = sound(wave.len() as f32 / RATE + 0.3, |_, d| street(d));
        let (mut player, mut wave) = (None, Some(wave));
        let is = hands(&quiet, 1.0, |at| {
            if at >= BEGINS {
                player.get_or_insert_with(|| Player::one(9, What::Bank(bank), wave.take().unwrap())).frame(gains);
            }
            ahead::frame([1, 0, 0], false);
            also(at);
        });
        ahead::frame([0, 0, 0], false);
        is
    }
    const BEGINS: u64 = 4 * FRAME as u64;
    fn top(of: &[[f32; 2]], side: usize) -> f32 {
        of.iter().fold(0.0, |top, x| top.max(x[side].abs()))
    }

    #[test]
    fn a_blow_is_felt_as_it_is_heard_and_on_its_side() {
        let _one = super::super::tests::one();
        let mut last = 0.0;
        for loud in [0.32, 0.7, 3.0] {
            let mut of = sound(1.5, |t, d| street(d) + blow(t, 1.0, loud, d));
            of.iter_mut().for_each(|x| x[1] *= 0.4);
            let (all, made) = hands(&of, 1.0, |_| {});
            // By the acceleration of the controller (m/s²): it grows with the loudness and is higher on the side of the
            // sound; a heavy event is in both hands.
            let (left, right) = (force(&all, 0), force(&all, 1));
            assert!(made == 1 && left > 1.3 * last && left > 1.5 * right && right > 0.0 && top(&all, 0) < 1.0, "{loud}: {made}, {left} {right}");
            let first = all.iter().position(|x| x[0].abs() > 0.02).unwrap() as f32 / RATE;
            assert!((1.0..1.015).contains(&first), "{loud}: felt {:.1} ms after it", (first - 1.0) * 1000.0);
            // Nothing is left after a third of a second.
            assert!(top(&all[(1.35 * RATE) as usize..], 0) < 0.012, "{loud}");
            last = left;
        }
        // Proportional to the configured strength, and nothing at 0.
        let of = sound(1.5, |t, d| street(d) + blow(t, 1.0, 0.35, d));
        let [half, whole, off] = [0.5, 1.0, 0.0].map(|strong| top(&hands(&of, strong, |_| {}).0, 0));
        assert!((half / whole - 0.5).abs() < 0.05 && off == 0.0, "{half} {whole} {off}");
    }

    /// A loud event gives a high acceleration (m/s²), with little energy below 45 Hz and above 320 Hz, where the
    /// controller or the hand hardly responds.
    #[test]
    fn the_force_of_events_lies_in_the_effective_range_of_the_controller() {
        let _one = super::super::tests::one();
        for (loud, over, is) in [(0.35, 30.0..40.0, 0.6..2.2), (1.0, 42.0..52.0, 3.5..7.0), (4.0, 44.0..52.0, 3.5..7.5)] {
            let all = hands(&sound(2.0, |t, d| street(d) + blow(t, 1.0, loud, d)), 1.0, |_| {}).0;
            assert!(over.contains(&best(&all)) && is.contains(&force(&all, 0)), "{loud}: {} dB, {} m/s2", best(&all), force(&all, 0));
            let of: Vec<f32> = all[48_000..67_200].iter().map(|x| x[0]).collect();
            let [low, high] = [between(&of, 5, 45), between(&of, 320, 800)];
            assert!(low < 0.14 && high < 0.07, "{loud}: {low} under 45 Hz, {high} over 320");
        }
    }

    /// An explosion begins with a crack or grows for a while. Its low-frequency part comes in time with the sound, and
    /// it lasts longer than a blow.
    #[test]
    fn what_grows_behind_its_first_moment_has_its_weight() {
        let _one = super::super::tests::one();
        let swell = |t: f32, comes: f32, lasts: f32| if t < 0.0 { 0.0 } else { (tone(41.0, t) + 0.6 * tone(63.0, t)) * (t / comes).min(1.0) * (-t / lasts).exp() };
        let of = |cracks: f32, comes: f32| hands(&sound(2.5, |t, d| { let t = t - 1.0; street(d) + 0.5 * (swell(t, comes, 0.35) + if t < 0.0 { 0.0 } else { cracks * hiss(d) * (-t / 0.02).exp() }) }), 1.0, |_| {});
        for (cracks, comes) in [(0.5, 0.02), (0.0, 0.015), (0.0, 0.16)] {
            let (all, made) = of(cracks, comes);
            let ends = all.iter().rposition(|x| x[0].abs() > 0.03).unwrap() as f32 / RATE;
            assert!(made == 1 && (2.0..7.5).contains(&force(&all, 0)) && (1.2..2.4).contains(&ends), "{cracks} {comes}: {made} contacts, {} m/s2, until {ends} s", force(&all, 0));
        }
    }

    /// Strength of the strongest part (dB above the perception threshold), its start, and the time during which the
    /// strength is within 12 dB of it (ms).
    fn click(all: &[[f32; 2]]) -> (f32, f32, f32) {
        let felt = levels(&all.iter().map(|x| x[0]).collect::<Vec<_>>(), 3);
        let best = felt.iter().copied().fold(f32::MIN, f32::max);
        let there: Vec<usize> = (0..felt.len()).filter(|i| felt[*i] > best - 12.0).collect();
        (best, there[0] as f32, (there[there.len() - 1] + 1 - there[0]) as f32)
    }

    /// Each small event is one contact on the side of its sound, at most 25 ms long: 26 dB or more for a faint sound,
    /// 32 to 35 dB for a loud one. It is 40 ms ahead of the mixer, as the output latency of the haptics is higher than
    /// that of the sound.
    #[test]
    fn each_small_thing_is_one_short_click() {
        let _one = super::super::tests::one();
        for (name, of) in THINGS {
            let mut last = 0.0;
            for (loud, over) in [(0.05, 26.0..29.5), (0.09, 27.5..31.0), (0.18, 29.5..33.0), (0.45, 32.0..35.0)] {
                let wave = super::super::things::tests::sound(0.9, |t, d| if t < 0.5 { 0.02 * hiss(d) } else { of(t - 0.5, d) });
                let (all, made) = alone(1445, wave, [loud, 0.4 * loud], |_| {});
                let (best, first, long) = click(&all);
                assert!(made == 1 && over.contains(&best) && best > last, "{name}, {loud}: {made} contacts, {best} dB");
                let first = first - 500.0 - BEGINS as f32 / 48.0;
                assert!((-46.0..-25.0).contains(&first) && long <= 25.0, "{name}, {loud}: from {first} ms on, for {long}");
                assert!(top(&all, 0) > 1.7 * top(&all, 1), "{name}, {loud}");
                last = best;
            }
        }
    }

    /// A scene of a script: a drop of water is a light tick and a box that is shut hard a strong knock, each once and in
    /// both hands. The drop can be in a bank of water sounds, which a cutscene leaves out.
    #[test]
    fn a_drop_is_a_tick_and_a_box_a_knock_in_a_scripts_scene() {
        let _one = super::super::tests::one();
        let dies = |t: f32, ms: f32| (-1000.0 * t / ms).exp();
        let drop = |t: f32, d: &mut u32| (0.8 * tone(1700.0 + 9000.0 * t, t) + 0.1 * hiss(d)) * (t / 0.001).min(1.0) * dies(t, 9.0);
        let lid = |t: f32, d: &mut u32| 0.5 * hiss(d) * dies(t, 2.0) + (0.7 * tone(190.0, t) + 0.4 * tone(420.0, t)) * dies(t, 16.0);
        let water = (0..2000).find(|&bank| super::super::kinds::known(What::Bank(bank)) == Some(Kind::Water)).unwrap();
        let of = |scene: bool, bank: u32, of: &dyn Fn(f32, &mut u32) -> f32, gains: [f32; 2]| {
            let wave = super::super::things::tests::sound(0.9, |t, d| if t < 0.5 { 0.0 } else { of(t - 0.5, d) });
            crate::stage::as_if(scene);
            let (all, made) = alone(bank, wave, gains, |_| {});
            (made, [0, 1].map(|hand| super::super::felt::over(&all.iter().map(|x| x[hand]).collect::<Vec<_>>())))
        };
        for (what, bank, sound, loud, is) in [
            ("a drop", 1445, &drop as &dyn Fn(f32, &mut u32) -> f32, 0.030, 24.0..27.0), ("a drop", 1445, &drop, 0.045, 24.0..27.0), ("a drop", water, &drop, 0.030, 24.0..27.0),
            ("a box", 1445, &lid, 0.40, 31.5..34.5), ("a box", 1445, &lid, 0.70, 32.5..36.0),
        ] {
            for gains in [[loud; 2], [loud, 0.2 * loud], [0.2 * loud, loud]] {
                let (made, hands) = of(true, bank, sound, gains);
                let [more, less] = [hands[0].max(hands[1]), hands[0].min(hands[1])];
                assert!(made == 1 && is.contains(&more) && more - less < 7.0, "{what} of {gains:?}: {made} contacts, {hands:?} dB");
            }
        }
        // In a cutscene neither the quiet drop nor the one in a bank of water sounds is felt.
        assert_eq!([(1445, 0.03), (water, 0.3)].map(|(bank, loud)| of(false, bank, &drop, [loud; 2]).0), [0; 2]);
        // Five drops, 0.7 s apart, are five ticks; a rustling of clothes at the same level is at most four a second.
        let row = |of: &dyn Fn(f32, &mut u32) -> f32| {
            crate::stage::as_if(true);
            alone(1445, super::super::things::tests::sound(4.0, |t, d| of(t, d)), [0.035; 2], |_| {}).1
        };
        assert_eq!(row(&|t, d| if t < 0.4 { 0.0 } else { drop((t - 0.4) % 0.7, d) }), 6);
        assert!(row(&|t, d| hiss(d) * (0.2 + 0.8 * dies(t % 0.06, 6.0))) <= 16);
    }

    /// A clap in a stream with speech, which bypasses the effects: 32 dB in both hands, ahead of the sound. The words
    /// around it, some of them after a pause, generate nothing.
    #[test]
    fn a_clap_during_speech_is_felt_and_words_are_not() {
        let _one = super::super::tests::one();
        let talk = |claps: f32| {
            move |t: f32, d: &mut u32| {
                let words: f32 = [0.4, 1.0, 1.35, 2.6, 2.95, 3.7].iter().map(|at| word(t, *at, 0.22, d)).sum();
                // Consonants after a pause and at the end of a word.
                let hard: f32 = [0.98, 1.72, 3.68].iter().filter(|at| t >= **at).map(|at| 0.05 * hiss(d) * (-(t - at) / 0.004).exp()).sum();
                words + hard + if t < 2.1 { 0.0 } else { claps * THINGS[4].1(t - 2.1, d) }
            }
        };
        let run = |claps: f32, side: f32| {
            let of = talk(claps);
            let mut dice = 7u32;
            let wave: Vec<f32> = (0..(4.5 * RATE) as usize).map(|i| of(i as f32 / RATE, &mut dice).clamp(-1.0, 1.0)).collect();
            // The same signal as part of the mix, as the title's mixer adds it to the effects.
            let mut dice = 7u32;
            let heard: Vec<[f32; 2]> = (0..(4.6 * HERE) as usize).map(|i| [PAST * 1.5 * of(i as f32 / HERE, &mut dice); 2]).collect();
            let (mut player, mut wave) = (None, Some(wave));
            let is = hands(&heard, 1.0, |_| {
                player.get_or_insert_with(|| Player::one(9, What::Bank(7674), wave.take().unwrap())).talks([1.5, 1.5 * side]);
                ahead::frame([1, 0, 3], false);
            });
            ahead::frame([0, 0, 0], false);
            is
        };
        assert_eq!(run(0.0, 1.0).1, 0);
        for (loud, over) in [(0.14, 31.0..33.0), (0.18, 31.5..33.5), (0.26, 33.0..35.5)] {
            let (all, made) = run(loud, 1.0);
            let (best, first, long) = click(&all);
            assert!(made == 1 && over.contains(&best) && (2050.0..2078.0).contains(&first) && long <= 25.0, "{loud}: {made} contacts, {best} dB from {first} ms on for {long}");
            assert!((top(&all, 0) / top(&all, 1) - 1.0).abs() < 0.01);
        }
        // A clap that is quiet beside the words is omitted.
        assert_eq!(run(0.09, 1.0).1, 0);
    }

    /// A bottle is 1.2 dB stronger than another object with the same sound, and a sound on the right is rendered on the
    /// right.
    #[test]
    fn a_bottle_is_a_little_more_and_each_side_has_its_own() {
        let _one = super::super::tests::one();
        let wave = || super::super::things::tests::sound(0.9, |t, d| if t < 0.5 { 0.0 } else { THINGS[3].1(t - 0.5, d) });
        let [bottle, other] = [1445, 5000].map(|bank| click(&alone(bank, wave(), [0.15; 2], |_| {}).0).0);
        assert!((0.9..1.5).contains(&(bottle - other)), "{bottle} {other}");
        // Panned as by the title: equal in the first two channels, only in the second one, only in the first one.
        let felt = |first: f32, second: f32| {
            let mut gains = [0.0; 16];
            (gains[0], gains[1]) = (first, second);
            let all = alone(1445, wave(), both(16, &gains), |_| {}).0;
            [0, 1].map(|side| top(&all, side))
        };
        let [middle, right, left] = [felt(0.1, 0.1), felt(0.0, 0.15), felt(0.15, 0.0)];
        assert!((middle[0] / middle[1] - 1.0).abs() < 0.01 && right[1] > 4.0 * right[0] && left[0] > 4.0 * left[1], "{middle:?} {right:?} {left:?}");
    }

    /// A palm on a door is as strong as a bottle that is put down, although the bottle is louder. A slammed door is
    /// stronger than both, and still one contact.
    #[test]
    fn a_door_is_more_than_a_bottle() {
        let _one = super::super::tests::one();
        let of = |bank: u32, thing: usize, loud: f32| {
            let wave = super::super::things::tests::sound(0.9, |t, d| if t < 0.5 { 0.0 } else { THINGS[thing].1(t - 0.5, d) });
            click(&alone(bank, wave, [loud; 2], |_| {}).0)
        };
        let (bottle, door, slams) = (of(1445, 3, 0.178), of(448, 0, 0.133), of(448, 0, 1.6));
        assert!(door.0 > bottle.0 - 0.3 && (29.0..33.0).contains(&door.0), "{door:?} {bottle:?}");
        assert!((35.0..39.0).contains(&slams.0) && slams.2 < 50.0, "{slams:?}");
    }

    /// In exclusive mode the output latency is not above that of the sound: the click is delayed instead of preceding
    /// it.
    #[test]
    fn click_coincides_with_its_sound_at_low_latency() {
        let _one = super::super::tests::one();
        let latency = super::super::latency::reset;
        assert_eq!([72.0, 60.0, 22.5, 15.0].map(|ms| { latency(ms); sooner() }), [2496, 1920, 120, 0]);
        let wave = super::super::things::tests::sound(0.9, |t, d| if t < 0.5 { 0.02 * hiss(d) } else { (THINGS[0].1)(t - 0.5, d) });
        let (all, made) = alone(1445, wave, [0.07, 0.03], |_| latency(22.5));
        let felt = levels(&all.iter().map(|x| x[0]).collect::<Vec<_>>(), 3);
        let first = felt.iter().position(|x| *x > 10.0).unwrap() as f32 - 500.0 - BEGINS as f32 / 48.0;
        assert!(made == 1 && (-8.0..12.0).contains(&first), "{made}: {first} ms");
        latency(60.0);
    }

    /// A quiet large event during speech can be the reverberation of the speech, and is omitted.
    #[test]
    fn a_quiet_event_during_speech_is_not_felt() {
        let _one = super::super::tests::one();
        let made = |loud: f32, talk: f32, until: f32| {
            let of = sound(1.5, |t, d| street(d) + blow(t, 1.0, loud, d));
            let talks = |at: u64| TALK[(super::super::RING.got() / FRAME as u64) as usize % TALK.len()].store(if (at as f32) < until * RATE { talk } else { 0.0f32 }.to_bits(), Relaxed);
            hands(&of, 1.0, talks).1
        };
        assert_eq!([made(0.32, 1.2, 9.0), made(0.8, 1.2, 9.0), made(0.32, 1.2, 0.7), made(0.32, 0.0, 9.0)], [0, 1, 1, 1]);
        TALK.iter().for_each(|t| t.store(0, Relaxed));
    }

    #[test]
    fn what_hardly_stands_out_is_felt_less() {
        let _one = super::super::tests::one();
        let among = |noise: f32| {
            let of = sound(3.0, |t, d| noise * hiss(d) + blow(t, 2.0, 0.35, d));
            let all = hands(&of, 1.0, |_| {}).0;
            top(&all[(1.9 * RATE) as usize..], 0)
        };
        let [quiet, busy, loud] = [0.002, 0.12, 0.4].map(among);
        assert!(quiet > 0.2 && (0.2..0.8).contains(&(busy / quiet)) && loud < 0.045, "{quiet} {busy} {loud}");
    }

    /// A small event that repeats twice a second for eight seconds is attenuated after some repetitions. Blows are not.
    #[test]
    fn what_comes_again_and_again_wears_off_and_blows_do_not() {
        let _one = super::super::tests::one();
        let each = |all: &[[f32; 2]]| (0..16).map(|n| { let at = (0.45 + 0.5 * n as f32) * RATE; top(&all[at as usize..at as usize + 9600], 0) }).collect::<Vec<f32>>();
        let wave = super::super::things::tests::sound(8.5, |t, d| if t < 0.5 { 0.0 } else { THINGS[1].1((t - 0.5) % 0.5, d) });
        let ticks = alone(1445, wave, [0.09; 2], |_| {});
        let blows = hands(&sound(8.6, |t, d| street(d) + if (0.5..8.4).contains(&t) { blow(t % 0.5, 0.001, 0.6, d) } else { 0.0 }), 1.0, |_| {});
        let (ticks, blows) = (each(&ticks.0), each(&blows.0));
        let later = ticks[8..].iter().sum::<f32>() / 8.0;
        assert!(ticks[..6].iter().all(|t| *t > 0.8 * ticks[0]) && later < 0.85 * ticks[0] && (0.3..0.7).contains(&(ticks[15] / ticks[0])), "{ticks:?}");
        assert!(blows.iter().all(|b| *b > 0.6 * blows[0]), "{blows:?}");
    }

    #[test]
    fn what_the_title_has_for_the_hands_itself_is_not_made_twice() {
        let _one = super::super::tests::one();
        let of = sound(1.5, |t, d| street(d) + blow(t, 1.0, 0.45, d));
        let own = |second: f32, kind: Kind| move |at: u64| {
            if (at..at + 256).contains(&((second * RATE) as u64)) {
                super::super::heard::plays(77, What::Bank(436), at as u32, [0.1; 2], super::super::RING.got(), || (kind, 200.0));
            }
        };
        // A sound of an unknown kind is played at too low a level to replace the contact.
        let of = |second: f32, kind: Kind| hands(&of, 1.0, own(second, kind)).1;
        assert_eq!([of(1.0, Kind::Fights), of(1.02, Kind::Fights), of(0.8, Kind::Fights), of(1.0, Kind::Other)], [0, 0, 1, 1]);
    }

    /// The sound of the player's own step is not a contact. A bottle that is
    /// put down at the same time is one.
    #[test]
    fn the_players_own_step_is_not_felt() {
        let _one = super::super::tests::one();
        // The step is reported 60 ms in advance.
        let made = |bank: u32, loud: f32, foot: f32| {
            let wave = super::super::things::tests::sound(0.9, |t, d| if t < 0.5 { 0.0 } else { THINGS[1].1(t - 0.5, d) });
            let told = BEGINS + ((foot - 0.06) * RATE) as u64;
            let made = alone(bank, wave, [loud; 2], |at| if (at..at + 256).contains(&told) { steps(0.06) }).1;
            STEPS.iter().for_each(|s| s.store(0, Relaxed));
            made
        };
        assert_eq!([made(1571, 0.15, 0.49), made(1571, 0.15, 0.2), made(1571, 0.6, 0.49), made(1445, 0.15, 0.49)], [0, 1, 1, 1]);
    }

    #[test]
    fn a_row_of_them_is_no_rattle() {
        let _one = super::super::tests::one();
        // 20 events per second for two seconds, at varying levels.
        let of = sound(3.0, |t, d| street(d) + if (0.5..2.5).contains(&t) { blow(t % 0.05, 0.001, 0.4 + 0.1 * tone(3.1, t), d) } else { 0.0 });
        let made = hands(&of, 1.0, |_| {}).1;
        assert!((1..=16).contains(&made), "{made}");
    }

    #[test]
    fn what_goes_on_is_not_felt() {
        let _one = super::super::tests::one();
        let engine = sound(5.0, |t, d| street(d) + 0.2 * (tone(52.0, t) + 0.5 * tone(104.0, t)) * (t / 0.5).min(1.0));
        let (all, made) = hands(&engine, 1.0, |_| {});
        assert!(made == 0 && top(&all, 0) == 0.0, "{made} {}", top(&all, 0));
    }

    fn feel(name: &str) {
        crate::settings::read_for_tests(&format!("haptics_feel = {name}\r\n"));
    }

    /// For the tests of other modules: while this exists, a cutscene is playing and its haptics are active.
    pub(crate) struct Felt(#[allow(dead_code)] Vec<u8>);
    pub(crate) fn a_felt_one() -> Felt {
        let mut image = vec![0u8; 0xB07_0000];
        image[SCENE] = 1;
        BASE.store(image.as_ptr() as usize, Relaxed);
        feel("clear");
        assert!(felt());
        Felt(image)
    }
    impl Drop for Felt {
        fn drop(&mut self) {
            crate::settings::to_default(crate::settings::HAPTICS_FEEL);
            BASE.store(0, Relaxed);
        }
    }

    /// Simulated groups of the title: the output group (0), an unrelated one (1), and the effects (2).
    #[test]
    fn only_the_effects_are_heard_left_and_right() {
        let _one = super::super::tests::one();
        let mut image = vec![0u8; 0xB07_0000];
        image[EFFECTS] = 2;
        BASE.store(image.as_ptr() as usize, Relaxed);
        let mut groups = vec![0u8; 3 * GROUP];
        let channels: Vec<[[f32; FRAME]; 16]> = (0..3).map(|g| std::array::from_fn(|c| [if g == 2 { (c + 1) as f32 } else { 50.0 }; FRAME])).collect();
        for g in 0..3 {
            let at = g * GROUP;
            groups[at + CHANNELS..][..4].copy_from_slice(&16u32.to_le_bytes());
            groups[at + APART..][..4].copy_from_slice(&1u32.to_le_bytes());
            (0..16).for_each(|c| groups[at + WHERE + c * 8..][..8].copy_from_slice(&(channels[g][c].as_ptr() as usize).to_le_bytes()));
        }
        let mut mixer = [0u8; 0x20];
        mixer[0x14] = 3;
        mixer[0x18..].copy_from_slice(&(groups.as_ptr() as usize).to_le_bytes());
        let (mixer, everything) = (mixer.as_ptr() as usize, groups.as_ptr() as usize);
        let now = |at: u64| HEARD[(at / 4) as usize % KEEPS + 9].each_ref().map(|x| f32::from_bits(x.load(Relaxed)));
        let at = 256 * 4_000_000u64;
        // SAFETY: the image and the groups above.
        unsafe {
            frame(mixer, at);
            assert_eq!((UP_TO.load(Relaxed) == at / 4 + 64, LAST.load(Relaxed)), (false, 0), "no scene");
            image[SCENE] = 1;
            if !measure::ON {
                // With another feel nothing is analysed.
                feel("raw");
                frame(mixer, at);
                assert_eq!((LAST.load(Relaxed), felt()), (0, false));
            }
            feel("clear");
            assert!(felt());
            frame(mixer, at);
            let sum = |side: usize| SIDES.iter().enumerate().map(|(i, s)| (i + 1) as f32 * s[side]).sum::<f32>();
            assert_eq!((UP_TO.load(Relaxed), FROM.load(Relaxed), LAST.load(Relaxed)), (at / 4 + 64, at / 4, everything));
            assert!([0, 1].iter().all(|&i| (now(at)[i] - sum(i)).abs() < 1e-3) && sum(1) > sum(0), "{:?}", now(at));
            // A sound that bypasses the effects is added to them, on its side. One that is part of the effects is not
            // added again.
            let (samples, mut gains) = ([0.5f32; FRAME], [0.0f32; 16]);
            gains[1] = 4.0;
            gives(|| false, 16, samples.as_ptr().cast(), everything, &gains);
            gives(|| false, 16, samples.as_ptr().cast(), everything + 2 * GROUP, &gains);
            frame(mixer, at + 256);
            assert!((now(at + 256)[0] - sum(0) - PAST).abs() < 1e-3 && (now(at + 256)[1] - sum(1) - 2.0 * PAST).abs() < 1e-3);
            frame(mixer, at + 512);
            assert!((now(at + 512)[1] - sum(1)).abs() < 1e-3 && FROM.load(Relaxed) == at / 4, "once, and without a gap");
            // An unknown number of channels: silence.
            groups[2 * GROUP + CHANNELS] = 8;
            frame(mixer, at + 768);
            assert_eq!(now(at + 768), [0.0; 2]);
            image[SCENE] = 0;
            frame(mixer, at + 1024);
            assert_eq!((LAST.load(Relaxed), UP_TO.load(Relaxed), felt()), (0, at / 4 + 256, false));
        }
        crate::settings::to_default(crate::settings::HAPTICS_FEEL);
        BASE.store(0, Relaxed);
    }
}
