//! Music of loudspeakers in a room: clubs, bars, stages. Each stroke of its bass drum, or of a deep electronic bass, is
//! one round pulse in both hands. Its level follows the bass after the stroke, for 50 to 180 ms: a dry drum is a short
//! thump, a ringing one a long boom, and a held bass is no hum. Nothing else of the music is rendered.
//!
//! The title mixes the streams of a station in groups of that station. A loudspeaker is a source that plays the output
//! of such a group, directly or through a group of its own, and is mixed into the group of the radio with its level at
//! the player's position. This shows which station is heard there and how loud. That group has a single channel; the
//! title mixes the same music with its direction, relative to the camera, into the group of the effects. The share of
//! the effects on each side that is in step with the radio's group gives the side. The streams are decoded 100 ms ahead
//! (ahead.rs), so a stroke is known before it is heard (drums.rs).
//!
//! Pulses are rendered only if the place is certain to be a loud room with music: the player is on foot, the level is
//! above that of a radio in a flat, and one of these holds: the title has the player in one of its interiors, which it
//! does not in the main room of a club; many loudspeakers are mixed at once; or the title renders the loudspeakers on
//! the controller as well. Once this is certain, a quiet part of the music does not end them: only another place does, or
//! music that remains faint. No other effect gives way to them.
//!
//! The title itself gives the low frequencies of some loudspeakers to the controller, as a continuous signal. The
//! option of this module is its strength with every feel. It is muted while pulses are rendered.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

use super::ahead::{self, FOURTH};
use super::drums::{Drum, Drums};
use super::kinds::Kind;
use super::listen::highest;
use super::rain::RATE;
use super::scenes::{self, APART, CHANNELS, EFFECTS, GROUP, MUSIC, PART, WHERE, both, quarter, top_of, two_of};
use super::{BASE, FRAME, LOUDER, PAD_HAPTICS, RING, measure};

// ---- Input, on the title's mixer thread ------------------------------------

/// Offsets in the title's image (build 1.0.2.1) of the numbers (u16) of its groups: those of its eight stations, first
/// the group of the streams of each, then those of the decks, of the sum with one channel and of that with two; and the
/// group of the radio.
const STATIONS: usize = 0xAA3_41A8;
const EACH: usize = 8;
const RADIO: usize = 0xAA3_6936;
/// Offsets in a source that plays the output of groups: how many, and the number of the first one (u16).
const INPUTS: usize = 0x240;
const INPUT: usize = 0x4A;

/// Address of the title's groups while they are followed; 0: they are not.
static GROUPS: AtomicUsize = AtomicUsize::new(0);
/// For each group, the station whose music it carries plus 1; above that [`ITS_OWN`], if it is one of the station's own
/// groups; from bit 8 on the frame of the mixer in which this was last the case.
static CARRIES: [AtomicU64; 256] = [const { AtomicU64::new(0) }; 256];
const ITS_OWN: u64 = 0x10;
/// For each station: sums of the squared levels of its loudspeakers left and right in the current frame, and the mean
/// of both together over `FOLLOWS` frames; and another group that is played through the station, such as that of the
/// score: the frame in which this was last the case (from bit 16 on), and its number.
static SUMS: [[AtomicU32; 2]; EACH] = [const { [const { AtomicU32::new(0) }; 2] }; EACH];
static MEANS: [AtomicU32; EACH] = [const { AtomicU32::new(0) }; EACH];
static THROUGH: [AtomicU64; EACH] = [const { AtomicU64::new(0) }; EACH];
const FOLLOWS: f32 = 60.0;
/// The loudest station plus 1; 0: no loudspeaker is near. And the group of its streams for ahead.rs, 0: not analysed.
static STATION: AtomicUsize = AtomicUsize::new(0);
static STREAMS: AtomicUsize = AtomicUsize::new(0);
/// The station that is the loudest in the last frame alone, plus 1; 0: no loudspeaker is near.
static NOW: AtomicUsize = AtomicUsize::new(0);

/// The station of the loudspeakers near the player, from 1 on; 0: none (src/switches.rs).
pub(crate) fn station() -> usize {
    NOW.load(Relaxed)
}

/// Since the last block of the sound thread: level of the radio's group (peak of its loudest channel), and the level
/// (peak) of the title's own signal of the loudspeakers for the controller, left and right.
static HEARD: AtomicU32 = AtomicU32::new(0);
static GIVEN: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
/// Gain of that signal at the end and at the start of the current frame. It changes by at most `MUTES` per frame.
static BY: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
const MUTES: f32 = 0.1;

/// Number of loudspeakers of all stations mixed in the current frame, and its mean over `FOLLOWS` frames.
static SPEAKERS: AtomicU32 = AtomicU32::new(0);
static AROUND: AtomicU32 = AtomicU32::new(0);

/// The music in the effects: products of the radio's group with the effects on the left and on the right, and the
/// energies of the radio's group and of the effects, each averaged over `SIDE_FOR` (s). Only the changes from sample to
/// sample are used: the bass is almost equal on both sides, and higher sounds show the direction best.
static ALIKE: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
/// The last sample of the radio's group and of the effects, left and right.
static BEFORE: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
const SIDE_FOR: f32 = 0.3;

/// From the sound thread: whether the streams have to be analysed, and whether pulses replace the title's own signal.
static WANTED: AtomicBool = AtomicBool::new(false);
static ON: AtomicBool = AtomicBool::new(false);
/// From the script: whether the player is in one of the title's interiors.
static ROOM: AtomicBool = AtomicBool::new(false);

fn get(of: &AtomicU32) -> f32 {
    f32::from_bits(of.load(Relaxed))
}
fn put(to: &AtomicU32, x: f32) {
    to.store(x.to_bits(), Relaxed);
}
fn take(of: &AtomicU32) -> f32 {
    f32::from_bits(of.swap(0, Relaxed))
}
/// The highest value until it is taken. Positive values sort like their bits.
fn most(to: &AtomicU32, x: f32) {
    to.fetch_max(x.to_bits(), Relaxed);
}

/// Number of the group at this offset of the title's image.
///
/// # Safety
/// The title's image is loaded.
unsafe fn number(at: usize) -> usize {
    // SAFETY: by contract.
    usize::from(unsafe { ((BASE.load(Relaxed) + at) as *const u16).read() })
}

/// Called by kinds.rs on the mixer's thread, for each voice in each of its groups. `submix`: address of the voice's
/// source, if it plays the output of other groups. Returns the gain at the end and at the start of the frame if this is
/// the music of a loudspeaker in the title's group for the controller.
///
/// # Safety
/// The arguments are those of the title.
#[inline]
pub(super) unsafe fn gives(submix: impl FnOnce() -> Option<usize>, channels: u32, samples: *const c_void, group: usize, now: *const [f32; 16]) -> Option<[f32; 2]> {
    let groups = GROUPS.load(Relaxed);
    if groups == 0 {
        return None;
    }
    let at = submix()?;
    // SAFETY: by contract; `at` is a source of this type.
    unsafe {
        if ((at + INPUTS) as *const u32).read() == 0 {
            return None;
        }
        let (input, to, frame) = (((at + INPUT) as *const u16).read(), group.checked_sub(groups)? / GROUP, RING.got() / FRAME as u64);
        let carries = |group: usize| CARRIES.get(group).map(|c| c.load(Relaxed)).filter(|c| (c >> 8) + 1 >= frame).unwrap_or(0) & 0xFF;
        let (from, into) = (carries(input.into()), carries(to));
        let Some(n) = (from as usize & 0xF).checked_sub(1) else {
            if into & ITS_OWN != 0 {
                THROUGH[(into as usize & 0xF) - 1].store(frame << 16 | u64::from(input), Relaxed);
            }
            return None;
        };
        if to == number(PAD_HAPTICS) {
            let loud = samples.cast::<[f32; FRAME]>().as_ref().map_or(0.0, highest);
            GIVEN.iter().zip(&*now).for_each(|(to, gain)| most(to, loud * gain.abs()));
            return Some(BY.each_ref().map(get));
        }
        if to == number(RADIO) {
            SUMS[n].iter().zip(both(channels, &*now)).for_each(|(to, x)| put(to, get(to) + x * x));
            SPEAKERS.fetch_add(1, Relaxed);
        } else if into & ITS_OWN == 0 && let Some(to) = CARRIES.get(to) {
            to.store(frame << 8 | from & 0xF, Relaxed);
        }
    }
    None
}

/// The sum of the channels of a group whose layout is not known (12 kHz).
///
/// # Safety
/// As for [`two_of`].
unsafe fn sum_of(groups: usize, number: usize, count: usize) -> [f32; PART] {
    let mut sum = [0.0f32; PART];
    if number < count {
        let group = groups + number * GROUP;
        // SAFETY: by contract.
        unsafe {
            let channels = ((group + CHANNELS) as *const u32).read().min(16) as usize;
            for channel in (0..channels).filter_map(|i| ((group + WHERE + i * 8) as *const *const [f32; FRAME]).read().as_ref()) {
                quarter(channel, |i, x| sum[i] += x);
            }
        }
    }
    sum
}

/// Processes one frame of the radio's group and of the effects for [`ALIKE`].
fn compares(radio: &[f32; PART], effects: &[[f32; 2]; PART]) {
    let mut before = BEFORE.each_ref().map(get);
    let mut sums = [0.0f32; 4];
    for (radio, [left, right]) in radio.iter().zip(effects) {
        let now = [*radio, *left, *right];
        let [m, l, r] = [0, 1, 2].map(|i| now[i] - before[i]);
        before = now;
        sums.iter_mut().zip([m * l, m * r, m * m, l * l + r * r]).for_each(|(to, x)| *to += x);
    }
    BEFORE.iter().zip(before).for_each(|(to, x)| put(to, x));
    let part = FRAME as f32 / (SIDE_FOR * RATE);
    ALIKE.iter().zip(sums).for_each(|(to, x)| put(to, get(to) + (x - get(to)) * part));
}

/// By how much the music is louder on the left than on the right (dB). None: the effects do not contain it, or other
/// sounds are much louder.
fn side() -> Option<f32> {
    let [left, right, radio, effects] = ALIKE.each_ref().map(get);
    let (left, right) = (left.max(0.0), right.max(0.0));
    let certain = radio > AUDIBLE && left * left + right * right > IN_STEP * IN_STEP * radio * effects;
    certain.then(|| 20.0 * (left.max(1e-3 * right) / right.max(1e-3 * left)).log10())
}

/// Called at the end of the mixer's frame, on its thread, before the frame of scenes.rs. `at`: number of its first
/// sample in the ring.
///
/// # Safety
/// Only on the mixer's own thread, with its mixer.
pub(super) unsafe fn frame(mixer: usize, at: u64) {
    // SAFETY: by contract.
    let (groups, count) = unsafe { (((mixer + 0x18) as *const usize).read(), ((mixer + 0x14) as *const u32).read() as usize) };
    let groups = if super::plays() { groups } else { 0 };
    GROUPS.store(groups, Relaxed);
    if groups == 0 {
        [&STATION, &STREAMS, &NOW].iter().for_each(|s| s.store(0, Relaxed));
        [&SPEAKERS, &AROUND].iter().for_each(|s| s.store(0, Relaxed));
        return ahead::also([0; 2]);
    }
    let speakers = SPEAKERS.swap(0, Relaxed) as f32;
    put(&AROUND, get(&AROUND) + (speakers - get(&AROUND)) / FOLLOWS);
    // With the older feels it is as strong as a generated sound of the engines was.
    let share = crate::settings::haptics_clubs() * if super::soft::anew(crate::settings::haptics_feel()) { 1.0 } else { crate::settings::KINDS_ARE[Kind::Engines as usize] };
    let (is, to) = (get(&BY[0]), if ON.load(Relaxed) { 0.0 } else { share });
    put(&BY[1], is);
    put(&BY[0], is + (to - is).clamp(-MUTES, MUTES));
    let frame = at / FRAME as u64;
    // SAFETY: by contract; the numbers are in the title's image.
    unsafe {
        for i in 0..4 * EACH {
            if let Some(c) = CARRIES.get(number(STATIONS + 2 * i)) {
                c.store(frame << 8 | ITS_OWN | (i % EACH + 1) as u64, Relaxed);
            }
        }
        let was = STATION.load(Relaxed);
        let (mut station, mut loudest) = (0, 1e-7);
        let sums = SUMS.each_ref().map(|two| two.each_ref().map(take));
        for (n, (sum, mean)) in (1..).zip(sums.iter().zip(&MEANS)) {
            let is = get(mean) + (sum[0] + sum[1] - get(mean)) / FOLLOWS;
            put(mean, is);
            // The present station remains until another one is 3 dB louder.
            let counts = if n == was { 2.0 * is } else { is };
            if counts > loudest {
                (station, loudest) = (n, counts);
            }
        }
        STATION.store(station, Relaxed);
        let (before, mut now) = (NOW.load(Relaxed), (0, 1e-7));
        for (n, sum) in (1..).zip(&sums) {
            let is = (sum[0] + sum[1]) * if n == before { 2.0 } else { 1.0 };
            if is > now.1 {
                now = (n, is);
            }
        }
        NOW.store(now.0, Relaxed);
        if measure::ON {
            tells::frame(groups, count, at, speakers);
        }
        let Some(n) = station.checked_sub(1) else {
            STREAMS.store(0, Relaxed);
            return ahead::also([0; 2]);
        };
        let radio = number(RADIO);
        most(&HEARD, top_of(groups, radio, count));
        if WANTED.load(Relaxed) && let Some(effects) = two_of(groups, number(EFFECTS), count) {
            compares(&sum_of(groups, radio, count), &effects);
        } else {
            ALIKE.iter().for_each(|to| put(to, 0.0));
        }
        let group = |n: usize| if WANTED.load(Relaxed) && n < count { groups + n * GROUP } else { 0 };
        let through = THROUGH[n].load(Relaxed);
        let through = if (through >> 16) + 1 >= frame { group(through as usize & 0xFFFF) } else { 0 };
        STREAMS.store(group(number(STATIONS + 2 * n)), Relaxed);
        ahead::also([group(number(STATIONS + 2 * (EACH + n))), through]);
    }
}

/// The group of the station's streams, whose samples are analysed ahead (0: none).
pub(super) fn streams() -> usize {
    STREAMS.load(Relaxed)
}

/// GET_INTERIOR_FROM_ENTITY (snow.rs), and in how many calls it is asked once.
const INTERIOR: u64 = 0xA89B_909E_4BE8_9767;
const SELDOM: u32 = 16;

/// Called by the script every frame: whether the player is in one of the title's interiors.
pub(crate) fn asks(api: &crate::vh::Api) {
    static CALLS: AtomicU32 = AtomicU32::new(0);
    if !WANTED.load(Relaxed) || CALLS.fetch_add(1, Relaxed) % SELDOM != 0 {
        return;
    }
    let ask = |id: u64, cells: &[u64]| if api.has(id) { api.ask(id, cells) } else { [0; 2] };
    let ped = ask(crate::ammo::PLAYER_PED_ID, &[]);
    ROOM.store(ped != [0; 2] && ask(INTERIOR, &ped)[0] as u32 != 0, Relaxed);
}

// ---- Output, on the sound thread -------------------------------------------

/// Level of the loudspeakers (peak of the loudest channel of the radio's group) from which on pulses begin, and from
/// which on the place can count and the streams are analysed. A radio in a flat has 0.03 to 0.08, the main room of a
/// club 0.09 to 0.15 with each stroke, and 0.06 in a quiet part of the music.
const ENTERS: f32 = 0.09;
const STAYS: f32 = 0.05;
const LISTENS: f32 = 0.045;
/// Once the room is known, the pulses end if the music has been below this level for this time (s): it is far away.
const FAR: f32 = 0.025;
const LULL: f32 = 10.0;
/// Half-life of that level (s). And the time for which the place has to be certain before the first pulse (s); the
/// pulses go on for as long after the player has left it.
const HALF: f32 = 1.5;
const WAITS: f32 = 1.5;
/// Number of loudspeakers from which on the place is a room with a sound system: a club has 25 to 34, the street before
/// it 14, and other places outside up to 9. And the number down to which it remains one.
const MANY: f32 = 18.0;
const STILL_MANY: f32 = 16.0;
/// Level (peak) from which on the title's own signal of the loudspeakers counts, and the time (s) since then, up to
/// which it counts as present. A loudspeaker far away has less, and says nothing about the place or the side.
const GIVES: f32 = 0.0005;
const PRESENT: f32 = 2.0;
/// The music in the effects: minimum energy of the radio's group (per 64 samples), and minimum ratio of what is in step
/// with it to all of the effects, by amplitude. In a club with its guests it is 0.7 to 0.99.
const AUDIBLE: f32 = 1e-7;
const IN_STEP: f32 = 0.5;
/// The two hands differ by this multiple of the difference between the sides of the effects, but by no more than
/// `APART_BY` (dB). Each of these sides contains half of the other one (scenes.rs), so the difference is at most 6 dB; in
/// a club it is up to 5 dB. The time constant of the side (s); and the time for which it is kept while it is not shown (s).
const WIDER: f32 = 1.4;
const APART_BY: f32 = 6.0;
const TURNS: f32 = 0.15;
const HOLDS: f32 = 1.0;

/// Level of the hardest pulse at the lowest and at the highest level of the music in this range: 22 and 30 dB over the
/// perception threshold (felt.rs) for the short pulse of a bass drum. The range is that of a club, from its edge to a
/// place near a loudspeaker. A softer stroke is weaker by this exponent, but not below the first level.
const LOUD: [f32; 2] = [0.05, 0.15];
const PULSE: [f32; 2] = [0.068, 0.163];
const HARD: f32 = 0.7;
/// A pulse: its frequency at the start and later (Hz) and the time constant between them (s); its attack and its decay
/// (s); the time constant with which it follows the bass (s), relative to the peak of this stroke; and its release (s),
/// which begins as the bass falls below the share `FADED` of that peak, after `SHORTEST` at the earliest and `LONGEST`
/// at the latest (s).
const HZ: [f32; 2] = [72.0, 55.0];
const SINKS: f32 = 0.030;
const RISES: f32 = 0.006;
const DIES: f32 = 0.250;
const FOLLOW: f32 = 0.006;
const LETS_GO: f32 = 0.030;
const FADED: f32 = 0.45;
const SHORTEST: f32 = 0.025;
const LONGEST: f32 = 0.150;
/// Time (frames) by which the level of the bass is read ahead of the pulse: it is an average over 11 ms, and the pulse
/// begins before its stroke.
const LOOKS_ON: u64 = 720;
/// Time (frames) by which a pulse begins before its stroke is heard: its force rises within 8 ms.
const LEAD: u64 = 480;
/// Minimum time from one pulse to the next (s): a fast bass line gives one pulse per beat, at most about 3 per second. The second
/// value applies to a stroke below the share `SOFT` of the hardest one, such as a note of the bass line, which otherwise takes the
/// place of the next stroke of the drum.
const APARTS: [f32; 2] = [0.31, 0.45];
const SOFT: f32 = 0.75;
/// If other effects have more than this share of a pulse's level, it is omitted, or ends within `YIELDS` (s). They
/// count for this time (s).
const BESIDE: f32 = 0.5;
const YIELDS: f32 = 0.012;
const RESTS: f32 = 0.045;

struct Pulse {
    /// Time of the stroke (frames of the ring).
    of: u64,
    /// Frames since its start; negative: until its start.
    age: i32,
    /// Level left and right; and the phase (turns).
    loud: [f32; 2],
    turns: f32,
    /// Highest level of the bass so far; its present share of that, and the same smoothed.
    top: f32,
    bass: f32,
    follows: f32,
    /// The age at which the release began, and its length (s).
    ends: Option<(i32, f32)>,
}

impl Pulse {
    /// Ends the pulse within this time (s).
    fn ends(&mut self, within: f32) {
        if self.ends.is_none_or(|(_, long)| within < long) {
            self.ends = Some((self.age, within));
        }
    }

    /// Adds the pulse to `block`. Returns false once it is over.
    fn add(&mut self, block: &mut [[f32; 2]]) -> bool {
        let ease = |x: f32| { let x = x.clamp(0.0, 1.0); x * x * (3.0 - 2.0 * x) };
        let part = 1.0 - (-1.0 / (FOLLOW * RATE)).exp();
        for to in block {
            if self.age >= 0 {
                self.follows += (self.bass - self.follows) * part;
                let t = self.age as f32 / RATE;
                let left = self.ends.map_or(1.0, |(since, long)| 1.0 - (self.age - since) as f32 / (long * RATE));
                if left <= 0.0 {
                    return false;
                }
                self.turns += (HZ[1] + (HZ[0] - HZ[1]) * (-t / SINKS).exp()) / RATE;
                let x = (std::f32::consts::TAU * self.turns).sin() * ease(t / RISES) * (-t / DIES).exp() * self.follows * ease(left);
                *to = [0, 1].map(|i| to[i] + x * self.loud[i] / LOUDER);
            }
            self.age += 1;
        }
        true
    }
}

/// Renders the pulses. Used on the sound thread.
pub(super) struct Clubs {
    drums: Drums,
    pulses: [Option<Pulse>; 3],
    /// Time of the stroke of the latest pulse (frames of the ring).
    last: Option<u64>,
    /// Level of the loudspeakers (peak), the time for which it has been faint (s), and by how much the left hand has more
    /// than the right one (dB).
    loud: f32,
    faint: f32,
    side: f32,
    /// Time since the effects have shown the side (s).
    unseen: f32,
    /// Time since the title's own signal (s), and for how long the place has been certain (s, up to `WAITS`), which
    /// decreases again while it is uncertain.
    given: f32,
    long: f32,
    /// Whether the place is known as a room with a sound system, and whether pulses are rendered.
    known: bool,
    on: bool,
    /// Recent level of the other effects at the actuators.
    rest: f32,
    tells: tells::Tells,
}

/// Level of the hardest pulse for this level of the music.
fn level(loud: f32) -> f32 {
    let [from, to] = LOUD.map(f32::ln);
    PULSE[0] * (PULSE[1] / PULSE[0]).powf(((loud.max(1e-6).ln() - from) / (to - from)).clamp(0.0, 1.0))
}

impl Clubs {
    pub(super) fn new() -> Self {
        Self { drums: Drums::new(), pulses: [const { None }; 3], last: None, loud: 0.0, faint: 0.0, side: 0.0, unseen: HOLDS, given: PRESENT, long: 0.0, known: false, on: false, rest: 0.0, tells: tells::Tells::new() }
    }

    /// Called before each block, whose first sample is frame `from` of the title's mixer and which has `frames` frames.
    /// `strong`: the configured strength; 0: switched off.
    pub(super) fn hears(&mut self, from: u64, frames: usize, strong: f32) {
        let seconds = frames as f32 / RATE;
        let (heard, given) = (take(&HEARD), GIVEN.each_ref().map(take));
        let its_own = given[0].max(given[1]);
        self.loud = (self.loud * 0.5f32.powf(seconds / HALF)).max(heard);
        self.given = if its_own > GIVES { 0.0 } else { self.given + seconds };
        self.faint = if self.loud > FAR { 0.0 } else { self.faint + seconds };
        // If the effects have not shown the side for a while, the title's own signal does. Without both, the hands are alike.
        let shown = side();
        self.unseen = if shown.is_some() { 0.0 } else { self.unseen + seconds };
        let own = || (its_own > GIVES).then(|| 20.0 * (given[0].max(1e-6) / given[1].max(1e-6)).log10()).or(Some(0.0));
        if let Some(db) = if self.unseen > HOLDS { own() } else { shown } {
            self.side += ((WIDER * db).clamp(-APART_BY, APART_BY) - self.side) * (1.0 - (-seconds / TURNS).exp());
        }
        let free = strong > 0.0 && !crate::title::driving() && !scenes::plays();
        let listens = free && (self.known || self.loud > LISTENS);
        WANTED.store(listens, Relaxed);
        let place = ROOM.load(Relaxed) || get(&AROUND) > if self.known { STILL_MANY } else { MANY } || self.given < PRESENT;
        let certain = place && if self.known { self.faint < LULL } else { self.loud > STAYS };
        self.long = if !free { 0.0 } else { (self.long + if certain { seconds } else { -seconds }).clamp(0.0, WAITS) };
        if listens {
            self.drums.listens();
        } else if self.drums.plays() {
            self.drums = Drums::new();
        }
        self.known = if self.known { self.long > 0.0 } else { self.long >= WAITS && self.loud > ENTERS };
        self.on = self.known && self.drums.plays();
        ON.store(self.on, Relaxed);
        let (until, sooner) = (from + frames as u64, scenes::sooner() + LEAD);
        while let Some(d) = self.drums.next(until + sooner) {
            self.tells.stroke(d);
            let apart = APARTS[usize::from(d.hard < SOFT)] * RATE;
            if self.on && self.last.is_none_or(|last| d.at.abs_diff(last) as f32 >= apart) {
                self.last = Some(d.at);
                self.begins(d, d.at as i64 - (from + sooner) as i64, strong);
            }
        }
        for p in self.pulses.iter_mut().flatten().filter(|p| p.age >= 0) {
            let t = p.age as f32 / RATE;
            if t > LONGEST {
                p.ends(LETS_GO);
            } else if let Some(bass) = self.drums.bass(p.of + p.age as u64 + LOOKS_ON) {
                p.top = p.top.max(bass);
                if t > SHORTEST {
                    p.bass = (bass / p.top.max(1e-9)).max(FADED);
                    if p.bass <= FADED {
                        p.ends(LETS_GO);
                    }
                }
            }
        }
        self.tells.block(seconds, self.loud, self.side, given, [self.on, free, certain, self.drums.plays()]);
    }

    /// Starts the pulse of a stroke in `after` frames.
    fn begins(&mut self, d: Drum, after: i64, strong: f32) {
        let loud = (level(self.loud) * d.hard.powf(HARD)).max(PULSE[0]) * strong;
        let loud = [-self.side, self.side].map(|less| loud * 10f32.powf(-less.max(0.0) / 20.0));
        // The previous one ends as this one begins.
        self.pulses.iter_mut().flatten().for_each(|p| p.ends(LETS_GO));
        let slot = self.pulses.iter().position(Option::is_none).unwrap_or(0);
        self.pulses[slot] = Some(Pulse { of: d.at, age: -(after.clamp(0, 48_000) as i32), loud, turns: 0.0, top: 0.0, bass: 1.0, follows: 1.0, ends: None });
        self.tells.made(loud);
    }

    /// Adds the pulses to `block`, which already contains all other effects, at the scale of the title's mix.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]]) {
        let rest = LOUDER * block.as_flattened().iter().fold(0.0f32, |top, x| top.max(x.abs()));
        self.rest = (self.rest * (-(block.len() as f32) / (RESTS * RATE)).exp()).max(rest);
        for slot in &mut self.pulses {
            let Some(p) = slot else { continue };
            let gives_way = self.rest > BESIDE * p.loud[0].max(p.loud[1]);
            if gives_way && p.age <= 0 && p.age + block.len() as i32 > 0 {
                self.tells.gave_way();
                *slot = None;
                continue;
            }
            if gives_way && p.age > 0 {
                p.ends(YIELDS);
            }
            if !p.add(block) {
                *slot = None;
            }
        }
    }
}

// ---- Diagnostics -----------------------------------------------------------

/// Diagnostic builds only: one line per 10 s near loud loudspeakers, or in any other loud place. The strokes are also searched in the
/// sound of the room, which shows whether the pulses are those of the music that is heard, and in time with it.
mod tells {
    use super::*;

    /// Sums over the frames: levels (peak) of the groups of the radio, the effects, the score and of everything, number
    /// of loudspeakers, and number of frames.
    static MEANS: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];
    /// The group of the radio (12 kHz, one channel).
    static ROOM_IS: [AtomicU32; 4096] = [const { AtomicU32::new(0) }; 4096];

    /// Number of channels of that group, and their arrangement.
    static LAID: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
    /// Gain that brings it to about the level of the streams, for which the detector is made.
    const ROOM_BY: f32 = 6.0;

    /// Every so many seconds; level of the loudspeakers, and mean level of everything, from which on there is a line.
    const EVERY: f32 = 10.0;
    const FROM: f32 = 0.05;
    const LOUD_PLACE: f32 = 0.25;

    /// # Safety
    /// As for [`super::frame`].
    pub(super) unsafe fn frame(groups: usize, count: usize, at: u64, speakers: f32) {
        // SAFETY: by contract.
        unsafe {
            let of = [number(RADIO), number(EFFECTS), number(MUSIC), 0].map(|n| top_of(groups, n, count));
            let each = of.into_iter().chain([speakers, 1.0]);
            MEANS.iter().zip(each).for_each(|(to, x)| put(to, get(to) + x));
            let its = groups + number(RADIO) * GROUP;
            LAID.iter().zip([CHANNELS, APART]).filter(|_| number(RADIO) < count).for_each(|(to, of)| to.store(((its + of) as *const u32).read(), Relaxed));
            // `two_of` reads only groups that are laid out as that of the effects.
            let radio = sum_of(groups, number(RADIO), count);
            for (i, x) in (at / FOURTH..).zip(radio) {
                put(&ROOM_IS[i as usize % ROOM_IS.len()], x);
            }
        }
    }

    pub(super) struct Tells {
        since: f32,
        /// Highest level of the loudspeakers, and highest level of the title's own signal, left and right.
        loud: f32,
        given: [f32; 2],
        /// Number of strokes; levels of the pulses; number of those that gave way.
        strokes: u32,
        pulses: Vec<f32>,
        gave_way: u32,
        /// The last strokes, those of the room's sound, and the delay of the latter (ms).
        last: [u64; 8],
        room: Drums,
        next: u64,
        late: Vec<f32>,
    }

    impl Tells {
        pub(super) fn new() -> Self {
            Self { since: 0.0, loud: 0.0, given: [0.0; 2], strokes: 0, pulses: Vec::new(), gave_way: 0, last: [0; 8], room: Drums::new(), next: 0, late: Vec::new() }
        }

        pub(super) fn stroke(&mut self, d: Drum) {
            self.strokes += 1;
            self.last.rotate_right(1);
            self.last[0] = d.at;
        }

        pub(super) fn made(&mut self, loud: [f32; 2]) {
            if measure::ON {
                self.pulses.push(loud[0].max(loud[1]));
            }
        }

        pub(super) fn gave_way(&mut self) {
            self.gave_way += 1;
        }

        fn hears_room(&mut self) {
            let until = RING.got() / FOURTH;
            if self.next > until || until - self.next > ROOM_IS.len() as u64 / 2 {
                (self.next, self.room) = (until, Drums::from(until * FOURTH));
            }
            for i in self.next..until {
                self.room.step(ROOM_BY * get(&ROOM_IS[i as usize % ROOM_IS.len()]));
            }
            self.next = until;
            while let Some(d) = self.room.next(u64::MAX) {
                let near = self.last.iter().map(|at| (d.at as f32 - *at as f32) / 48.0).min_by(|a, b| a.abs().total_cmp(&b.abs()));
                if let Some(ms) = near.filter(|ms| ms.abs() < 50.0) {
                    self.late.push(ms);
                }
            }
        }

        /// The last argument: whether pulses are rendered, whether they may be, whether the place is certain, and whether
        /// the streams are known ahead.
        pub(super) fn block(&mut self, seconds: f32, loud: f32, side: f32, given: [f32; 2], [on, free, certain, plays]: [bool; 4]) {
            if !measure::ON {
                return;
            }
            self.hears_room();
            (self.since, self.loud) = (self.since + seconds, self.loud.max(loud));
            self.given = [0, 1].map(|i| self.given[i].max(given[i]));
            if self.since < EVERY {
                return;
            }
            let mut sums = MEANS.each_ref().map(take);
            let frames = sums[5].max(1.0);
            sums.iter_mut().for_each(|x| *x /= frames);
            let [radio, effects, score, all, speakers, _] = sums;
            let is = std::mem::replace(self, Self { room: Drums::new(), next: 0, last: self.last, ..Self::new() });
            (self.room, self.next) = (is.room, is.next);
            if is.loud < FROM && all < LOUD_PLACE {
                return;
            }
            let why = match () {
                _ if on => "pulses",
                _ if !free => "none, as it is switched off, or in a vehicle or a cutscene",
                _ if is.loud < ENTERS => "none, as it is not loud enough",
                _ if !plays => "none, as the streams are not known ahead",
                _ if !certain => "none, as it has become too quiet, or the place is no room with a sound system",
                _ => "none, as it has just begun, or the level is below that of the beginning",
            };
            let db = |x: f32| 22.0 + 20.0 * (x / PULSE[0]).log10();
            let (mut pulses, mut late, [known, unknown]) = (is.pulses, is.late, ahead::sung());
            pulses.sort_by(f32::total_cmp);
            late.sort_by(f32::total_cmp);
            let of = |all: &[f32], part: f32| all.get((part * all.len() as f32) as usize).copied().unwrap_or(0.0);
            tracing::info!(
                "clubs: {why}; {speakers:.0} loudspeakers of station {} at {:.3} (gain {:.3}), left over right {side:+.1} dB, {}; its streams: {:.1} known ahead, {:.1} not; {} strokes, {} pulses of {:.1} to {:.1} dB, {} gave way; in the sound of the room {} strokes, {:+.0} ms (median); the title's own for the controller {:.4} and {:.4}; means: radio {radio:.3}, effects {effects:.3}, score {score:.3}, all {all:.3}; the radio has {} channels ({})",
                STATION.load(Relaxed), is.loud, STATION.load(Relaxed).checked_sub(1).map_or(0.0, |n| get(&super::MEANS[n])).sqrt(), if ROOM.load(Relaxed) { "in an interior" } else { "outside" },
                known as f32 / frames, unknown as f32 / frames, is.strokes, pulses.len(), db(of(&pulses, 0.0)), db(of(&pulses, 0.999)), is.gave_way,
                late.len(), of(&late, 0.5), is.given[0], is.given[1], LAID[0].load(Relaxed), LAID[1].load(Relaxed),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::tests::Player;
    use super::super::{felt, heard::What, latency, now_is};
    use super::*;

    /// Numbers of the title's groups: the first ones of the stations, those of all of them, and one that a loudspeaker
    /// has for itself.
    const FIRST: [u16; 4] = [40, 50, 60, 70];
    const AT_EFFECTS: u16 = 3;
    const AT_MUSIC: u16 = 4;
    const AT_RADIO: u16 = 5;
    const AT_PAD: u16 = 7;
    const ITS: u16 = 90;
    /// The station that plays.
    const PLAYS: u16 = 2;

    /// The title with a station and one of its loudspeakers.
    struct Title {
        image: Vec<u8>,
        groups: Vec<u64>,
        mixer: [u64; 4],
        channels: Vec<[f32; FRAME]>,
        /// The source that plays the station into the loudspeaker's group, and the one that plays that group.
        sources: [Vec<u64>; 2],
        _one: std::sync::MutexGuard<'static, ()>,
    }

    /// A source that plays the output of this group.
    fn plays(group: u16) -> Vec<u64> {
        let mut of = vec![0u64; 0x260 / 8];
        of[INPUTS / 8] = 1;
        of[(INPUT - 2) / 8] = u64::from(group) << 16 | 0x3C00;
        of
    }

    impl Title {
        fn new() -> Self {
            let one = super::super::tests::one();
            let mut image = vec![0u8; 0xB07_0000];
            let mut put = |at: usize, n: u16| image[at..at + 2].copy_from_slice(&n.to_le_bytes());
            for (i, n) in FIRST.iter().flat_map(|first| (0..8).map(move |n| first + n)).enumerate() {
                put(STATIONS + 2 * i, n);
            }
            [(EFFECTS, AT_EFFECTS), (MUSIC, AT_MUSIC), (RADIO, AT_RADIO), (PAD_HAPTICS, AT_PAD)].into_iter().for_each(|(at, n)| put(at, n));
            BASE.store(image.as_ptr() as usize, Relaxed);
            let mut of = Self { image, groups: vec![0; 100 * GROUP / 8], mixer: [0; 4], channels: vec![[0.0; FRAME]; 17], sources: [plays(FIRST[2] + PLAYS), plays(ITS)], _one: one };
            of.mixer[2] = 100 << 32;
            of.mixer[3] = of.groups.as_ptr() as u64;
            // The radio's group has a single channel, the last one here.
            for (group, first, count) in [(AT_EFFECTS, 0, 16), (AT_RADIO, 16, 1)] {
                let at = usize::from(group) * GROUP / 8;
                (of.groups[at + CHANNELS / 8], of.groups[at + APART / 8]) = (count as u64, 1);
                for (i, c) in of.channels[first..][..count].iter().enumerate() {
                    of.groups[at + WHERE / 8 + i] = c.as_ptr() as u64;
                }
            }
            now_is(super::super::Is::Plays);
            crate::settings::to_default(crate::settings::HAPTICS_CLUBS);
            crate::settings::to_default(crate::settings::HAPTICS_FEEL);
            latency::reset(60.0);
            for of in SUMS.as_flattened().iter().chain(&super::MEANS).chain([&HEARD, &SPEAKERS, &AROUND]).chain(&ALIKE).chain(&BEFORE).chain(&GIVEN) {
                put_zero(of);
            }
            (WANTED.store(false, Relaxed), ON.store(false, Relaxed), ROOM.store(false, Relaxed));
            crate::title::drives(false);
            of
        }

        fn group(&self, n: u16) -> usize {
            self.groups.as_ptr() as usize + usize::from(n) * GROUP
        }

        /// A voice of this source in a group.
        fn gives(&self, source: usize, samples: &[f32; FRAME], to: u16, gains: [f32; 2]) -> Option<[f32; 2]> {
            let mut now = [0.0; 16];
            now[..2].copy_from_slice(&gains);
            let source = self.sources[source].as_ptr() as usize;
            // SAFETY: a complete source of this type, and groups as the title has them.
            unsafe { gives(|| Some(source), if to == AT_PAD { 2 } else { 16 }, samples.as_ptr().cast(), self.group(to), &now) }
        }

        fn done(&self) {
            // SAFETY: the mixer and its groups are complete.
            unsafe { frame(self.mixer.as_ptr() as usize, RING.got()) };
            ahead::frame([0, streams(), 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
        }
    }

    fn put_zero(of: &AtomicU32) {
        of.store(0, Relaxed);
    }

    impl Drop for Title {
        fn drop(&mut self) {
            assert!(!self.image.is_empty());
            now_is(super::super::Is::Off);
            BASE.store(0, Relaxed);
            // SAFETY: no groups are followed after this.
            GROUPS.store(0, Relaxed);
            (STATION.store(0, Relaxed), STREAMS.store(0, Relaxed));
            ahead::also([0; 2]);
            ahead::frame([0; 3], true);
        }
    }

    /// Where the player is: the level of the loudspeaker (peak) by the time (s), its levels in the effects, left and right,
    /// by the time, those of its signal for the controller, whether this is an interior, the number of loudspeakers, and
    /// other effects by the time.
    struct Place<'a> {
        loud: &'a dyn Fn(f32) -> f32,
        sides: &'a dyn Fn(f32) -> [f32; 2],
        pad: [f32; 2],
        room: bool,
        speakers: usize,
        /// Time (s) from which on only half of them are near.
        leaves: f32,
        others: &'a dyn Fn(f32) -> f32,
        strong: f32,
    }
    fn place(loud: &dyn Fn(f32) -> f32) -> Place<'_> {
        Place { loud, sides: &|_| [1.0; 2], pad: [0.0; 2], room: true, speakers: 1, leaves: f32::MAX, others: &|_| 0.0, strong: 1.0 }
    }

    /// What the actuators get (from the start of the music on, 48 kHz) while the station plays `music` (48 kHz).
    fn felt_at(music: &[f32], at: &Place) -> Vec<[f32; 2]> {
        let mut title = Title::new();
        let top = music.iter().fold(0.0f32, |top, x| top.max(x.abs()));
        ROOM.store(at.room, Relaxed);
        let mut stream = Player::one(77, What::Bank(2278), music.to_vec());
        title.done();
        title.done();
        let from = RING.got();
        let (mut clubs, mut all, mut fed, mut dice) = (Clubs::new(), Vec::new(), from, 3);
        for (f, part) in music.as_chunks::<FRAME>().0.iter().enumerate() {
            let loud = (at.loud)((f * FRAME) as f32 / RATE);
            stream.goes_to(title.group(FIRST[0] + PLAYS), [0.8; 2]);
            assert_eq!(title.gives(0, part, ITS, [0.5; 2]), None);
            assert_eq!(title.gives(1, part, AT_RADIO, [loud, 0.0]), None);
            // The others are too far away to be heard.
            let speakers = if (f * FRAME) as f32 / RATE < at.leaves { at.speakers } else { at.speakers / 2 };
            (1..speakers).for_each(|_| assert_eq!(title.gives(1, part, AT_RADIO, [0.0; 2]), None));
            if at.pad != [0.0; 2] {
                assert!(title.gives(1, part, AT_PAD, at.pad).is_some());
            }
            // The effects contain the music about three times as strong, and the voices of the guests on both sides.
            let sides = (at.sides)((f * FRAME) as f32 / RATE);
            title.channels[16] = part.map(|x| x * loud / top);
            for (to, side) in title.channels.iter_mut().zip(sides) {
                *to = part.map(|x| (2.8 * x * side / top + 0.05 * hiss(&mut dice)) * loud);
            }
            title.done();
            // The sound thread is 9 ms behind the mixer.
            while fed + 480 + 432 <= RING.got() {
                let mut block: Vec<[f32; 2]> = (0..480).map(|i| [(at.others)((fed - from + i) as f32 / RATE) / LOUDER; 2]).collect();
                let before = block.clone();
                clubs.hears(fed, 480, at.strong);
                clubs.add(&mut block);
                all.extend(block.iter().zip(before).map(|(x, b)| [0, 1].map(|i| (x[i] - b[i]) * LOUDER)));
                fed += 480;
            }
        }
        all
    }

    /// Start (s), length (s) and peak level, left and right, of each pulse.
    fn pulses(all: &[[f32; 2]]) -> Vec<(f32, f32, [f32; 2])> {
        let mut found: Vec<(usize, usize, [f32; 2])> = Vec::new();
        for (i, x) in all.iter().enumerate().filter(|(_, x)| x[0].abs().max(x[1].abs()) > 0.002) {
            match found.last_mut() {
                // At most half a period between two crests.
                Some(p) if i - p.1 < 480 => (p.1, p.2) = (i, [0, 1].map(|s| p.2[s].max(x[s].abs()))),
                _ => found.push((i, i, x.map(f32::abs))),
            }
        }
        found.into_iter().map(|(a, b, loud)| (a as f32 / RATE, (b - a) as f32 / RATE, loud)).collect()
    }

    fn tone(hz: f32, t: f32) -> f32 {
        (std::f32::consts::TAU * hz * t).sin()
    }
    fn dies(t: f32, s: f32) -> f32 {
        if t < 0.0 { 0.0 } else { (-t / s).exp() }
    }
    fn hiss(dice: &mut u32) -> f32 {
        *dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *dice as f32 / u32::MAX as f32 * 2.0 - 1.0
    }

    /// Dance music with 120 beats per minute: a short bass drum on each beat, a bass line between them, a hi-hat, and
    /// chords. In the bars for which `breaks` is true, it has no drum and no bass.
    const BEAT: f32 = 0.5;
    fn house(seconds: f32, breaks: impl Fn(usize) -> bool) -> Vec<f32> {
        let mut dice = 5;
        (0..(seconds * RATE) as usize).map(|i| {
            let t = i as f32 / RATE;
            let (on, low) = (t % BEAT, !breaks((t / (4.0 * BEAT)) as usize));
            let kick = if low { 0.9 * tone(50.0 + 9.0 * dies(on, 0.02), on) * dies(on, 0.045) } else { 0.0 };
            let line = if low && on > 0.25 { 0.28 * tone(65.0, t) * ((on - 0.25) / 0.02).min(1.0) * ((BEAT - on) / 0.05).min(1.0) } else { 0.0 };
            let chords = 0.10 * (tone(220.0, t) + tone(277.0, t) + tone(330.0, t));
            0.6 * (kick + line + chords + 0.12 * hiss(&mut dice) * dies((t + 0.25) % BEAT, 0.02))
        }).collect()
    }

    /// Slow music with a deep electronic bass every 0.75 s that rings for `rings` (s), and fast hi-hats.
    const SLOW: f32 = 0.75;
    fn deep(seconds: f32, rings: f32) -> Vec<f32> {
        let mut dice = 9;
        (0..(seconds * RATE) as usize).map(|i| {
            let t = i as f32 / RATE;
            let on = t % SLOW;
            let bass = 0.9 * tone(48.0, on) * (on / 0.004).min(1.0) * dies(on, rings);
            0.6 * (bass + 0.10 * hiss(&mut dice) * dies(t % 0.094, 0.01) + 0.05 * tone(660.0, t))
        }).collect()
    }

    /// Beats of the music, from the time on at which the place is certain.
    fn beats(every: f32) -> Vec<f32> {
        (0..).map(|n| n as f32 * every).skip_while(|t| *t < 2.2).take_while(|t| *t < 11.8).collect()
    }

    /// The pulses are in step with what is heard: they start up to 10 ms earlier, never later. The title's sound is
    /// heard 20 ms after the haptics would be with a latency of 0, the output has 60 ms.
    fn in_step(of: &[(f32, f32, [f32; 2])], beats: &[f32]) {
        let of: Vec<f32> = of.iter().map(|p| p.0 + 0.040).filter(|t| (2.1..11.8).contains(t)).collect();
        assert_eq!(of.len(), beats.len(), "{of:?}");
        for (is, beat) in of.iter().zip(beats) {
            assert!((-0.011..0.002).contains(&(is - beat)), "{is} for {beat}");
        }
    }

    #[test]
    fn each_beat_is_one_round_pulse() {
        let (house, deep) = (house(12.0, |_| false), deep(12.0, 0.35));
        for (music, every, long) in [(&house, BEAT, 0.045..0.085), (&deep, SLOW, 0.160..0.185)] {
            for (loud, over) in [(0.15, 28.5..30.5), (0.10, 25.5..28.0)] {
                let all = felt_at(music, &place(&|_| loud));
                let of = pulses(&all);
                in_step(&of, &beats(every));
                assert!(of.iter().all(|p| long.contains(&p.1) && p.2[0] < 0.25 && (p.2[0] / p.2[1] - 1.0).abs() < 0.03), "{loud}: {of:?}");
                assert!(over.contains(&felt::best(&all)), "{loud}: {} dB", felt::best(&all));
            }
        }
        // Three times the strength is still below the range of the actuators.
        let all = felt_at(&deep, &Place { strong: 3.0, ..place(&|_| 1.0) });
        assert!(all.as_flattened().iter().all(|x| x.abs() < 0.7));
    }

    /// A fast bass line, and one with a softer note shortly before each second beat: one pulse per beat, in step with it.
    #[test]
    fn a_fast_bass_line_is_thinned_out() {
        // Start of each note within two beats (s), and its level.
        let line = |notes: &[(f32, f32)]| -> Vec<f32> {
            (0..12 * 48_000).map(|i| i as f32 / RATE % (2.0 * BEAT)).map(|t| {
                0.6 * notes.iter().map(|&(at, by)| by * tone(55.0, (t - at).max(0.0)) * dies(t - at, 0.045)).sum::<f32>()
            }).collect()
        };
        let every: Vec<_> = (0..8).map(|n| (n as f32 * BEAT / 4.0, 0.9)).collect();
        let (eighths, dotted) = (line(&[(0.0, 0.9), (0.25, 0.9), (0.5, 0.9), (0.75, 0.9)]), line(&[(0.0, 0.9), (0.375, 0.62), (0.5, 0.9)]));
        for (name, music) in [("sixteenths", line(&every)), ("eighths", eighths), ("dotted", dotted)] {
            let of: Vec<f32> = pulses(&felt_at(&music, &place(&|_| 0.15))).iter().map(|p| p.0).filter(|t| *t > 2.1).collect();
            assert!(of.len() >= 15 && of.windows(2).all(|w| w[1] - w[0] > 0.30), "{name}: {of:?}");
            assert!(name == "sixteenths" || of.windows(2).all(|w| (w[1] - w[0] - BEAT).abs() < 0.01), "{name}: {of:?}");
        }
    }

    /// No bass, no pulse: a bar without drums and bass is silent, as are sustained notes.
    #[test]
    fn there_are_no_pulses_without_bass() {
        let of = pulses(&felt_at(&house(12.0, |bar| bar == 3), &place(&|_| 0.5)));
        assert!(of.iter().all(|p| !(5.98..7.90).contains(&p.0)) && of.iter().filter(|p| p.0 > 7.9).count() == 8, "{of:?}");
        let held: Vec<f32> = (0..12 * 48_000).map(|i| i as f32 / RATE).map(|t| 0.4 * tone(55.0, t) + 0.2 * tone(220.0, t)).collect();
        assert_eq!(pulses(&felt_at(&held, &place(&|_| 0.7))), []);
    }

    #[test]
    fn only_a_loud_room_counts() {
        let music = house(8.0, |_| false);
        let quiet = |at: &Place| pulses(&felt_at(&music, at)).is_empty();
        // The radio of a flat; no interior and nothing for the controller; switched off.
        assert!(quiet(&place(&|_| 0.08)) && quiet(&Place { room: false, ..place(&|_| 0.7) }) && quiet(&Place { strong: 0.0, ..place(&|_| 0.7) }));
        assert!(!quiet(&Place { room: false, pad: [0.01, 0.01], ..place(&|_| 0.7) }), "a stage outside");
        // Leaving: it becomes weaker and ends.
        let of = pulses(&felt_at(&music, &place(&|t| 0.3 * 0.5f32.powf((t - 3.0).max(0.0) / 0.8))));
        let (first, last) = (of[0], of[of.len() - 1]);
        assert!((5.0..7.9).contains(&last.0) && last.2[0] < 0.6 * first.2[0], "{of:?}");
    }

    /// Levels and numbers of loudspeakers as in the title: a club whose main room is no interior for it, the street
    /// before its entrance, a car with its radio on, and a shop.
    #[test]
    fn a_club_is_known_by_its_loudspeakers() {
        let music = house(12.0, |_| false);
        let at = |loud: f32, speakers: usize, room: bool| felt_at(&music, &Place { speakers, room, ..place(&|_| loud) });
        let (mut last, mut all) = (25.0, Vec::new());
        for loud in [0.094, 0.116, 0.139, 0.152] {
            all = at(loud, 25, false);
            in_step(&pulses(&all), &beats(BEAT));
            let is = felt::best(&all);
            assert!(is > last && is < 30.5, "{loud}: {is} dB after {last} dB");
            last = is;
        }
        assert!(last > 29.0 && all.as_flattened().iter().all(|x| x.abs() < 0.19), "{last} dB");
        for (loud, speakers, room) in [(0.12, 14, false), (0.156, 2, false), (0.081, 32, true)] {
            assert_eq!(pulses(&at(loud, speakers, room)), [], "{loud}, {speakers}");
        }
    }

    /// Neither a quieter part of the music nor its distance ends the pulses; the street and music that is hardly heard do.
    #[test]
    fn a_quiet_part_does_not_end_the_pulses() {
        let music = house(20.0, |_| false);
        let of = |least: f32| pulses(&felt_at(&music[..12 * 48_000], &Place { room: false, speakers: 28, ..place(&|t| if t < 5.0 { 0.12 } else { least }) }));
        for least in [0.083, 0.066, 0.055] {
            let of = of(least);
            in_step(&of, &beats(BEAT));
            assert!(of[of.len() - 1].2[0] < 0.85 * of[0].2[0], "{least}: {of:?}");
        }
        let far = pulses(&felt_at(&music, &Place { room: false, speakers: 28, ..place(&|t| if t < 3.0 { 0.12 } else { 0.01 }) }));
        assert!(far.iter().all(|p| p.0 < 19.0) && far.iter().any(|p| p.0 > 12.0), "{far:?}");
        // The street: the loudspeakers become fewer at once, however loud it is.
        let street = pulses(&felt_at(&music[..12 * 48_000], &Place { room: false, speakers: 28, leaves: 5.0, ..place(&|_| 0.12) }));
        assert!(street.iter().all(|p| p.0 < 7.2) && street.iter().any(|p| p.0 > 4.4), "{street:?}");
    }

    /// Bass drums that ring for 20 and for 90 ms in turn: a short thump and a boom, with a gap after each. And a bass
    /// that is held from stroke to stroke.
    #[test]
    fn a_pulse_is_as_long_as_its_bass() {
        let line = |rings: [f32; 2], held: f32| -> Vec<f32> {
            (0..12 * 48_000).map(|i| i as f32 / RATE).map(|t| {
                let (on, which) = (t % BEAT, (t / BEAT) as usize % 2);
                0.6 * tone(55.0, on) * (0.9 * dies(on, rings[which]) + held * (1.0 - dies(on, 0.03)))
            }).collect()
        };
        let of = |music: Vec<f32>| -> Vec<_> { pulses(&felt_at(&music, &place(&|_| 0.12))).into_iter().filter(|p| p.0 > 3.0).collect() };
        for two in of(line([0.020, 0.090], 0.0)).windows(2) {
            let (short, long) = if two[0].1 < two[1].1 { (two[0], two[1]) } else { (two[1], two[0]) };
            assert!((0.040..0.075).contains(&short.1) && (0.095..0.185).contains(&long.1) && short.2[0] <= long.2[0], "{two:?}");
        }
        for two in of(line([0.045; 2], 0.8)).windows(2) {
            assert!(two[1].0 - two[0].0 - two[0].1 > 0.12, "{two:?}");
        }
    }

    /// The side is that of the music in the effects, and follows a turn of the camera. The levels are those measured in a
    /// club. The title's own signal counts only if the effects do not contain the music, and if it can be felt.
    #[test]
    fn the_nearer_hand_has_up_to_twice_as_much() {
        let music = house(8.0, |_| false);
        let db = |p: &(f32, f32, [f32; 2])| 20.0 * (p.2[0] / p.2[1]).log10();
        let last = |at: &Place| db(pulses(&felt_at(&music, at)).last().unwrap());
        for (sides, least, most) in [([1.0, 1.0], -0.3, 0.3), ([1.0, 0.0], 5.8, 6.2), ([0.1, 0.7], -6.2, -5.8), ([0.57, 1.0], -2.6, -1.9), ([1.0, 0.7], 1.1, 1.8)] {
            let is = last(&Place { sides: &|_| sides, ..place(&|_| 0.12) });
            assert!((least..most).contains(&is), "{sides:?}: {is} dB");
        }
        let turns = pulses(&felt_at(&music, &Place { sides: &|t| if t < 5.0 { [1.0, 0.1] } else { [0.1, 1.0] }, ..place(&|_| 0.12) }));
        assert!(turns.iter().all(|p| if p.0 < 4.9 { db(p) > 4.0 } else { p.0 < 5.9 || db(p) < -4.0 }), "{turns:?}");
        let own = |pad: [f32; 2]| last(&Place { pad, sides: &|_| [0.0; 2], ..place(&|_| 0.12) });
        assert!((-6.2..-5.8).contains(&own([0.0, 0.02])) && own([0.0, 0.0002]).abs() < 0.3);
        assert!(last(&Place { pad: [0.0, 0.02], ..place(&|_| 0.12) }).abs() < 0.3);
    }

    /// At 4.0 s something else happens: that beat has no pulse. A faint effect changes nothing.
    #[test]
    fn it_gives_way_to_everything_else() {
        let music = house(7.0, |_| false);
        let of = |level: f32| pulses(&felt_at(&music, &Place { others: &|t| if (3.93..4.05).contains(&t) { level } else { 0.0 }, ..place(&|_| 0.7) }));
        let at = |of: &[(f32, f32, [f32; 2])], t: f32| of.iter().any(|p| (p.0 + 0.040 - t).abs() < 0.02);
        let (busy, faint) = (of(0.3), of(0.02));
        assert!([3.5, 4.5].iter().all(|t| at(&busy, *t)) && !at(&busy, 4.0) && at(&faint, 4.0), "{busy:?}");
    }

    /// A knock of 32 dB and 35 ms, such as that of a contact with a table, takes the place of a beat that begins with it,
    /// not of one that begins 150 ms after its start.
    #[test]
    fn a_knock_interrupts_the_beat_for_a_moment_only() {
        let music = house(7.0, |_| false);
        let of = |from: f32| {
            let others = |t: f32| if (from..from + 0.035).contains(&t) { 0.21 } else { 0.0 };
            pulses(&felt_at(&music, &Place { others: &others, ..place(&|_| 0.10) }))
        };
        // The beat at 4.0 s begins 40 ms before it (latency).
        let at = |of: &[(f32, f32, [f32; 2])]| of.iter().any(|p| (p.0 - 3.96).abs() < 0.02);
        assert!(!at(&of(3.95)) && at(&of(3.80)) && at(&of(4.05)));
    }

    /// The title's own signal for the controller has the strength of this option, and is muted while pulses are
    /// rendered. A generated sound of an engine is not concerned.
    #[test]
    fn the_titles_own_signal_is_replaced() {
        let title = Title::new();
        let (part, engine) = ([0.5f32; FRAME], plays(95));
        let own = |title: &Title| {
            for _ in 0..12 {
                title.done();
                title.gives(0, &part, ITS, [0.5; 2]);
                title.gives(1, &part, AT_RADIO, [0.5; 2]);
            }
            title.gives(1, &part, AT_PAD, [0.02, 0.01])
        };
        // With the feel "smooth" it is as strong as a generated sound of the engines.
        crate::settings::read_for_tests("haptics_feel = smooth\r\n");
        assert_eq!(own(&title), Some([crate::settings::KINDS_ARE[Kind::Engines as usize]; 2]));
        assert_eq!(GIVEN.each_ref().map(get), [0.01, 0.005]);
        assert_eq!(STATION.load(Relaxed), usize::from(PLAYS) + 1);
        ON.store(true, Relaxed);
        assert_eq!(own(&title), Some([0.0; 2]));
        // SAFETY: a complete source, and the group of the controller.
        let of = unsafe { gives(|| Some(engine.as_ptr() as usize), 2, part.as_ptr().cast(), title.group(AT_PAD), &[1.0; 16]) };
        assert_eq!(of, None);
        // The score that is played through the station is analysed too.
        let score = plays(AT_MUSIC);
        WANTED.store(true, Relaxed);
        // SAFETY: as above.
        unsafe { gives(|| Some(score.as_ptr() as usize), 3, part.as_ptr().cast(), title.group(FIRST[0] + PLAYS), &[1.0; 16]) };
        title.done();
        assert_eq!(streams(), title.group(FIRST[0] + PLAYS));
        assert!(ahead::tests::also_is([title.group(FIRST[1] + PLAYS), title.group(AT_MUSIC)]));
    }
}
