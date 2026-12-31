//! Separate strength for each kind of haptics. The title's mixer adds the voices to `PadHaptics` one by one, through a
//! single function that receives the strength of each. That call is intercepted here, and for this one group a
//! different strength is passed. The title therefore still performs all of the mixing itself. The same call provides
//! the voices of this group to heard.rs, and those of all groups to listen.rs, seat.rs, scenes.rs and ahead.rs.
//!
//! The kind of a voice is given by the bank of its sound. Banks have numbers, not names; the assignment to the kinds
//! below follows from the actions of the player during which each of them is active.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};

use super::heard::{self, What};
use super::soft::Apart;
use super::{BASE, FRAME, PAD_HAPTICS, fishing, guns, level, order, seat, starter, weights};
use crate::loader::peek;

/// In the order of their options.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Kind {
    Steps,
    Fights,
    Shots,
    Handling,
    Explosions,
    Engines,
    Road,
    Crashes,
    Doors,
    Water,
    Weather,
    Parachute,
    Phone,
    Other,
    Falls,
    Jumps,
    Menus,
}
use Kind::*;
pub(crate) const KINDS: usize = Menus as usize + 1;
const EACH: [Kind; KINDS] =
    [Steps, Fights, Shots, Handling, Explosions, Engines, Road, Crashes, Doors, Water, Weather, Parachute, Phone, Other, Falls, Jumps, Menus];

impl Kind {
    /// The kind with this number.
    pub(super) fn of(n: u8) -> Self {
        EACH.get(usize::from(n)).copied().unwrap_or(Other)
    }
}

/// Kinds by the number of the bank. Build 1.0.2.1.
const BANKS: [(u16, Kind); 93] = [
    (7, Explosions),
    (9, Handling),
    (10, Handling),
    (11, Handling),
    (13, Fights),
    (14, Fights),
    (16, Steps),
    (31, Road),
    (33, Phone),
    (35, Steps),
    (39, Road),
    (40, Doors),
    (42, Engines),
    (45, Road),
    (50, Water),
    (203, Water),
    (252, Jumps),
    (253, Jumps),
    (257, Crashes),
    (258, Explosions),
    (260, Parachute),
    (262, Water),
    (269, Weather),
    (418, Explosions),
    (419, Explosions),
    (420, Explosions),
    (422, Shots),
    (423, Handling),
    (424, Explosions),
    (427, Shots),
    (428, Shots),
    (429, Shots),
    (432, Shots),
    (433, Shots),
    (436, Fights),
    (438, Shots),
    (439, Shots),
    (440, Handling),
    (451, Menus),
    (484, Fights),
    (486, Parachute),
    (488, Fights),
    (492, Jumps),
    (496, Parachute),
    (497, Parachute),
    (498, Parachute),
    (505, Parachute),
    (529, Road),
    (605, Road),
    (670, Crashes),
    (704, Crashes),
    (711, Crashes),
    (747, Shots),
    (752, Jumps),
    (877, Engines),
    (884, Road),
    (885, Road),
    (886, Road),
    (893, Engines),
    (894, Engines),
    (907, Engines),
    (910, Engines),
    (914, Engines),
    (916, Engines),
    (918, Engines),
    (920, Engines),
    (923, Engines),
    (980, Engines),
    (1029, Engines),
    (1060, Engines),
    (1061, Engines),
    (1078, Water),
    (1503, Crashes),
    (1559, Explosions),
    (1561, Crashes),
    (1570, Falls),
    (1571, Steps),
    (1572, Falls),
    (1582, Water),
    (1600, Engines),
    (1601, Engines),
    (1602, Engines),
    (1605, Water),
    (1610, Water),
    (1618, Handling),
    (1620, Shots),
    (1622, Explosions),
    (1631, Fights),
    (1633, Handling),
    (1637, Explosions),
    (1642, Crashes),
    (1722, Water),
    (1746, Engines),
];

/// Kinds by the pack that contains the bank, for banks that are not listed above: two packs of vehicles, and that of
/// the weapons.
const PACKS: [(u16, Kind); 3] = [(214, Engines), (215, Engines), (217, Shots)];

/// Kinds of the sounds that are assembled from short pieces, by the id of the sound.
const PIECES: [(u32, Kind); 15] = [
    (0x0000_0000, Engines),
    (0x0178_927C, Engines),
    (0x03AB_A2BD, Fights),
    (0x0838_012B, Road),
    (0x0DD5_CAD2, Handling),
    (0x0E15_D162, Phone),
    (0x10D3_065E, Handling),
    (0x2601_4BE2, Phone),
    (0x328D_33CF, Crashes),
    (0x554B_6D55, Steps),
    (0x5635_2C1C, Parachute),
    (0x6282_8E2A, Weather),
    (0x775D_82F2, Water),
    (0x8E66_12BF, Engines),
    (0xE71B_D32A, Parachute),
];

/// The only call of the title's function that adds a voice to a mix group, and that function. Arguments: voice, number
/// of channels of the group, 256 samples, group, gain per channel at the end of this frame, and at the end of the
/// previous one.
pub(super) const GIVE_CALL: usize = 0x4DC_CA0D;
const GIVE: usize = 0x4DC_CC10;
/// The instruction before the call: vzeroupper.
pub(super) const BEFORE: [u8; 3] = [0xC5, 0xF8, 0x77];
const MIXER: usize = 0xA92_4088;
/// The sources of all voices, the size of one and their number; and the slots of the loaded banks.
const SOURCES: usize = 0x9AF_29F8;
const SOURCE_SIZE: usize = 0x9AF_2A04;
const SOURCE_COUNT: usize = 0x9AF_2A00;
const SLOTS: usize = 0xA92_46E8;
const SLOT_SIZE: usize = 0x868;

type Gains = [f32; 16];
type GiveFn = unsafe extern "system" fn(usize, u32, *const c_void, usize, *const Gains, *const Gains);
/// The function to which [`give`] forwards; 0: not hooked.
static GOES: AtomicUsize = AtomicUsize::new(0);
/// The strength of each kind (`f32` bits); whether any of them is not 1; and whether each sound has a level of its own
/// before that (feel "clear", level.rs).
static STRENGTHS: [AtomicU32; KINDS] = [const { AtomicU32::new(1.0f32.to_bits()) }; KINDS];
static ANY: AtomicBool = AtomicBool::new(false);
static ANEW: AtomicBool = AtomicBool::new(false);

/// Called by the script: the strength of each kind, and whether the feel is "clear" (`anew`). They have no effect while
/// the mod does not output the haptics.
pub(super) fn set(strengths: [f32; KINDS], anew: bool) {
    for (to, s) in STRENGTHS.iter().zip(strengths) {
        to.store(s.to_bits(), Relaxed);
    }
    ANY.store(strengths != [1.0; KINDS] || anew && super::hull::is_sailing(), Relaxed);
    ANEW.store(anew, Relaxed);
}

fn strength(kind: Kind) -> f32 {
    // In a boat all sounds of water are those at its hull, which hull.rs replaces.
    if kind == Water && ANEW.load(Relaxed) && super::hull::is_sailing() { 0.0 } else { f32::from_bits(STRENGTHS[kind as usize].load(Relaxed)) }
}

fn find<K: Ord + Copy>(of: &[(K, Kind)], key: K) -> Option<Kind> {
    of.binary_search_by_key(&key, |k| k.0).ok().map(|i| of[i].1)
}

/// What a voice plays: id and address of its source, its sound, and the waveform (upper 16 bits: slot of the bank,
/// lower ones: index in the bank). `holds`: address of the object that contains the bank.
struct Source {
    id: u16,
    at: usize,
    what: What,
    wave: u32,
    holds: usize,
}

/// The source of a voice. None: it has none, or one of an unknown type.
///
/// # Safety
///
/// `voice` is being processed by the title's mixer, and this is called on its thread.
unsafe fn source(voice: usize) -> Option<Source> {
    let base = BASE.load(Relaxed);
    // SAFETY: the title has just used the source of this voice and its slot itself; the indices are checked first.
    unsafe {
        let id = ((voice + 0x5F8) as *const i16).read();
        let sources = ((base + SOURCES) as *const usize).read();
        let id = u16::try_from(id).ok().filter(|&id| u32::from(id) < ((base + SOURCE_COUNT) as *const u32).read() && sources != 0)?;
        let at = sources + usize::from(id) * ((base + SOURCE_SIZE) as *const u32).read() as usize;
        let (slot, wave) = (((at + 0x68) as *const i16).read(), ((at + 0x6A) as *const u16).read());
        let which = u32::from(slot as u16) << 16 | u32::from(wave);
        Some(match ((at + 0x36) as *const u8).read() {
            0 => {
                let slots = ((base + SLOTS) as *const usize).read();
                let slot = slots + usize::try_from(slot).ok().filter(|_| slots != 0)? * SLOT_SIZE;
                Source { id, at, what: What::Bank(((slot + 0xA8) as *const u32).read()), wave: which, holds: ((slot + 8) as *const usize).read() }
            }
            // Generated by the title's synthesizer.
            3 => Source { id, at, what: What::Made, wave: 0, holds: 0 },
            4 => Source { id, at, what: What::Piece(((at + 0x60) as *const u32).read()), wave: which, holds: 0 },
            _ => return None,
        })
    }
}

/// Address of the source of a voice, if that source plays the output of other groups.
///
/// # Safety
///
/// As for [`source`].
unsafe fn submix(voice: usize) -> Option<usize> {
    let base = BASE.load(Relaxed);
    // SAFETY: by contract; the index is checked first.
    unsafe {
        let id = u32::try_from(((voice + 0x5F8) as *const i16).read()).ok()?;
        let sources = ((base + SOURCES) as *const usize).read();
        if id >= ((base + SOURCE_COUNT) as *const u32).read() || sources == 0 {
            return None;
        }
        let at = sources + id as usize * ((base + SOURCE_SIZE) as *const u32).read() as usize;
        (((at + 0x36) as *const u8).read() == 3).then_some(at)
    }
}

/// The kind of a sound that is listed by its own number.
pub(super) fn known(what: What) -> Option<Kind> {
    match what {
        What::Bank(bank) => u16::try_from(bank).ok().and_then(|b| find(&BANKS, b)),
        What::Made => Some(Engines),
        What::Piece(piece) => find(&PIECES, piece),
    }
}

impl Source {
    fn kind(&self) -> Kind {
        // An unknown bank is classified by its pack.
        known(self.what).or_else(|| if matches!(self.what, What::Bank(_)) { find(&PACKS, self.pack()?) } else { None }).unwrap_or(Other)
    }

    /// The pack that contains its bank.
    fn pack(&self) -> Option<u16> {
        peek::<u16>(self.holds + 0x2E)
    }
}

/// The click that the title uses for its menus, the phone and more; the one for objects in the player's hand; and the
/// bank that only the menus use.
const CLICK: u32 = 0x2601_4BE2;
const IN_HAND: u32 = 0x0DD5_CAD2;
const TICKS: u32 = 451;
/// Position in the ring at which a sound from the menus' own bank was last active (0: never).
static MENU: AtomicU64 = AtomicU64::new(0);
/// Time after that within which the click belongs to a menu (samples, half a second).
const MENU_FOR: u64 = 24_000;

/// The hands of the two characters meet: the hold in which they last did, and when (position in the ring).
static MET: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Level from which on the click counts as begun.
const HEARD: f32 = 0.004;
/// Time for which the click keeps its full level, and time by which it has faded out (samples). The title's click has a
/// second pulse at 0.11 s and decays until 0.4 s, which would be felt as an echo.
const WHOLE: f32 = 0.045 * 48_000.0;
const GONE: f32 = 0.070 * 48_000.0;

/// Gain of the click with which the characters' hands meet, at the end and at the start of the frame at the position
/// `at`; `loud`: its level. Only the first one in each hold has an effect.
fn meets(at: u64, loud: f32) -> [f32; 2] {
    let left = |met: u64| [FRAME as u64, 0].map(|on| ((GONE - (at.saturating_sub(met) + on) as f32) / (GONE - WHOLE)).clamp(0.0, 1.0));
    let [hold, met] = [0, 1].map(|i| MET[i].load(Relaxed));
    if met != 0 && left(met)[1] > 0.0 {
        return left(met);
    }
    match crate::hands::meet() {
        Some(now) if now != hold && loud > HEARD => {
            MET[0].store(now, Relaxed);
            MET[1].store(at, Relaxed);
            left(at)
        }
        _ => [0.0; 2],
    }
}

/// The kind of a sound in the present situation, its gain at the end and at the start of this frame, and whether it
/// belongs to the characters' hands.
fn by_moment(what: Option<What>, kind: Kind, loud: f32) -> (Kind, [f32; 2], bool) {
    let at = super::RING.got().max(1);
    if what == Some(What::Bank(TICKS)) {
        MENU.store(at, Relaxed);
    }
    // With the feel "clear", no steps in a cutscene, neither those of the mod (steps.rs) nor the title's own.
    if kind == Steps && ANEW.load(Relaxed) && super::scenes::plays() {
        return (kind, [0.0; 2], false);
    }
    let click = match what {
        Some(What::Piece(CLICK)) if kind == Phone => true,
        Some(What::Piece(IN_HAND)) if kind == Handling => false,
        _ => return (kind, [strength(kind); 2], false),
    };
    let menu = MENU.load(Relaxed);
    if click && (menu != 0 && at.saturating_sub(menu) < MENU_FOR || crate::paused()) {
        return (Menus, [strength(Menus); 2], false);
    }
    if !crate::hands::lately() {
        return (kind, [strength(kind); 2], false);
    }
    // Releasing the hand has no effect: the grip only loosens.
    let left = if click { meets(at, loud) } else { [0.0; 2] };
    (kind, left.map(|l| l * crate::settings::haptics_hands()), true)
}

/// Whether `group` is `PadHaptics`.
///
/// # Safety
///
/// Called only on the title's mixer thread.
unsafe fn is_ours(group: usize) -> bool {
    let base = BASE.load(Relaxed);
    // SAFETY: the title has just followed the same pointers to its groups.
    unsafe {
        let groups = ((((base + MIXER) as *const usize).read() + 0x18) as *const usize).read();
        group == groups + usize::from(((base + PAD_HAPTICS) as *const u16).read()) * 0x820
    }
}

/// A voice with the feel "clear": each sound has a level of its own (level.rs), to which the configured strengths are
/// applied. Returns the gain at the end and at the start of this frame, whether the samples are replaced by `own`, and
/// whether the voice stays raw. `music`: for the music of a loudspeaker (clubs.rs), its strength at the end and at the
/// start of this frame.
fn anew(source: Option<Source>, samples: &[f32; FRAME], loud: f32, gains: [f32; 2], before: f32, own: &mut [f32; FRAME], music: Option<[f32; 2]>) -> ([f32; 2], bool, bool) {
    let gain = gains[0].max(gains[1]);
    // A sound that is not known has no level of its own: 0.25, the factor of `Other` with the other feels.
    let Some(s) = source else { return ([0.25 * strength(Other); 2], false, false) };
    let begins = || {
        let (kind, hz) = (s.kind(), heard::height(samples));
        starter::begins(s.id, s.what, s.wave, || if kind == Engines { s.pack() } else { None });
        let kind = level::begins(s.id, s.what, kind, loud * gain, hz);
        guns::begins(s.id, kind);
        weights::begins(s.what, s.wave, kind, gains);
        (kind, hz)
    };
    heard::plays(s.id, s.what, s.wave, gains.map(|g| loud * g), super::RING.got(), begins);
    // The sounds of a fishing rod are muted (level.rs), but they show what happens to the line.
    if fishing::in_use() {
        fishing::plays(s.what, s.kind(), samples, gain, loud * gain);
    }
    let mut step = || level::step(s.id, matches!(s.what, What::Bank(_)), samples, loud, [gain, before], own);
    let Some(frame) = step().or_else(|| { begins(); step() }) else { return ([0.25 * strength(Other); 2], false, false) };
    if frame.strikes {
        heard::strikes(s.id, super::RING.got());
    }
    let (kind, strength, hands) = by_moment(Some(s.what), frame.kind, loud * gain);
    if hands {
        // The characters' hands: only the configured strength applies.
        return (strength, false, false);
    }
    let strength = music.unwrap_or(strength);
    // The player's own movement while getting in or out of a vehicle has a strength of its own.
    let movement = seat::share(s.id, s.what, s.wave, gains);
    // A shot: the strength of the kind of gun. A stroke of a pump or a bolt: its last click is replaced.
    let gun = guns::share(s.id) * super::strokes::share(frame.kind, super::RING.got());
    let [now, was] = [0, 1].map(|i| frame.by[i] * strength[i] * movement[i] * gun);
    let lane = if kind == frame.kind { frame.lane } else { order::lane(kind) };
    let [at_end, at_start] = if order::works() { order::among(lane, kind, loud * gain * now) } else { [1.0; 2] };
    level::tell(kind, frame.strikes, loud * gain * now * at_end);
    ([now * at_end, was * at_start], frame.own, frame.raw)
}

/// The voices that stay raw, collected separately until the frame is complete. Used only on the mixer thread.
static APART: Mutex<Option<Apart>> = Mutex::new(None);

/// Called on the mixer thread when a frame of the title's mix is complete (left, right). Returns the samples that
/// replace it. None: it is unchanged.
pub(super) fn frame(mixed: [&[f32; FRAME]; 2]) -> Option<[[f32; FRAME]; 2]> {
    let mut apart = APART.try_lock().ok()?;
    let on = ANEW.load(Relaxed);
    if !on && apart.is_none() {
        return None;
    }
    starter::frame(super::RING.got());
    let out = apart.get_or_insert_with(Apart::new).step(mixed, on, crate::settings::haptics_strength(), crate::settings::haptics_start());
    if !on {
        *apart = None;
    }
    out
}

unsafe extern "system" fn give(voice: usize, channels: u32, samples: *const c_void, group: usize, now: *const Gains, was: *const Gains) {
    let _inside = crate::unload::Inside::enter();
    // SAFETY: the function to which the call led, on the mixer thread, with the arguments of the title.
    unsafe {
        let on = std::mem::transmute::<usize, GiveFn>(GOES.load(Acquire));
        // In the group for the controller, the gains apply at the title's own scale (scale.rs). A launcher that outputs the
        // haptics itself receives them as they are.
        let (ours, theirs) = (is_ours(group), [now, was]);
        // The group has two channels; the values for further ones are unchanged.
        let other = |gains: *const Gains, by: f32| {
            let mut g = Strengths(*gains);
            g.0[..2].iter_mut().for_each(|g| *g *= by);
            g
        };
        let by = if ours { super::scale::by() } else { 1.0 };
        let scaled = (by != 1.0).then(|| [other(now, by), other(was, by)]);
        let [now, was] = scaled.as_ref().map_or(theirs, |scaled| scaled.each_ref().map(|gains| &raw const gains.0));
        // Taps for the sounds of any group.
        super::listen::gives(|| source(voice).map(|s| (s.id, s.what, s.wave)), channels, samples, group, now);
        // Events in cutscenes: strong ones (scenes.rs), and weak ones before they are audible (ahead.rs).
        super::scenes::gives(|| source(voice).is_none_or(|s| s.what == What::Made), channels, samples, group, now);
        let plays = || source(voice).map(|s| super::ahead::Plays { id: s.id, at: s.at, what: s.what, wave: s.wave });
        super::ahead::gives(plays, samples, group, || super::scenes::both(channels, &*now));
        // The loudspeakers of the title's stations (clubs.rs).
        let music = super::clubs::gives(|| submix(voice), channels, samples, group, now);
        // Only while the mod outputs the haptics: a launcher that does so itself receives them as the title mixes them.
        if ours && super::plays() && !crate::unload::gone() {
            let samples_are = (samples as *const [f32; FRAME]).as_ref();
            let loud = samples_are.map_or(0.0, highest);
            let (source, gains) = (source(voice), [(*now)[0].abs(), (*now)[1].abs()]);
            if let Some(source) = &source {
                super::ahead::on_pad(source.id);
                if let Some(samples) = samples_are {
                    super::scale::hears(source.id, source.what, loud * (*theirs[0])[0].abs().max((*theirs[0])[1].abs()), super::RING.got(), samples);
                    if super::wires::wants(source.what) {
                        super::ahead::track(super::ahead::Plays { id: source.id, at: source.at, what: source.what, wave: source.wave }, samples, gains);
                    }
                }
            }
            if ANEW.load(Relaxed) && let Some(heard) = samples_are {
                let (mut own, id) = (Samples([0.0; FRAME]), source.as_ref().map(|s| s.id));
                let ([at_end, at_start], changed, raw) = anew(source, heard, loud, gains, (*was)[0].abs().max((*was)[1].abs()), &mut own.0, music);
                let (now, was) = (other(now, at_end), other(was, at_start));
                if raw && let Ok(mut apart) = APART.try_lock() {
                    let ([now, was], starts) = ([&now, &was].map(|g| [g.0[0], g.0[1]]), id.and_then(starter::plays));
                    apart.get_or_insert_with(Apart::new).keep(heard, now, was, starts.is_some());
                    if let Some(part) = starts {
                        starter::hears(part, heard, loud, gains[0].max(gains[1]));
                    }
                }
                return on(voice, channels, if changed { own.0.as_ptr().cast() } else { samples }, group, &now.0, &was.0);
            }
            let kind = source.as_ref().map_or(Other, |s| {
                let about = || {
                    level::forget(s.id);
                    let kind = s.kind();
                    guns::begins(s.id, kind);
                    (kind, samples_are.map_or(0.0, heard::height))
                };
                heard::plays(s.id, s.what, s.wave, gains.map(|g| loud * g), super::RING.got(), about)
            });
            let (gives, movement) = (order::works(), source.as_ref().map_or([1.0; 2], |s| seat::share(s.id, s.what, s.wave, gains)));
            let part = source.as_ref().map_or(1.0, |s| super::small::tames(s.what) * guns::share(s.id));
            let movement = movement.map(|share| share * part);
            if !gives && !ANY.load(Relaxed) && movement == [1.0; 2] && music.is_none() {
                return on(voice, channels, samples, group, now, was);
            }
            let (kind, strengths, _) = by_moment(source.map(|s| s.what), kind, loud * gains[0].max(gains[1]));
            let strengths = music.unwrap_or(strengths);
            let [strength, before] = [0, 1].map(|i| strengths[i] * movement[i]);
            // Attenuation by more important effects. The title interpolates from the gain at the start of the frame to
            // that at its end.
            let [at_end, at_start] = if gives { order::voice(kind, loud * strength * gains[0].max(gains[1])) } else { [1.0; 2] };
            let (now, was) = (other(now, strength * at_end), other(was, before * at_start));
            return on(voice, channels, samples, group, &now.0, &was.0);
        }
        // The level of the voice in the audible groups.
        seat::gives(|| source(voice).map(|s| (s.id, s.what, s.wave)), channels, group, now, was);
        on(voice, channels, samples, group, theirs[0], theirs[1]);
    }
}

/// Peak of a voice's samples. Compared as integers, which have the same order as the magnitudes and are much faster.
fn highest(samples: &[f32; FRAME]) -> f32 {
    f32::from_bits(samples.iter().fold(0, |top, x| top.max(x.abs().to_bits() as i32)) as u32)
}

/// The title reads these with instructions that require this alignment.
#[repr(align(32))]
struct Strengths(Gains);
#[repr(align(32))]
struct Samples([f32; FRAME]);

/// Redirects that call to [`give`]. Returns whether it led to the title's own function before.
///
/// # Safety
///
/// `base` is the mapped title of build 1.0.2.1, and this module stays loaded while the call leads here (unload.rs).
pub(super) unsafe fn hook(base: usize) -> Result<bool, String> {
    let at = base + GIVE_CALL;
    if peek::<[u8; 3]>(at - 3) != Some(BEFORE) {
        return Err("other code before it".into());
    }
    // SAFETY: guaranteed by the caller; the last two bytes of the call lie in one aligned 8-byte word.
    Ok(unsafe { crate::title::divert(at, give as *const () as usize, &GOES) }? == base + GIVE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trigger::group;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree};

    #[test]
    fn a_cutscene_has_no_steps() {
        let of = |kind: Kind| by_moment(Some(What::Bank(35)), kind, 0.1).1;
        let was = ANEW.swap(true, Relaxed);
        let scene = super::super::scenes::tests::a_felt_one();
        assert_eq!((of(Steps), of(Fights)), ([0.0; 2], [strength(Fights); 2]));
        // The other feels keep the title's own.
        ANEW.store(false, Relaxed);
        assert_eq!(of(Steps), [strength(Steps); 2]);
        ANEW.store(true, Relaxed);
        drop(scene);
        assert_eq!(of(Steps), [strength(Steps); 2]);
        ANEW.store(was, Relaxed);
    }

    /// The title's click when the characters' hands meet: its first 45 ms, silent from 70 ms on, once in each hold.
    #[test]
    fn their_hands_meet_with_one_short_click() {
        let step = FRAME as u64;
        crate::hands::holds(None);
        assert_eq!(meets(1000, 0.05), [0.0; 2], "no hands");
        crate::hands::holds(Some(77));
        assert_eq!(meets(2000, 0.001), [0.0; 2], "not yet heard");
        let all: Vec<_> = (0..80).map(|n| meets(50_000 + n * step, 0.05)).collect();
        assert_eq!((all[0], all[7]), ([1.0; 2], [1.0; 2]), "from its very start");
        assert!(all.windows(2).all(|w| w[0][0] == w[1][1] && w[0][0] >= w[1][0]), "without a jump: {all:?}");
        let ends = all.iter().position(|l| l[0] == 0.0).unwrap() as f32 * FRAME as f32 / 48.0;
        assert!((60.0..=70.0).contains(&ends) && all[14..].iter().all(|l| *l == [0.0; 2]), "{ends} ms: no echo");
        // The next hold has a click of its own; after its end there is none.
        crate::hands::holds(Some(78));
        assert_eq!(meets(200_000, 0.05), [1.0; 2]);
        crate::hands::holds(None);
        assert_eq!(meets(200_000 + 30 * step, 0.05), [0.0; 2]);
    }

    #[test]
    fn the_lists_are_in_order() {
        assert!(BANKS.windows(2).all(|w| w[0].0 < w[1].0) && PACKS.windows(2).all(|w| w[0].0 < w[1].0) && PIECES.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!((find(&BANKS, 433), find(&BANKS, 434), find(&PIECES, 0x328D_33CF)), (Some(Shots), None, Some(Crashes)));
        // Each kind has at least one bank.
        for k in (0..KINDS as u8).filter(|&k| k != Other as u8) {
            assert!(BANKS.iter().any(|b| b.1 as u8 == k), "{k}");
        }
    }

    /// With the feel "clear", every listed sound has a level of its own.
    #[test]
    fn every_listed_sound_has_a_level_of_its_own() {
        for (bank, _) in BANKS {
            assert!(level::known(What::Bank(bank.into())), "{bank}");
        }
        for (piece, _) in PIECES {
            assert!(level::known(What::Piece(piece)), "{piece:x}");
        }
        assert!(!level::known(What::Bank(5000)) && !level::known(What::Piece(5000)));
    }

    /// The call and the function in an otherwise empty image, with a voice of each type: the gains that are passed on.
    #[test]
    fn each_kind_has_its_own_strength_in_that_group_only() {
        // SAFETY: memory allocated here, large enough for everything that is written.
        unsafe {
            let base = VirtualAlloc(std::ptr::null(), 0xB07_0000, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) as usize;
            let put = |at: usize, v: usize| (at as *mut usize).write_unaligned(v);
            // Stores r8 (the samples) and the first eight values at rax (now) and rcx (previous frame) in the group;
            // the values are read with moves that require aligned addresses; ret
            let code = [
                0x4D, 0x89, 0x41, 0x40, 0x48, 0x8B, 0x44, 0x24, 0x28, 0x48, 0x8B, 0x4C, 0x24, 0x30, 0xC5, 0xFC, 0x28, 0x00, 0xC5, 0xFC, 0x28, 0x09, 0xC4, 0xC1, 0x7C, 0x11, 0x01, 0xC4, 0xC1, 0x7C, 0x11, 0x49, 0x20, 0xC5, 0xF8, 0x77, 0xC3,
            ];
            std::ptr::copy_nonoverlapping(code.as_ptr(), (base + GIVE) as *mut u8, code.len());
            // sub rsp, 38h; passes on the fifth and the sixth argument; vzeroupper; call; add rsp, 38h; ret
            let calls = [
                0x48, 0x83, 0xEC, 0x38, 0x48, 0x8B, 0x44, 0x24, 0x60, 0x48, 0x89, 0x44, 0x24, 0x20, 0x48, 0x8B, 0x44, 0x24, 0x68, 0x48, 0x89, 0x44, 0x24, 0x28, 0xC5, 0xF8, 0x77, 0xE8, 0xFE, 0x01, 0, 0, 0x48, 0x83, 0xC4,
                0x38, 0xC3,
            ];
            std::ptr::copy_nonoverlapping(calls.as_ptr(), (base + GIVE_CALL - 27) as *mut u8, calls.len());
            let [mixer, groups, sources, slots, holds, voice] = [0x10_0000, 0x11_0000, 0x12_0000, 0x13_0000, 0x14_0000, 0x16_0000].map(|a| base + a);
            for (at, v) in [(MIXER, mixer), (SOURCES, sources), (SLOTS, slots)] {
                put(base + at, v);
            }
            ((base + SOURCE_SIZE) as *mut u32).write_unaligned(0x300);
            ((base + SOURCE_COUNT) as *mut u32).write_unaligned(8);
            ((base + PAD_HAPTICS) as *mut u16).write(2);
            put(mixer + 0x18, groups);
            put(slots + 4 * SLOT_SIZE + 8, holds);
            // The source of the voice: its id, its type, and bank and pack, or the id of the sound.
            let says = |id: i16, sort: u8, bank: u32, pack: u16| {
                ((voice + 0x5F8) as *mut i16).write(id);
                let source = sources + 3 * 0x300;
                ((source + 0x36) as *mut u8).write(sort);
                ((source + 0x68) as *mut i16).write(4);
                ((source + 0x60) as *mut u32).write(bank);
                ((slots + 4 * SLOT_SIZE + 0xA8) as *mut u32).write(bank);
                ((holds + 0x2E) as *mut u16).write(pack);
            };
            let _one = super::super::tests::one();
            BASE.store(base, Relaxed);
            super::super::now_is(super::super::Is::Plays);
            assert_eq!(hook(base), Ok(true));
            let gave = |group: usize| {
                let (mut now, mut was) = (Strengths([0.5; 16]), Strengths([0.25; 16]));
                (now.0[0], was.0[1]) = (1.0, 2.0);
                let call = std::mem::transmute::<usize, GiveFn>(base + GIVE_CALL - 27);
                call(voice, 2, std::ptr::null(), group, &now.0, &was.0);
                ((group as *const [f32; 3]).read(), ((group + 32) as *const [f32; 3]).read())
            };
            let ours = groups + 2 * 0x820;
            let own = ([1.0, 0.5, 0.5], [0.25, 2.0, 0.25]);
            let at = |s: f32| ([s, 0.5 * s, 0.5], [0.25 * s, 2.0 * s, 0.25]);
            let mut strengths = [1.0; KINDS];
            set(strengths, false);
            says(3, 0, 433, 204);
            assert_eq!(gave(ours), own, "all as the title has them");
            for (k, s) in strengths.iter_mut().enumerate() {
                *s = 0.125 * k as f32;
            }
            set(strengths, false);
            let of = |k: Kind| at(0.125 * f32::from(k as u8));
            for (id, sort, bank, pack, is) in [
                (3, 0, 433, 204, Shots),
                (3, 0, 45, 204, Road),
                (3, 0, 35, 204, Steps),
                // Banks of a weapon and of a vehicle that are not listed.
                (3, 0, 5000, 217, Shots),
                (3, 0, 70_000, 215, Engines),
                (3, 0, 5000, 204, Other),
                (3, 3, 0, 0, Engines),
                (3, 4, 0x328D_33CF, 0, Crashes),
                (3, 4, 0x1234_5678, 0, Other),
                (3, 7, 433, 217, Other),
                (-1, 0, 433, 204, Other),
                (8, 0, 433, 204, Other),
            ] {
                says(id, sort, bank, pack);
                assert_eq!((gave(ours), gave(groups)), (of(is), own), "{id} {sort} {bank} {pack}");
            }
            // The strength of a kind of gun: of the one in hand, only for its shots, with this and with the feel "clear".
            guns::tests::unarmed();
            // The source is silent for one frame, so that its sound begins again.
            let pause = || (0..2).for_each(|_| super::super::RING.push(&[0.0; FRAME], &[0.0; FRAME]));
            crate::settings::read_for_tests("haptics_shots_each = on\r\nhaptics_shots_pistols = 50%\r\nhaptics_shots_rifles = off\r\n");
            for (group, by) in [(group::PISTOL, 0.5), (group::RIFLE, 0.0), (group::SHOTGUN, 1.0), (0, 1.0)] {
                crate::title::as_if(false, (7, group), [None; 2]);
                for (all, bank, is) in [(0.25, 433, 0.25 * by), (1.0, 433, by), (0.25, 45, 0.25)] {
                    set([all; KINDS], false);
                    pause();
                    says(3, 0, bank, 204);
                    assert_eq!((gave(ours), gave(groups)), (at(is), own), "{group:#x} {all} {bank}");
                }
                set([1.0; KINDS], true);
                pause();
                says(3, 0, 433, 204);
                let (sounds, ones) = ([0.168; FRAME], Strengths([1.0; 16]));
                std::mem::transmute::<usize, GiveFn>(base + GIVE_CALL - 27)(voice, 2, sounds.as_ptr().cast(), ours, &ones.0, &ones.0);
                assert_eq!([0, 32].map(|at| ((ours + at) as *const [f32; 3]).read()), [[0.25 * by, 0.25 * by, 1.0]; 2], "{group:#x}");
            }
            // Without the raw voices that are kept until the frame is complete.
            *APART.lock().unwrap() = None;
            guns::tests::unarmed();
            crate::settings::reset();
            // An engine during a shot, all strengths at 100%: it is attenuated continuously from frame to frame, in
            // that group only.
            set([1.0; KINDS], false);
            order::set(Some([0, 1, 2, 3, 4, 5, 6, 7, 8]), 1);
            let plays = |group: usize, loud: f32| {
                let (sounds, ones) = ([loud; FRAME], Strengths([1.0; 16]));
                std::mem::transmute::<usize, GiveFn>(base + GIVE_CALL - 27)(voice, 2, sounds.as_ptr().cast(), group, &ones.0, &ones.0);
                ((group as *const [f32; 3]).read(), ((group + 32) as *const [f32; 3]).read())
            };
            let mut ends = 1.0;
            for frame in 0..200 {
                says(3, 3, 0, 0);
                let (now, was) = plays(ours, 0.03);
                assert_eq!((now[0], now[1], now[2], was), (now[1], now[0], 1.0, [ends, ends, 1.0]), "{frame}");
                assert_eq!(plays(groups, 0.03), ([1.0; 3], [1.0; 3]));
                ends = now[0];
                assert!(if frame <= 100 { ends == 1.0 } else { ends < 0.6 }, "{frame}: {ends}");
                if frame >= 100 {
                    says(3, 0, 433, 204);
                    assert_eq!(plays(ours, -0.1), ([1.0; 3], [1.0; 3]), "the shot stays");
                }
                order::frame();
            }
            assert!((0.119..0.121).contains(&ends), "{ends}");
            order::set(None, 1);
            (0..200).for_each(|_| order::frame());
            assert!(!order::works());
            // Feel "clear": the level of each sound times the configured strength, in that group only. Sounds that are
            // replaced by effects of the mod are silent. Of a bump in a vehicle only the low frequencies remain; they
            // are written to a buffer of the mod, not to that of the title.
            let whose = |group: usize| ((group + 64) as *const *const [f32; 2]).read();
            for (all, bank, from, to) in [(1.0, 433, 0.25, 0.25), (0.5, 433, 0.125, 0.125), (1.0, 436, 0.5, 0.5), (1.0, 255, 0.118, 0.119), (1.0, 1618, 0.0, 0.0)] {
                set([all; KINDS], true);
                says(3, 0, bank, 204);
                assert_eq!(plays(groups, 0.168), ([1.0; 3], [1.0; 3]));
                let (now, was) = plays(ours, 0.168);
                assert!((from..=to).contains(&now[0]) && now == [now[0], now[0], 1.0] && was == now, "{bank}: {now:?} {was:?}");
            }
            // Getting into a car: with any feel the door is unchanged and the player's movement is removed; at 100%
            // nothing is removed.
            let gets_in = |wave: u16, [pad, effects]: [f32; 2]| {
                says(3, 0, 40, 204);
                ((sources + 3 * 0x300 + 0x6A) as *mut u16).write(wave);
                let gives = |group: usize, gain: f32| {
                    let (sounds, all) = ([0.1f32; FRAME], Strengths([gain; 16]));
                    std::mem::transmute::<usize, GiveFn>(base + GIVE_CALL - 27)(voice, 2, sounds.as_ptr().cast(), group, &all.0, &all.0);
                    [(group as *const f32).read(), ((group + 32) as *const f32).read()].map(|g| g / gain)
                };
                let each = [(); 4].map(|_| {
                    assert_eq!(gives(groups, effects), [1.0; 2]);
                    let by = gives(ours, pad);
                    super::super::RING.push(&[0.0; FRAME], &[0.0; FRAME]);
                    by
                });
                super::super::RING.push(&[0.0; FRAME], &[0.0; FRAME]);
                each
            };
            for (n, (anew, all)) in (0u16..).zip([(false, 1.0f32), (true, 0.75)]) {
                set([1.0; KINDS], anew);
                let near = |is: [[f32; 2]; 4], to: [[f32; 2]; 4]| is.as_flattened().iter().zip(to.as_flattened()).all(|(a, b)| (a - b * all).abs() < 1e-4);
                let body = if anew { level::BODY_OF_A_CAR } else { 1.0 };
                assert!(near(gets_in(900 + n, [0.075, 0.23]), [[body; 2]; 4]), "the door");
                let (first, then) = (gets_in(910 + n, [0.2, 0.1]), gets_in(910 + n, [0.2, 0.1]));
                assert!(near(first, [[body; 2], [0.0, body], [0.0; 2], [0.0; 2]]) && near(then, [[0.0; 2]; 4]), "{first:?} {then:?}");
                crate::settings::read_for_tests("haptics_seat = 100%");
                assert!(near(gets_in(910 + n, [0.2, 0.1]), [[body; 2]; 4]));
                crate::settings::to_default(crate::settings::HAPTICS_SEAT);
            }
            // A tone of 600 Hz, above the range that is felt: a shot and a blow keep most of their level, the door of a
            // building loses more than 40% of it.
            let goes_on = |bank: u32| {
                // Until nothing is left of the sounds before.
                (0..40).for_each(|_| _ = frame([&[0.0; FRAME]; 2]));
                says(3, 0, bank, 204);
                let sounds: [f32; FRAME] = std::array::from_fn(|i| 0.1 * (std::f32::consts::TAU * 600.0 * i as f32 / 48_000.0).sin());
                let ones = Strengths([1.0; 16]);
                std::mem::transmute::<usize, GiveFn>(base + GIVE_CALL - 27)(voice, 2, sounds.as_ptr().cast(), ours, &ones.0, &ones.0);
                let mixed = sounds.map(|x| x * (ours as *const f32).read());
                highest(&frame([&mixed; 2]).unwrap()[0]) / highest(&mixed)
            };
            let [shot, blow, door] = [433, 436, 255].map(goes_on);
            assert!(shot > 0.8 && blow > 0.8 && door < 0.6, "{shot} {blow} {door}");
            crate::title::drives(true);
            says(3, 0, 45, 204);
            plays(ours, 0.168);
            let (mine, titles) = (whose(ours), { plays(groups, 0.168); whose(groups) });
            assert!(mine != titles && !titles.is_null());
            crate::title::drives(false);
            // The same voice with another feel.
            set(strengths, false);
            assert!(frame([&[0.0; FRAME]; 2]).is_some() && frame([&[0.0; FRAME]; 2]).is_none());
            assert_eq!(gave(ours), of(Road));
            // The mod does not output the haptics: the title's gains are unchanged.
            super::super::now_is(super::super::Is::Off);
            says(3, 0, 433, 204);
            assert_eq!(gave(ours), own);
            assert!(crate::loader::undo());
            assert_eq!((peek::<[u8; 5]>(base + GIVE_CALL), gave(ours)), (Some([0xE8, 0xFE, 0x01, 0, 0]), own));
            // If another mod has redirected the call before, [`give`] forwards to that function. With unknown code
            // nothing is changed.
            const THEIRS: usize = 0x4DB_FFF8;
            std::ptr::copy_nonoverlapping(code.as_ptr(), (base + THEIRS) as *mut u8, code.len());
            ((base + GIVE_CALL + 1) as *mut i32).write_unaligned(THEIRS as i32 - (GIVE_CALL as i32 + 5));
            super::super::now_is(super::super::Is::Plays);
            assert_eq!((hook(base), gave(ours)), (Ok(false), of(Shots)));
            assert!(crate::loader::undo());
            assert_eq!(gave(ours), own);
            ((base + GIVE_CALL - 1) as *mut u8).write(0x90);
            assert!(hook(base).is_err());
            super::super::now_is(super::super::Is::Off);
            BASE.store(0, Relaxed);
            set([1.0; KINDS], false);
            VirtualFree(base as *mut c_void, 0, MEM_RELEASE);
        }
    }
}
