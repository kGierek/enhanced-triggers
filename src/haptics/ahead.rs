//! Analysis of the title's sounds before they are mixed. The title decodes each wave about 100 ms further than it has
//! mixed it, into a ring buffer per sound. In shared mode the output latency of the haptics (latency.rs) is higher than
//! that of the title's sound: reading ahead compensates for this, and allows a contact to be classified before it is
//! audible.
//!
//! The analysis runs on the title's mixer thread, when a voice is mixed into the group of the effects (kinds.rs), as
//! only then the title keeps the data valid. For each new window of 1.33 ms it stores only the peak and the pitch. A
//! sound without such a buffer, for example one that is composed of pieces, is analysed as it is mixed. The results of
//! a frame become available at its end (things.rs reads them).
//!
//! The music of a cutscene has a group of its own. The new samples of its voices are summed, each at the time at which
//! it is mixed (drums.rs reads the sum). Outside of cutscenes the same applies to the streams of loudspeakers
//! (clubs.rs). While nothing is analysed, the cost is the comparison of a few numbers.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering::*, fence};

use super::heard::What;
use super::{BASE, FRAME, RING, debris, fittings, hub, items, kitchen, pried, rack, reload, rod, shop, things, ticks, waves};

/// Number of samples of a wave in one window: 1.33 ms; and maximum number of windows that are reported together.
pub(super) const LOOK: usize = 64;
pub(super) const EACH: usize = 8;

/// One window of a sound.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) struct Look {
    /// Its peak in the samples of the wave.
    pub(super) top: f32,
    /// Its pitch (Hz), from the ratio of the slope to the level (heard.rs, `height`).
    pub(super) hz: f32,
}

impl Look {
    /// `far`: sum of the differences between adjacent samples; `large`: sum of the levels of all samples.
    fn new(top: f32, large: f32, far: f32) -> Self {
        let hz = if large > 1e-6 && far.is_finite() { 48_000.0 / std::f32::consts::TAU * far / large } else { 0.0 };
        Self { top: if top.is_finite() { top } else { 0.0 }, hz }
    }

    fn floats(x: &[f32]) -> Self {
        let far = x.windows(2).map(|w| (w[1] - w[0]).abs()).sum();
        Self::new(x.iter().fold(0.0, |top, x| x.abs().max(top)), x.iter().map(|x| x.abs()).sum(), far)
    }

    /// From samples of 16 bits with `channels` interleaved channels.
    fn whole(x: &[i16], channels: usize) -> Self {
        let far: i32 = x.iter().zip(&x[channels..]).map(|(a, b)| (i32::from(*b) - i32::from(*a)).abs()).sum();
        let large: i32 = x.iter().map(|x| i32::from(*x).abs()).sum();
        let (low, high) = x.iter().fold((0i16, 0i16), |(low, high), x| (low.min(*x), high.max(*x)));
        let top = i32::from(high).max(-i32::from(low));
        Self::new(top as f32 / 32768.0, large as f32 / 32768.0, far as f32 / 32768.0)
    }

    fn pack(self) -> u32 {
        self.top.to_bits() & 0xFFFF_0000 | self.hz.min(65_535.0) as u32
    }

    fn unpack(is: u32) -> Self {
        Self { top: f32::from_bits(is & 0xFFFF_0000), hz: (is & 0xFFFF) as f32 }
    }
}

/// Consecutive windows of one sound.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Told {
    pub(super) what: What,
    pub(super) wave: u16,
    /// Its source, and the number of this sound among those of the source.
    pub(super) id: u16,
    pub(super) run: u16,
    /// Time of the sound's first sample (0: it began before the analysis) and of the first of these windows (frames of
    /// the ring), and the length of a window (frames of the ring).
    pub(super) began: u64,
    pub(super) at: u64,
    pub(super) step: f32,
    pub(super) looks: [Look; EACH],
    pub(super) n: usize,
}

const WORDS: usize = 4 + EACH / 2;

impl Told {
    fn pack(&self) -> [u64; WORDS] {
        let mut to = [0; WORDS];
        to[0] = self.what.number() | u64::from(self.run) << 48;
        to[1] = u64::from(self.id) | u64::from(self.wave) << 16 | u64::from(self.step.to_bits()) << 32;
        to[2] = self.at & (1 << 56) - 1 | (self.n as u64) << 56;
        to[3] = self.began;
        for (to, two) in to[4..].iter_mut().zip(self.looks.as_chunks::<2>().0) {
            *to = u64::from(two[0].pack()) | u64::from(two[1].pack()) << 32;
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
            n: (is[2] >> 56) as usize,
            began: is[3],
            looks: std::array::from_fn(|i| Look::unpack((is[4 + i / 2] >> (32 * (i % 2))) as u32)),
        }
    }
}

/// Number of entries that are kept: a fifth of a second of a crowded scene.
const MOST: usize = 4096;
/// One entry. `n`: its number, from 1 on; 0 while it is written.
struct Kept {
    n: AtomicU64,
    is: [AtomicU64; WORDS],
}
static KEPT: [Kept; MOST] = [const { Kept { n: AtomicU64::new(0), is: [const { AtomicU64::new(0) }; WORDS] } }; MOST];
/// Number of entries written on the mixer's thread, and the number of those that are available, up to the end of the
/// last frame.
static NEXT: AtomicU64 = AtomicU64::new(0);
static ALL: AtomicU64 = AtomicU64::new(0);

/// Reads the entries in order, starting with those after its creation. If it is too late, it misses the oldest ones.
pub(super) struct Reader {
    next: u64,
}

impl Reader {
    pub(super) fn new() -> Self {
        Self { next: ALL.load(Acquire) }
    }
}

impl Iterator for Reader {
    type Item = Told;

    fn next(&mut self) -> Option<Told> {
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
                return Some(Told::unpack(is));
            }
        }
    }
}

/// What a source of the title plays, as of the last frame in which it was mixed. Written only on the mixer's thread.
struct Source {
    what: AtomicU64,
    wave: AtomicU32,
    /// Number of that frame, from 1 on; and the number of the sound among those of the source.
    last: AtomicU64,
    run: AtomicU16,
    /// Whether the sound is analysed, and the time of its first sample (frames of the ring).
    wanted: AtomicBool,
    began: AtomicU64,
    /// Number of its samples that have been played, and of those that have been analysed.
    played: AtomicU32,
    known: AtomicU32,
    /// Its level left and right.
    gains: [AtomicU32; 2],
    /// The last frame in which the title also gave it to the pad, counted as `last`.
    pad: AtomicU64,
    /// Whether it is mixed directly into the output group: a stream of a cutscene, with speech in it.
    stream: AtomicBool,
}
/// The numbers of the title's sources are below 1000.
pub(super) const SOURCES: usize = 1024;
/// Numbers for the tracks of a sound that the title gives to the controller only, one for each hand, the left one first ([`track`]).
pub(super) const TRACKS: usize = SOURCES - 2;
static SOURCES_ARE: [Source; SOURCES] = [const {
    Source {
        what: AtomicU64::new(0), wave: AtomicU32::new(0), last: AtomicU64::new(0), run: AtomicU16::new(0), wanted: AtomicBool::new(false), began: AtomicU64::new(0),
        played: AtomicU32::new(0), known: AtomicU32::new(0), gains: [const { AtomicU32::new(0) }; 2], pad: AtomicU64::new(0), stream: AtomicBool::new(false),
    }
}; SOURCES];

/// Current level of a sound left and right. None: it ended before `at` (frames of the ring), or was stopped.
pub(super) fn gains(id: u16, run: u16, at: u64) -> Option<[f32; 2]> {
    let of = SOURCES_ARE.get(usize::from(id))?;
    let gains = of.gains.each_ref().map(|g| f32::from_bits(g.load(Relaxed)));
    let last = of.last.load(Relaxed);
    let heard = last * FRAME as u64 > at || last + 2 > RING.got() / FRAME as u64;
    (heard && of.run.load(Relaxed) == run).then_some(gains)
}

/// Called by kinds.rs on the mixer's thread: the title gives this source to the pad in the current frame.
#[inline]
pub(super) fn on_pad(id: u16) {
    if GROUPS[0].load(Relaxed) != 0 && let Some(of) = SOURCES_ARE.get(usize::from(id)) {
        of.pad.store(RING.got() / FRAME as u64 + 1, Relaxed);
    }
}

/// Whether the title has also given that sound to the pad. It does so only for sounds that the player causes.
pub(super) fn is_players(id: u16, run: u16) -> bool {
    SOURCES_ARE.get(usize::from(id)).is_some_and(|of| {
        let (pad, began) = (of.pad.load(Relaxed), of.began.load(Relaxed));
        of.run.load(Relaxed) == run && pad != 0 && pad > began / FRAME as u64
    })
}

/// Whether that sound is mixed directly into the output group, past the effects.
pub(super) fn is_stream(id: u16, run: u16) -> bool {
    SOURCES_ARE.get(usize::from(id)).is_some_and(|of| of.stream.load(Relaxed) && of.run.load(Relaxed) == run)
}

/// Addresses of the groups whose voices are analysed (0: none): the effects, the music, and the output group for the
/// streams that bypass the effects. `FIRST`: the first frame of the analysis. For a sound that is already playing then,
/// the start is not known.
static GROUPS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
/// Further groups of the music (0: none).
static ALSO: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
const MUSICS: usize = 1;
const STREAMS: usize = 2;
static FIRST: AtomicU64 = AtomicU64::new(0);
/// Which sounds are analysed: those of the items that the player uses (items.rs), of purchases in the workshop (shop.rs)
/// and of a vehicle's impacts (debris.rs), or those of a cutscene (things.rs).
static IN_PLAY: AtomicBool = AtomicBool::new(false);

/// Called at the end of the mixer's frame, on its thread, before the ring counts the frame: makes its results
/// available, and sets the groups for the next one (in the order of [`GROUPS`]). `in_play`: the sounds of items.rs and
/// shop.rs instead of those of a cutscene.
pub(super) fn frame(groups: [usize; 3], in_play: bool) {
    ALL.store(NEXT.load(Relaxed), Release);
    waves::frame();
    // After a change of the selection one frame is skipped, so that each sound is selected anew.
    let groups = if IN_PLAY.swap(in_play, Relaxed) == in_play { groups } else { [0; 3] };
    let was = groups.iter().zip(&GROUPS).fold(0, |was, (is, group)| was | group.swap(*is, Relaxed));
    if was == 0 {
        FIRST.store(RING.got() / FRAME as u64 + 2, Relaxed);
    }
    if groups[MUSICS] != 0 {
        clears();
    }
}

/// Called before [`frame`], by clubs.rs: further groups of the music in the next frame.
pub(super) fn also(groups: [usize; 2]) {
    ALSO.iter().zip(groups).for_each(|(to, group)| to.store(group, Relaxed));
}

// ---- The music, before it is mixed -----------------------------------------

/// Number of its samples that are averaged into one: 12 kHz.
pub(super) const FOURTH: u64 = 4;
/// Number of the resulting samples that are kept: a sixth of a second; and how far ahead of the mixer they can be
/// (frames of the ring).
const HELD: usize = 2048;
const PLACE: u64 = 6144;
/// How far ahead of the mixer the sum is complete (frames of the ring): all voices are decoded this far.
const WHOLE: u64 = 3600;
static MUSIC: [AtomicU32; HELD] = [const { AtomicU32::new(0) }; HELD];
/// End of the range that is ready for new samples (12 kHz).
static UNTIL: AtomicU64 = AtomicU64::new(0);

/// Called at the end of the mixer's frame: clears the range for another frame.
fn clears() {
    let now = (RING.got() + FRAME as u64) / FOURTH;
    let until = now + PLACE / FOURTH;
    let from = UNTIL.load(Relaxed);
    // Nothing was stored in the meantime: clears the whole range.
    let from = if from < now || from > until { now } else { from };
    (from..until).for_each(|i| MUSIC[i as usize % HELD].store(0, Relaxed));
    UNTIL.store(until, Release);
}

/// Called on the sound thread: passes on the complete samples of the music from `next` on, in order. Returns true if
/// samples before the first one are missing, so that the reader has to start anew.
pub(super) fn music(next: &mut u64, mut each: impl FnMut(f32)) -> bool {
    let place = UNTIL.load(Acquire);
    let until = (RING.got() + WHOLE) / FOURTH;
    if place < until {
        // No music is analysed.
        return true;
    }
    let anew = *next > until || until - *next > HELD as u64 - PLACE / FOURTH;
    if anew {
        *next = until;
    }
    while *next < until {
        each(f32::from_bits(MUSIC[*next as usize % HELD].load(Relaxed)));
        *next += 1;
    }
    anew
}

/// For the log: number of frames of all voices of the music with and without a ring buffer.
static SUNG: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

pub(super) fn sung() -> [u32; 2] {
    SUNG.each_ref().map(|n| n.swap(0, Relaxed))
}

/// Adds the new samples of a voice of the music.
///
/// # Safety
/// As for [`gives`].
unsafe fn sums(of: &Source, plays: &Plays) {
    // SAFETY: by contract.
    let new = unsafe { new(of, plays, true) };
    SUNG[usize::from(new.is_none())].fetch_add(1, Relaxed);
    let Some(new) = new else { return };
    let (channels, now, place) = (new.ring.channels, RING.got() + FRAME as u64, UNTIL.load(Relaxed));
    let gain = of.gains.each_ref().map(|g| f32::from_bits(g.load(Relaxed)));
    let gain = gain[0].max(gain[1]) / (32768.0 * (FOURTH * channels as u64) as f32);
    for n in 0..new.looks {
        let mut x = [0; 2 * LOOK];
        for (i, some) in new.look(n, &mut x).chunks_exact(FOURTH as usize * channels).enumerate() {
            let at = new.at + (n * LOOK + i * FOURTH as usize) as f64 / f64::from(new.faster);
            let to = at.max(0.0) as u64 / FOURTH;
            if at >= now as f64 && to < place {
                let (to, sum) = (&MUSIC[to as usize % HELD], some.iter().map(|x| i32::from(*x)).sum::<i32>());
                to.store((f32::from_bits(to.load(Relaxed)) + gain * sum as f32).to_bits(), Relaxed);
            }
        }
    }
}

// ---- The voices ------------------------------------------------------------

/// Sounds below this level at full scale are not analysed.
const FAINT: f32 = 0.012;

/// What a voice plays: number and address of its source, the sound, and the number of the wave in its bank.
pub(super) struct Plays {
    pub(super) id: u16,
    pub(super) at: usize,
    pub(super) what: What,
    pub(super) wave: u32,
}

/// Called by kinds.rs on the mixer's thread, for each voice in each of its groups. `gains`: its level left and right.
///
/// # Safety
/// The arguments are those of the title, and `plays` describes this voice.
#[inline]
pub(super) unsafe fn gives(plays: impl FnOnce() -> Option<Plays>, samples: *const c_void, group: usize, gains: impl FnOnce() -> [f32; 2]) {
    if group == 0 {
        return;
    }
    let is = |g: &AtomicUsize| g.load(Relaxed) == group;
    let Some(which) = GROUPS.iter().position(is).or_else(|| ALSO.iter().any(is).then_some(MUSICS)) else { return };
    let Some(plays) = plays() else { return };
    let Some(of) = is_in(&plays, gains(), which) else { return };
    // SAFETY: by contract.
    unsafe { if which == MUSICS { sums(of, &plays) } else { looks(of, &plays, samples) } };
}

/// Called by kinds.rs on the mixer's thread for a voice in the group for the controller, if its samples are needed (wires.rs). The sound
/// has a voice for each hand there, with a gain in this hand only. Each is analysed as a sound of its own, as it is mixed.
///
/// # Safety
/// As for [`gives`].
pub(super) unsafe fn track(plays: Plays, samples: &[f32; FRAME], gains: [f32; 2]) {
    if GROUPS[0].load(Relaxed) == 0 {
        return;
    }
    let plays = Plays { id: (TRACKS + usize::from(gains[1] > gains[0])) as u16, ..plays };
    if let Some(of) = is_in(&plays, gains, 0) {
        // SAFETY: by contract.
        unsafe { looks(of, &plays, std::ptr::from_ref(samples).cast()) }
    }
}

/// Registers a voice that is mixed in this frame. Returns its source if it is to be analysed: once per frame, although
/// there can be a voice for each of its channels.
fn is_in(plays: &Plays, gains: [f32; 2], which: usize) -> Option<&'static Source> {
    let of = SOURCES_ARE.get(usize::from(plays.id))?;
    let at = RING.got();
    let frame = at / FRAME as u64 + 1;
    let last = of.last.swap(frame, Relaxed);
    if last == frame {
        // Another channel of the sound, for the other side.
        for (to, g) in of.gains.iter().zip(gains) {
            to.store(f32::from_bits(to.load(Relaxed)).max(g).to_bits(), Relaxed);
        }
        return None;
    }
    of.gains.iter().zip(gains).for_each(|(to, g)| to.store(g.to_bits(), Relaxed));
    let what = plays.what.number();
    if last + 1 != frame || of.what.load(Relaxed) != what || of.wave.load(Relaxed) != plays.wave {
        of.what.store(what, Relaxed);
        of.wave.store(plays.wave, Relaxed);
        of.run.store(of.run.load(Relaxed).wrapping_add(1), Relaxed);
        of.began.store(if frame == FIRST.load(Relaxed) { 0 } else { at }, Relaxed);
        let wanted = match which {
            MUSICS => true,
            STREAMS => things::is_talk(plays.what),
            _ if IN_PLAY.load(Relaxed) => {
                debris::listens() && debris::sort(plays.what) || waves::wants(plays.what) || rod::wants(plays.what) || hub::wants(plays.what) || ticks::wants(plays.what) || reload::wants(plays.what) || rack::wants(plays.what) || kitchen::wants(plays.what) || items::sort(plays.what).or_else(|| shop::sort(plays.what)).or_else(|| pried::sort(plays.what)).or_else(|| fittings::sort(plays.what)).is_some()
            }
            _ => things::sort(plays.what).is_some(),
        };
        of.stream.store(which == STREAMS, Relaxed);
        of.wanted.store(wanted, Relaxed);
        of.played.store(0, Relaxed);
        of.known.store(0, Relaxed);
    }
    of.wanted.load(Relaxed).then_some(of)
}

/// Offsets in a source (build 1.0.2.1): number of samples played (over all channels), pointer to its decoder, number of
/// channels, factors for the speed, and sampling rate.
const PLAYED: usize = 0xAC;
const DECODER: usize = 0x60;
const CHANNELS: usize = 0x78;
const FASTER: [usize; 2] = [0xB4, 0xB8];
const ITS_RATE: usize = 0xBC;
/// Type of the source (0: a wave), and the byte with the flag for a decoder.
const KIND: usize = 0x36;
const THROUGH: usize = 0x117;
/// Offset of the decoder's function table in the title's image, which identifies the only known type of decoder, and
/// the code of that type. Offsets in the decoder: number of channels, and the ring buffer with its size, the number of
/// its parts (1) and the pointer to the part.
const TABLE: usize = 0x65F_4730;
const CODE: (usize, u32) = (8, 0xB);
const ITS_CHANNELS: usize = 0xE0;
const HOLDS: usize = 0x100;
const SIZE: usize = 0xC;
const PARTS: usize = 0x34;
const PART: usize = 0x38;
/// Maximum size of a ring buffer (bytes): a third of a second with two channels.
const LARGEST: usize = 1 << 16;
/// If no more samples than this have been played, the sound has just begun, and its first samples are still in the
/// buffer.
const YOUNG: u32 = 1024;

/// Decoded part of a sound: `ready` samples from the next one on.
#[derive(Clone, Copy)]
struct Ring {
    holds: *const i16,
    /// All numbers are samples of one channel.
    size: usize,
    next: usize,
    ready: usize,
    channels: usize,
    played: u32,
}

/// # Safety
/// `source` is one that the title has just played, on the mixer's thread.
unsafe fn ring(source: usize) -> Option<Ring> {
    // SAFETY: by contract; each pointer is checked before it is followed.
    unsafe {
        let channels = usize::from(((source + CHANNELS) as *const u16).read());
        let decoder = ((source + DECODER) as *const usize).read();
        let known = ((source + KIND) as *const u8).read() == 0 && ((source + THROUGH) as *const u8).read() & 2 != 0 && matches!(channels, 1 | 2);
        if !known || decoder == 0 || decoder % 8 != 0 || (decoder as *const usize).read() != BASE.load(Relaxed) + TABLE {
            return None;
        }
        let number = |at: usize| ((decoder + at) as *const u32).read();
        if number(CODE.0) != CODE.1 || number(ITS_CHANNELS) as usize != channels || number(HOLDS + PARTS) != 1 {
            return None;
        }
        let (holds, size) = (((decoder + HOLDS) as *const usize).read(), number(HOLDS + SIZE) as usize);
        let part = ((decoder + HOLDS + PART) as *const *const [u32; 4]).read();
        if holds == 0 || part.is_null() || size == 0 || size > LARGEST || size % (2 * channels) != 0 {
            return None;
        }
        let [next, _, ready, _] = part.read();
        let each = 2 * channels;
        let (next, ready) = (next as usize % size / each, (ready as usize).min(size) / each);
        Some(Ring { holds: holds as *const i16, size: size / each, next, ready, channels, played: ((source + PLAYED) as *const u32).read() / channels as u32 })
    }
}

/// Speed of a sound relative to that of its wave, according to its source. It is used in the first frame, when it
/// cannot be measured yet.
///
/// # Safety
/// As for [`ring`].
unsafe fn faster(source: usize) -> f32 {
    // SAFETY: by contract.
    let (by, rate) = unsafe { (FASTER.map(|at| ((source + at) as *const f32).read()), ((source + ITS_RATE) as *const u16).read()) };
    let by = by[0] * by[1] * f32::from(rate) / 48_000.0;
    if (0.1..8.0).contains(&by) { by } else { 1.0 }
}

/// New part of a sound: number of windows, their position in the ring buffer, the time of the first one (frames of the
/// ring), and the speed relative to that of the wave.
struct New {
    ring: Ring,
    from: usize,
    looks: usize,
    at: f64,
    faster: f32,
}

impl New {
    /// Samples of window `n`, with interleaved channels.
    fn look<'a>(&self, n: usize, to: &'a mut [i16; 2 * LOOK]) -> &'a [i16] {
        let (Ring { holds, size, channels, .. }, from) = (self.ring, (self.from + n * LOOK) % self.ring.size);
        let first = LOOK.min(size - from);
        // SAFETY: both ranges are inside the buffer, whose size is known, and fit into `to`. The title does not change
        // them during the call.
        unsafe {
            std::ptr::copy_nonoverlapping(holds.add(from * channels), to.as_mut_ptr(), first * channels);
            std::ptr::copy_nonoverlapping(holds, to[first * channels..].as_mut_ptr(), (LOOK - first) * channels);
        }
        &to[..LOOK * channels]
    }
}

/// The part of a sound that has not been analysed yet. None: it has no ring buffer of the known type. If the sound is
/// not `wanted` now, the part is empty and does not count as analysed.
///
/// # Safety
/// As for [`gives`].
unsafe fn new(of: &Source, plays: &Plays, wanted: bool) -> Option<New> {
    // SAFETY: by contract.
    let ring = unsafe { ring(plays.at) }?;
    let was = of.played.swap(ring.played, Relaxed);
    let goes_on = was != 0 && ring.played > was;
    // SAFETY: by contract.
    let faster = if goes_on { (ring.played - was) as f32 / FRAME as f32 } else { unsafe { faster(plays.at) } };
    let mut known = of.known.load(Relaxed);
    if ring.played < was {
        // The sound has returned to its loop point, or the same wave has started again.
        known = if ring.played <= YOUNG { 0 } else { ring.played };
    }
    // Samples that have been played stay in the buffer until they are overwritten. Those that have not been analysed by
    // then are lost.
    let gone = ring.played.saturating_sub(known) as usize;
    if gone + ring.ready > ring.size || known as usize > ring.played as usize + ring.ready + 2 * LOOK {
        known = ring.played;
    }
    let looks = if wanted { (ring.played as usize + ring.ready).saturating_sub(known as usize) / LOOK } else { 0 };
    of.known.store(known + (looks * LOOK) as u32, Relaxed);
    let from = (ring.next + ring.size + known as usize - ring.played as usize) % ring.size;
    // The next sample is the first one after this frame.
    let at = (RING.got() + FRAME as u64) as f64 + (f64::from(known) - f64::from(ring.played)) / f64::from(faster);
    Some(New { ring, from, looks, at, faster })
}

/// For the log: number of sounds with and without such a ring buffer, and the longest time for which a sound was known
/// in advance (ms).
static SEEN: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

pub(super) fn told() -> String {
    let [with, without, ms] = SEEN.each_ref().map(|n| n.swap(0, Relaxed));
    format!("of its sounds {with} were known up to {ms} ms before they were mixed, {without} only then")
}

/// Analyses the new part of a sound and stores the result.
///
/// # Safety
/// As for [`gives`].
unsafe fn looks(of: &Source, plays: &Plays, samples: *const c_void) {
    let gains = of.gains.each_ref().map(|g| f32::from_bits(g.load(Relaxed)));
    let faint = gains[0].max(gains[1]) < FAINT;
    // SAFETY: by contract.
    let new = unsafe { new(of, plays, !faint) };
    if of.began.load(Relaxed) == RING.got() {
        SEEN[usize::from(new.is_none())].fetch_add(1, Relaxed);
    }
    let kept = waves::wants(plays.what);
    if let Some(new) = new {
        SEEN[2].fetch_max((new.ring.ready as f32 / new.faster / 48.0) as u32, Relaxed);
        if kept {
            keeps(of, plays, &new);
        }
        let mut look = (0..new.looks).map(|n| Look::whole(new.look(n, &mut [0; 2 * LOOK]), new.ring.channels));
        return tells(of, plays, new.at.max(0.0) as u64, LOOK as f32 / new.faster, &mut look);
    }
    // SAFETY: by contract.
    if let Some(samples) = unsafe { samples.cast::<[f32; FRAME]>().as_ref() } && !faint {
        if kept {
            let mut piece = piece(of, plays, waves::FOURTH as f32);
            for (to, four) in piece.x.iter_mut().zip(samples.as_chunks::<{ waves::FOURTH }>().0) {
                *to = (32_767.0 * four.iter().sum::<f32>() / waves::FOURTH as f32) as i16;
            }
            (piece.at, piece.n) = (RING.got(), FRAME / waves::FOURTH);
            waves::tells(&piece);
        }
        tells(of, plays, RING.got(), LOOK as f32, &mut samples.as_chunks::<LOOK>().0.iter().map(|x| Look::floats(x)));
    }
}

/// Samples of a sound for waves.rs, still empty. `step`: interval between two of them (frames of the ring).
fn piece(of: &Source, plays: &Plays, step: f32) -> waves::Piece {
    waves::Piece { what: plays.what, wave: plays.wave as u16, id: plays.id, run: of.run.load(Relaxed), began: of.began.load(Relaxed), at: 0, step, n: 0, x: [0; waves::SAMPLES] }
}

/// Passes on the new samples of a sound to waves.rs, the mean of four each.
fn keeps(of: &Source, plays: &Plays, new: &New) {
    let mut piece = piece(of, plays, waves::FOURTH as f32 / new.faster);
    for n in 0..new.looks {
        if piece.n == 0 {
            piece.at = (new.at + (n * LOOK) as f64 / f64::from(new.faster)).max(0.0) as u64;
        }
        for some in new.look(n, &mut [0; 2 * LOOK]).chunks_exact(waves::FOURTH * new.ring.channels) {
            piece.x[piece.n] = (some.iter().map(|x| i32::from(*x)).sum::<i32>() / some.len() as i32) as i16;
            piece.n += 1;
        }
        if piece.n == waves::SAMPLES || n + 1 == new.looks {
            waves::tells(&piece);
            piece.n = 0;
        }
    }
}

/// Stores these windows. `at`: time of the first one.
fn tells(of: &Source, plays: &Plays, at: u64, step: f32, looks: &mut dyn Iterator<Item = Look>) {
    let (run, began) = (of.run.load(Relaxed), of.began.load(Relaxed));
    let (mut told, mut done) = ([Look::default(); EACH], 0u64);
    loop {
        let mut n = 0;
        while n < EACH && let Some(look) = looks.next() {
            told[n] = look;
            n += 1;
        }
        if n == 0 {
            return;
        }
        let all = Told { what: plays.what, wave: plays.wave as u16, id: plays.id, run, began, at: at + (done as f32 * step) as u64, step, looks: told, n };
        let number = NEXT.load(Relaxed);
        let to = &KEPT[number as usize % MOST];
        to.n.store(0, Relaxed);
        // A reader that sees any part of the new entry also sees that the old one is invalid.
        fence(Release);
        to.is.iter().zip(all.pack()).for_each(|(to, x)| to.store(x, Relaxed));
        to.n.store(number + 1, Release);
        NEXT.store(number + 1, Relaxed);
        done += n as u64;
    }
}

/// For the tests: the source is mixed in this frame, and these windows of it are new. `at`: time of the first one.
#[cfg(test)]
pub(super) fn heard_in_tests(id: u16, what: What, wave: u32, gains: [f32; 2], at: u64, looks: &[Look]) {
    let plays = Plays { id, at: 0, what, wave };
    if let Some(of) = is_in(&plays, gains, 0) {
        tells(of, &plays, at, LOOK as f32, &mut looks.iter().copied());
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Simulates the title's player of one sound: a source, its decoder, and the ring buffer.
    pub(crate) struct Player {
        source: Box<[u64; 0x130 / 8]>,
        decoder: Box<[u64; 0x160 / 8]>,
        part: Box<[u32; 4]>,
        ring: Vec<i16>,
        /// All samples, with interleaved channels; and the number of those that are decoded and played (samples of one
        /// channel).
        wave: Vec<f32>,
        channels: usize,
        decoded: usize,
        played: f64,
        faster: f64,
        id: u16,
        what: What,
        /// The number of the wave in its bank.
        number: u32,
    }

    /// Number of samples in one of the title's packets, for one channel, and the number of packets in the ring buffer.
    const PACKET: usize = 960;
    /// The group for the controller.
    const PAD: usize = 4;
    const PACKETS: usize = 6;

    impl Player {
        pub(crate) fn new(id: u16, what: What, wave: Vec<f32>, channels: usize, faster: f64) -> Self {
            let (mut source, mut decoder) = (Box::new([0u64; 0x130 / 8]), Box::new([0u64; 0x160 / 8]));
            let ring = vec![0i16; PACKET * PACKETS * channels];
            let part = Box::new([0u32; 4]);
            let put = |to: &mut [u64], at: usize, is: &[u8]| {
                // SAFETY: the bytes of these numbers.
                let to = unsafe { std::slice::from_raw_parts_mut(to.as_mut_ptr().cast::<u8>(), to.len() * 8) };
                to[at..at + is.len()].copy_from_slice(is);
            };
            put(&mut decoder[..], 0, &(BASE.load(Relaxed) + TABLE).to_le_bytes());
            put(&mut decoder[..], CODE.0, &CODE.1.to_le_bytes());
            put(&mut decoder[..], ITS_CHANNELS, &(channels as u32).to_le_bytes());
            put(&mut decoder[..], HOLDS, &(ring.as_ptr() as usize).to_le_bytes());
            put(&mut decoder[..], HOLDS + SIZE, &(2 * ring.len() as u32).to_le_bytes());
            put(&mut decoder[..], HOLDS + PARTS, &1u32.to_le_bytes());
            put(&mut decoder[..], HOLDS + PART, &(part.as_ptr() as usize).to_le_bytes());
            put(&mut source[..], DECODER, &(decoder.as_ptr() as usize).to_le_bytes());
            put(&mut source[..], CHANNELS, &(channels as u16).to_le_bytes());
            put(&mut source[..], FASTER[0], &(faster as f32).to_le_bytes());
            put(&mut source[..], FASTER[1], &1.0f32.to_le_bytes());
            put(&mut source[..], ITS_RATE, &48_000u16.to_le_bytes());
            put(&mut source[..], THROUGH, &[2]);
            // A piece has another type of source, and is known only as it is mixed.
            put(&mut source[..], KIND, &[if matches!(what, What::Piece(_)) { 4 } else { 0 }]);
            Self { source, decoder, part, ring, wave, channels, decoded: 0, played: 0.0, faster, id, what, number: 5 << 16 | 9 }
        }

        /// A wave with one channel at normal speed.
        pub(crate) fn one(id: u16, what: What, wave: Vec<f32>) -> Self {
            Self::new(id, what, wave, 1, 1.0)
        }

        /// The same with this number in its bank.
        pub(crate) fn numbered(mut self, wave: u16) -> Self {
            self.number = wave.into();
            self
        }

        /// One frame of the title: decodes up to two packets if there is space, plays a frame of them, and mixes the
        /// voice into group 1, that of the effects. Returns false if the sound is over.
        pub(crate) fn frame(&mut self, gains: [f32; 2]) -> bool {
            self.goes_to(1, gains)
        }

        /// The same into group 2, that of the music.
        pub(crate) fn sings(&mut self, gains: [f32; 2]) -> bool {
            self.goes_to(2, gains)
        }

        /// The same into group 3, the output group: a stream.
        pub(crate) fn talks(&mut self, gains: [f32; 2]) -> bool {
            self.goes_to(3, gains)
        }

        /// The same into the group for the controller, as a track for one hand.
        pub(crate) fn felt(&mut self, gains: [f32; 2]) -> bool {
            self.goes_to(PAD, gains)
        }

        pub(crate) fn goes_to(&mut self, group: usize, gains: [f32; 2]) -> bool {
            let (size, long) = (PACKET * PACKETS, self.wave.len() / self.channels);
            for _ in 0..2 {
                if self.decoded + PACKET <= self.played as usize + size && self.decoded < long {
                    for i in self.decoded * self.channels..(self.decoded + PACKET) * self.channels {
                        let place = i % self.ring.len();
                        self.ring[place] = (self.wave.get(i).copied().unwrap_or(0.0).clamp(-1.0, 1.0) * 32767.0) as i16;
                    }
                    self.decoded += PACKET;
                }
            }
            let was = self.played;
            if was as usize >= long {
                return false;
            }
            self.played += FRAME as f64 * self.faster;
            let samples: [f32; FRAME] = std::array::from_fn(|i| self.wave.get((was + i as f64 * self.faster) as usize * self.channels).copied().unwrap_or(0.0));
            let played = (self.played as usize).min(self.decoded);
            self.part[0] = (played % size * self.channels * 2) as u32;
            self.part[2] = ((self.decoded - played) * self.channels * 2) as u32;
            // SAFETY: inside the source.
            unsafe { (self.source.as_mut_ptr().byte_add(PLAYED) as *mut u32).write((played * self.channels) as u32) };
            let plays = Plays { id: self.id, at: self.source.as_ptr() as usize, what: self.what, wave: self.number };
            // SAFETY: a complete source with its decoder and ring buffer, as the title has them.
            unsafe { if group == PAD { track(plays, &samples, gains) } else { gives(|| Some(plays), samples.as_ptr().cast(), group, || gains) } };
            true
        }
    }

    /// While this exists, the title's image is present, which identifies the decoder. It is created before any
    /// [`Player`].
    pub(crate) struct Title(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);
    pub(crate) fn title() -> Title {
        let one = super::super::tests::one();
        BASE.store(0x1000, Relaxed);
        Title(one)
    }
    impl Drop for Title {
        fn drop(&mut self) {
            BASE.store(0, Relaxed);
        }
    }

    pub(crate) fn also_is(groups: [usize; 2]) -> bool {
        ALSO.each_ref().map(|g| g.load(Relaxed)) == groups
    }

    /// Ends the mixer's frame.
    pub(crate) fn done(group: usize) {
        frame([group, 0, 0], false);
        RING.push(&[0.0; FRAME], &[0.0; FRAME]);
    }

    const BOTTLE: What = What::Bank(1445);

    /// A sound in which each millisecond differs in level from those near it.
    fn wave(ms: usize, channels: usize) -> Vec<f32> {
        (0..ms * 48).flat_map(|i| [0.05 + 0.9 * ((i / 48 * 37 % 101) as f32 / 101.0) * if i % 2 == 0 { 1.0 } else { -1.0 }].repeat(channels)).collect()
    }

    #[test]
    fn a_sound_is_seen_whole_and_long_before_it_is_heard() {
        let _title = title();
        for (channels, faster) in [(1, 1.0), (2, 1.0), (1, 1.3), (1, 0.8)] {
            let of = wave(420, channels);
            let mut player = Player::new(7, BOTTLE, of.clone(), channels, faster);
            done(0);
            done(1);
            // It begins later than the analysis.
            (0..3).for_each(|_| done(1));
            let (from, mut reader) = (RING.got(), Reader::new());
            let (mut seen, mut ahead) = (0, Vec::new());
            for f in 0..130 {
                if !player.frame([0.5, 0.25]) {
                    break;
                }
                assert_eq!(reader.next(), None, "not before the frame is done");
                done(1);
                let mut until = 0.0f64;
                for t in reader.by_ref() {
                    assert_eq!((t.what, t.wave, t.id, t.began), (BOTTLE, 9, 7, from));
                    for (i, look) in t.looks[..t.n].iter().enumerate() {
                        // After its end there is silence.
                        let part = &of[(seen * LOOK * channels).min(of.len())..((seen + 1) * LOOK * channels).min(of.len())];
                        let top = part.iter().fold(0.0f32, |top, x| top.max(x.abs()));
                        assert!((look.top - top).abs() < 0.01 * top + 1e-4 && (part.len() < LOOK * channels || look.hz > 5000.0), "{faster}: look {seen} is {look:?}, not {top}");
                        let (at, is) = (t.at as f64 + i as f64 * f64::from(t.step), from as f64 + (seen * LOOK) as f64 / faster);
                        assert!((at - is).abs() < 30.0, "{channels} {faster}: look {seen} at {at}, not {is}");
                        seen += 1;
                        until = at + f64::from(t.step);
                    }
                }
                if until > 0.0 {
                    ahead.push((f, (until - RING.got() as f64) / 48.0));
                }
            }
            // All of it was analysed, and each part only once.
            assert!((of.len() / channels / LOOK..of.len() / channels / LOOK + 16).contains(&seen), "{channels} {faster}: {seen} looks");
            assert!(ahead[0].0 == 0 && ahead[0].1 > 12.0 && ahead.iter().filter(|a| a.0 > 6).all(|a| a.1 > 70.0), "{channels} {faster}: {ahead:?}");
            (0..2).for_each(|_| done(1));
            assert_eq!(gains(7, SOURCES_ARE[7].run.load(Relaxed), RING.got()), None, "it is over");
        }
        done(0);
    }

    #[test]
    fn a_source_with_an_unknown_layout_is_analysed_as_it_is_mixed() {
        let _title = title();
        done(0);
        done(1);
        let told = |player: &mut Player, reader: &mut Reader| {
            let at = RING.got();
            player.frame([1.0; 2]);
            done(1);
            reader.map(|t| (t.n, t.at as i64 - at as i64)).collect::<Vec<_>>()
        };
        let mut reader = Reader::new();
        // Another function table, another code, more channels, a ring buffer in two parts, no buffer, no decoder.
        let spoils: [fn(&mut Player); 6] = [|p| p.decoder[0] += 8, |p| p.decoder[1] = 7, |p| p.source[CHANNELS / 8] = 6, |p| p.decoder[(HOLDS + PARTS) / 8] = 2 << 32, |p| p.decoder[HOLDS / 8] = 0, |p| p.source[DECODER / 8] = 0];
        for (n, spoil) in spoils.into_iter().enumerate() {
            let mut player = Player::one(20 + n as u16, BOTTLE, wave(60, 1));
            spoil(&mut player);
            assert_eq!([(); 3].map(|_| told(&mut player, &mut reader)), [(); 3].map(|_| vec![(4, 0)]), "{n}");
        }
        // A sound that is not selected, one that is almost silent, one in another group, and one without an analysis:
        // nothing is reported.
        let mut player = Player::one(30, What::Bank(451), wave(60, 1));
        assert_eq!(told(&mut player, &mut reader), []);
        let mut player = Player::one(31, BOTTLE, wave(60, 1));
        player.frame([0.001; 2]);
        done(2);
        player.frame([1.0; 2]);
        done(0);
        player.frame([1.0; 2]);
        done(0);
        assert_eq!(reader.next(), None);
    }

    #[test]
    fn a_sound_that_goes_round_or_comes_again_is_seen_again() {
        let _title = title();
        done(0);
        done(1);
        let mut reader = Reader::new();
        let mut player = Player::one(40, BOTTLE, wave(100, 1));
        while player.frame([1.0; 2]) {
            done(1);
        }
        let first: Vec<Told> = reader.by_ref().collect();
        // The same source and wave again at once: from its first sample on.
        let at = RING.got();
        let mut player = Player::one(40, BOTTLE, wave(100, 1));
        player.frame([1.0; 2]);
        done(1);
        let again: Vec<Told> = reader.by_ref().collect();
        assert!(first[0].looks == again[0].looks && again[0].at.abs_diff(at) < 2, "{:?} {:?}", first[0], again[0]);
        // Another sound of that source, after a pause.
        (0..3).for_each(|_| done(1));
        let mut player = Player::one(40, What::Bank(448), wave(100, 1));
        player.frame([1.0; 2]);
        done(1);
        let other = reader.next().unwrap();
        assert!(other.run != first[0].run && other.what == What::Bank(448) && other.began == RING.got() - FRAME as u64);
        done(0);
    }

    /// Two voices of the music, one of them with two channels: their sum, each sample once and at its time, 75 ms
    /// before it is mixed.
    #[test]
    fn the_music_is_known_before_it_is_heard() {
        let _title = title();
        let one = |i: usize| 0.5 * (std::f32::consts::TAU * 310.0 * i as f32 / 48_000.0).sin();
        let two = |i: usize| 0.4 * (std::f32::consts::TAU * 1111.0 * i as f32 / 48_000.0).sin();
        let mut voices = [Player::one(61, What::Bank(4878), (0..48_000).map(one).collect()), Player::new(62, What::Bank(4878), (0..48_000).flat_map(|i| [two(i), 0.0]).collect(), 2, 1.0)];
        let sings = |voices: &mut [Player; 2]| voices[0].sings([0.6, 0.2]) | voices[1].sings([0.0, 0.5]);
        frame([0, 0, 0], false);
        (0..3).for_each(|_| { frame([0, 2, 0], false); RING.push(&[0.0; FRAME], &[0.0; FRAME]) });
        let (from, mut next, mut heard) = (RING.got(), 0, Vec::new());
        assert!(music(&mut next, |_| panic!("nothing before it")) && next == (from + WHOLE) / FOURTH);
        let began = next;
        for _ in 0..150 {
            sings(&mut voices);
            assert_eq!(music(&mut next, |_| ()) || next * FOURTH != RING.got() + WHOLE, false, "not before the frame is done");
            frame([0, 2, 0], false);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            assert!(!music(&mut next, |x| heard.push(x)));
        }
        // The mean of each group of four samples. The first ones are missing, as only 20 ms of a sound are decoded when
        // it begins.
        let first = (from / FOURTH) as i64;
        let is = |n: i64| (0..4).map(|i| n as usize * 4 + i).map(|i| 0.6 * one(i) + 0.5 * 0.5 * two(i)).sum::<f32>() / 4.0;
        let wrong = heard.iter().enumerate().map(|(i, x)| (began as i64 + i as i64 - first, *x)).filter(|(n, x)| *n > 1400 && (is(*n) - x).abs() > 0.002).count();
        assert!(heard.len() == 150 * 64 && wrong == 0, "{} of {}", wrong, heard.len());
        // The reader is too late: it continues with the current samples.
        (0..20).for_each(|_| { sings(&mut voices); frame([0, 2, 0], false); RING.push(&[0.0; FRAME], &[0.0; FRAME]) });
        assert!(music(&mut next, |_| panic!()) && next == (RING.got() + WHOLE) / FOURTH);
        frame([0, 0, 0], false);
    }

    #[test]
    fn both_sides_of_a_sound_are_known() {
        let _one = super::super::tests::one();
        done(0);
        done(1);
        done(1);
        let mut reader = Reader::new();
        let look = [Look { top: 0.5, hz: 1000.0 }];
        // Two channels, each on its own side.
        heard_in_tests(50, BOTTLE, 3, [0.4, 0.0], RING.got(), &look);
        heard_in_tests(50, BOTTLE, 3, [0.0, 0.3], RING.got(), &look);
        done(1);
        let t = reader.next().unwrap();
        assert_eq!((reader.next(), t.looks[0], t.n, gains(50, t.run, t.at)), (None, look[0], 1, Some([0.4, 0.3])));
        // It is not mixed any more: the rest of it is not heard.
        (0..3).for_each(|_| done(1));
        assert_eq!((gains(50, t.run, t.at).is_some(), gains(50, t.run, RING.got() + 100), gains(50, t.run.wrapping_add(1), t.at)), (true, None, None));
        done(0);
    }

    #[test]
    fn analyses_and_reports_survive_packing() {
        let look = Look { top: 0.17, hz: 2345.6 };
        let is = Look::unpack(look.pack());
        assert!((is.top / look.top - 1.0).abs() < 0.008 && is.hz == 2345.0);
        let told = Told { what: What::Piece(0xDEAD_BEEF), wave: 1649, id: 1001, run: 65_535, began: 7 << 40, at: (7 << 40) + 9, step: 49.25, looks: [is; EACH], n: 5 };
        assert_eq!(Told::unpack(told.pack()), told);
        // Samples of 16 bits and floating-point samples give the same result.
        let x: Vec<f32> = (0..LOOK).map(|i| 0.4 * (std::f32::consts::TAU * 900.0 * i as f32 / 48_000.0).sin()).collect();
        let whole: Vec<i16> = x.iter().map(|x| (x * 32768.0) as i16).collect();
        let [a, b] = [Look::floats(&x), Look::whole(&whole, 1)];
        assert!((a.top - b.top).abs() < 1e-3 && (a.hz / b.hz - 1.0).abs() < 0.01 && (a.hz / 900.0 - 1.0).abs() < 0.12, "{a:?} {b:?}");
        assert_eq!(Look::floats(&[f32::NAN; LOOK]), Look::default());
        assert_eq!(Look::whole(&[i16::MIN; LOOK], 1).top, 1.0);
    }
}
