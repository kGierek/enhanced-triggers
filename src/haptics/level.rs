//! Level of each of the title's haptic sounds with the feel "clear" (soft.rs).
//!
//! In the title's mix a crash is a hundred times as loud as a door handle. The older feels have one factor per kind of
//! sound, so that strong sounds always reach the limiter and weak ones are not perceptible. Here each sound has a
//! curve: the level at the actuators for its usual loudness in the title's mix, and an exponent below 1 by which it
//! grows. Strong impacts remain stronger than weak ones, and both are perceptible. The strength set in the menu is
//! applied on top; 100 % is the level given here.
//!
//! Shots, explosions, fights, vehicle doors, starting engines and aircraft bypass the curve and the filter
//! ([`How::Raw`]). Most of the other sounds are within 3 dB of the feel "raw" at their loudest. The levels are based on
//! the response of the controller, measured with its accelerometer: 4.9 m/s² at full scale from 120 Hz on, 13 m/s² at
//! the resonance of 57 Hz.
//!
//! The waveform is not changed. The gain of a voice is determined at its start from the loudness that the title
//! specifies; after that it only decreases, where the voice becomes louder than expected. There is therefore no
//! pumping, and decays are not extended.
//!
//! Some sounds belong to another kind than the one that kinds.rs assigns; this table states the correct one. Some are
//! muted: tyre hiss and the hum of skidding, which are only audible, and those that the mod replaces by an effect of
//! its own.

use std::ptr::null_mut;
use std::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, Ordering::Relaxed};

use super::clicks::{HITS, LIGHTER};
use super::heard::{SOURCES, What};
use super::kinds::{
    KINDS,
    Kind::{self, *},
};
use super::order::{self, FIGHTS, WHEELS};
use super::shape::low_pass;
use super::{FRAME, LOUDER};
use crate::settings::KINDS_ARE;

/// Where a row applies, for sounds with a different meaning on foot and in a vehicle.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Where {
    Anywhere,
    OnFoot,
    Drives,
}
use Where::*;

/// How a sound is rendered.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum How {
    /// With its curve.
    Whole,
    /// A continuous sound. Its peak level decays, as an engine would otherwise remain too weak after its loudest
    /// moment.
    Lasts,
    /// Only the part below [`LOW`]: a knock that is accompanied by a hiss, or a sound that consists of hiss.
    Low,
    /// Unchanged, at the level of the feel "raw": no curve, no filter, and clipping as there (soft.rs).
    Raw,
    /// Muted.
    Not,
}

/// Rendering of a sound.
#[derive(Clone, Copy, Debug)]
struct Sort {
    /// The kind whose strength in the menu applies, and the group for attenuation (order.rs).
    kind: Kind,
    lane: Option<usize>,
    /// Peak level at the actuators (1: full scale) for a peak level of `at` in the title's mix, and the exponent by
    /// which it grows.
    to: f32,
    at: f32,
    power: f32,
    /// Upper limit of the peak level at the actuators.
    most: f32,
    /// Time for which a raw sound keeps its level (s); from then on it is faded out ([`FADES`]).
    lasts: f32,
    how: How,
    /// A sound of a building's door: muted while a kick is felt in its place (fittings.rs).
    door: bool,
    /// The debris of an impact: in a vehicle it is rendered only for a moment after a hard one ([`sheds`]). Otherwise a part
    /// of the body that hangs loose and drags along the road would be felt without a pause.
    debris: bool,
}

const fn sort(kind: Kind, to: f32, at: f32, power: f32) -> Sort {
    Sort { kind, lane: order::lane(kind), to, at, power, most: f32::INFINITY, lasts: f32::INFINITY, how: How::Whole, door: false, debris: false }
}

/// A constant factor `by`, regardless of the level in the title's mix. The factor [`LOUDER`] is applied in addition.
const fn even(kind: Kind, by: f32) -> Sort {
    sort(kind, by * LOUDER, 1.0, 1.0)
}

/// As with the feel "raw" for the kind `was`, up to [`LOUDEST`].
const fn raw(was: Kind) -> Sort {
    even(was, KINDS_ARE[was as usize]).how(How::Raw).most(LOUDEST)
}

/// Upper limit of a sound that is not to exceed the range of the actuators, nor to call for the limiter by itself.
const WHOLE: f32 = 0.95;
/// Upper limit of a raw sound at the actuators (1: full scale), and of raw handling sounds. Everything above 1 is
/// clipped. The highest values of other sounds are 7.7 (a fight) and 3.1 (handling); without a limit the tug of a fish,
/// one of the loudest sounds of the title, reaches 15.4.
const LOUDEST: f32 = 8.0;
const HANDLED: f32 = 3.0;

/// Muted: replaced by an effect of the mod, or not perceptible.
const fn not(kind: Kind) -> Sort {
    Sort { how: How::Not, ..sort(kind, 0.0, 1.0, 1.0) }
}

/// Factor for the doors of vehicles: at the level in the title's mix the door that is opened and shut as the player gets out is
/// hardly stronger than a footstep.
pub(super) const BODY_OF_A_CAR: f32 = 1.7;

/// Speed at which a sound is faded out after its time ([`Sort::lasts`]; dB per second).
const FADES: f32 = 30.0;

/// Below `at` divided by this factor the gain does not increase any further.
const FAINTEST: f32 = 30.0;

impl Sort {
    const fn how(self, how: How) -> Self {
        Self { how, ..self }
    }

    const fn most(self, most: f32) -> Self {
        Self { most, ..self }
    }

    const fn lasts(self, lasts: f32) -> Self {
        Self { lasts, ..self }
    }

    const fn door(self) -> Self {
        Self { door: true, ..self }
    }

    const fn debris(self) -> Self {
        Self { debris: true, ..self }
    }

    const fn times(self, by: f32) -> Self {
        Self { to: self.to * by, ..self }
    }

    const fn with(self, lane: usize) -> Self {
        Self { lane: Some(lane), ..self }
    }

    /// Assigns another kind.
    const fn under(self, kind: Kind) -> Self {
        Self { kind, lane: order::lane(kind), ..self }
    }

    /// Gain of a voice whose peak level in the title's mix is `top`.
    fn by(&self, top: f32) -> f32 {
        if self.how == How::Not {
            return 0.0;
        }
        let top = top.max(self.at / FAINTEST);
        (self.to * (top / self.at).powf(self.power)).min(self.most) / LOUDER / top
    }
}

/// The piece of a crash is also that of the hum of sliding tyres. A crash starts at its peak level (0.023 to 0.98 in
/// the title's mix), the hum starts at 0.001 and rises for a second.
const CRASH: u32 = 0x328D_33CF;
const HUMS: f32 = 0.02;
/// The bank [`HITS`] contains impacts of the player's body in a fall and of thrown objects. The latter consist of hiss:
/// their frequency in the first frame (Hz, heard.rs) is above this value (1000 to 9700, compared to 590 to 810).
const HARD: f32 = 900.0;
/// Debris after a crash. Below this level it belongs to the group of the road for attenuation (order.rs). Otherwise it
/// would attenuate the engine for a third of the driving time, and cover the crash itself.
const RATTLE: u32 = 704;
const QUIET: f32 = 0.06;

/// The title's click for menus, the phone and others. For each step in a list the title plays it twice, 54 ms apart. At
/// seven steps per second this is perceived as a buzz, with peaks of 0.67 and 0.42 of full scale. A step is therefore
/// reduced to one click with this level, further steps of a fast row are attenuated, and the full level returns after a
/// pause. Above the perception threshold (felt.rs): 25 dB for a single step, 23 dB and 21 dB in a row. Weaker clicks
/// are not perceptible.
pub(super) const CLICK: u32 = 0x2601_4BE2;
const STEP: f32 = 0.50;
const ROW: [f32; 2] = [0.8, 0.65];
/// Level of a selection, and of opening and closing: a lower frequency, 29 dB above the threshold. It is distinguished
/// by its frequency in the first frame (Hz): 198 to 246, compared to 312 for a step.
const CHOICE: f32 = 0.45;
const HIGH: f32 = 280.0;
/// From this frequency on (Hz, in the first frame) the piece is not a click: wood or metal that is struck in the world has
/// 790 to 3000, a click 391 at most.
pub(super) const STRUCK: f32 = 500.0;
/// Distance to the last step (ring positions) up to which a click belongs to the same step, up to which it is the next
/// one of a row, and after which the row has ended.
const TWICE: u64 = 4320;
const NEXT: u64 = 12_000;
const OVER: u64 = 24_000;

/// Ring position of the last step or selection, plus 1 (0: none), and its gain (`f32` bits).
static LAST: (AtomicU64, AtomicU32) = (AtomicU64::new(0), AtomicU32::new(0));

/// Gain of a click that starts at ring position `at` with the frequency `hz`, relative to a selection (0: muted).
fn click(at: u64, hz: f32) -> f32 {
    if hz < HIGH {
        row_starts(at);
        return 1.0;
    }
    row_gain(at) * STEP / CHOICE
}

/// Gain of a list step at ring position `at`, relative to a single step: reduced in a fast row, 0 for the second click
/// of the same step. Used for the title's own clicks and for those of menus.rs.
pub(super) fn row_gain(at: u64) -> f32 {
    let last = LAST.0.load(Relaxed);
    let since = if last == 0 { u64::MAX } else { (at + 1).saturating_sub(last) };
    if since < TWICE {
        return 0.0;
    }
    let gain = match get(&LAST.1) {
        _ if since > OVER => 1.0,
        was if since > NEXT => was,
        was => (was * ROW[0]).max(ROW[1]),
    };
    LAST.0.store(at + 1, Relaxed);
    put(&LAST.1, gain);
    gain
}

/// A selection at ring position `at`: the next step starts a new row.
pub(super) fn row_starts(at: u64) {
    LAST.0.store(at + 1, Relaxed);
    put(&LAST.1, 1.0);
}

/// For tests: ends the row.
#[cfg(test)]
pub(super) fn row_ends() {
    LAST.0.store(0, Relaxed);
}

/// The banks and the pieces of each kind of sound. The first matching row applies.
type Row = (Where, &'static [u16], &'static [u32], Sort);
static SORTS: [Row; 56] = [
    // The player's body hits something; falling objects.
    (OnFoot, &[HITS as u16], &[], sort(Falls, 0.50, 0.30, 0.7)),
    (OnFoot, &[RATTLE as u16], &[], sort(Crashes, 1.0, 0.60, 0.7)),
    // The feet touch the ground: a tone of 0.25 s. The other sounds of a landing are sufficient.
    (OnFoot, &[], &[CRASH], not(Falls)),
    (Anywhere, &[], &[CRASH], sort(Crashes, 1.7, 0.95, 0.75)),
    // Shots.
    (Anywhere, &[422, 426, 427, 428, 429, 432, 433, 438, 439, 747, 1620, 1774, 1777, 1784, 1791], &[], SHOTS),
    // Explosions: the blast, its rumble and small flying parts. In the title's mix they go on for up to 2 s, in the grips
    // the blast is over earlier.
    (Anywhere, &[7, 418, 419, 1559, 1622], &[], raw(Explosions).lasts(0.35)),
    // The parts of a vehicle that hit the ground about one second later, in the title's mix nearly as loud as the blast.
    (Anywhere, &[258], &[], raw(Explosions).times(0.35).lasts(0.20)),
    // Smaller parts and the fire, for several seconds after that.
    (Anywhere, &[420, 424], &[], not(Explosions)),
    // Fights: punches and kicks, the movement of the arm before them and the rush of air; struck objects; clothing.
    (Anywhere, &[13, 14, 436, 484, 1631], &[0x03AB_A2BD], raw(Fights)),
    (Anywhere, &[1567, 1624, 1625], &[], raw(Other).under(Fights)),
    (Anywhere, &[252], &[], raw(Jumps).under(Fights)),
    // The player's body on the ground; the feet at a landing; climbing.
    (Anywhere, &[1570, 1572], &[], sort(Falls, 1.05, 0.28, 0.75)),
    (Anywhere, &[35], &[], sort(Steps, 0.42, 0.17, 0.7)),
    (Anywhere, &[16, 1571], &[], sort(Steps, 0.12, 0.02, 0.6)),
    (Anywhere, &[], &[0x554B_6D55, 0x5885_4B02], sort(Steps, 0.11, 0.012, 0.6)),
    // Taking off, and gripping a ledge.
    (Anywhere, &[253, 492], &[], not(Jumps)),
    (Anywhere, &[752], &[], sort(Jumps, 0.11, 0.031, 0.7)),
    // Clicks of handled weapons; drawing and holstering. A magazine, and a bouncing grenade.
    (Anywhere, &[440], &[0x10D3_065E, 0x0DD5_CAD2], raw(Handling).most(HANDLED)),
    (Anywhere, &[9, 10, 11, 423, 1618, 1633], &[], not(Handling)),
    // A lighter. The title's sound is a rumble 2 to 10 dB above the perception threshold, compared to 18 to 20 dB for a
    // footstep; clicks.rs replaces it.
    (Anywhere, &[LIGHTER as u16], &[], not(Handling)),
    // Faint sounds of a fire, which the title gives to the controller while a molotov cocktail is in the hand.
    (Anywhere, &[442], &[], not(Handling)),
    (Anywhere, &[], &[0x3D7A_90FF], sort(Handling, 0.11, 0.012, 0.6)),
    // Strong sounds one or two seconds after the last shot, simultaneous with the clicks of a gun.
    (Anywhere, &[1619], &[0x58E0_C1A4], raw(Other).under(Handling)),
    (Anywhere, &[437, 486, 488, 494, 509], &[], sort(Handling, 0.45, 0.10, 0.8)),
    // Doors of vehicles, and of buildings: wood and metal, glass. A single sound of the latter keeps within the range of the
    // actuators.
    (Anywhere, &[40], &[], raw(Doors).times(BODY_OF_A_CAR)),
    (Anywhere, &[255, 450], &[], sort(Doors, 1.4, 0.80, 0.75).most(WHOLE).door()),
    (Anywhere, &[1610], &[], sort(Water, 0.85, 0.20, 0.85).most(WHOLE).door()),
    // Starter motors, engines that catch, and all sounds of helicopters, planes and boats; a running engine.
    (Anywhere, &[42, 877, 893, 894, 907, 909, 910, 914, 916, 918, 920, 923, 980, 1026, 1027, 1029, 1746, 1763], &[], ENGINES),
    (Anywhere, &[1079], &[], raw(Other).under(Engines)),
    (Anywhere, &[], &[0x0000_0000, 0x0178_927C, 0x8E66_12BF], RUNS),
    // Vehicles and objects that are passed: replaced by passing.rs.
    (Anywhere, &[1060, 1061, 1600, 1601], &[], not(Engines)),
    // Trains, of two kinds: a loud running noise, from far away on. nearby.rs renders the axles instead, close by.
    (Anywhere, &[48, 49], &[], not(Engines)),
    (Anywhere, &[1602], &[], sort(Engines, 0.15, 0.03, 0.8)),
    // Gear changes; bridging the ignition (wires.rs).
    (Anywhere, &[], &[0x0E91_DFE7], sort(Engines, 0.07, 0.015, 0.5)),
    (Anywhere, &[], &[0x2B09_9F7A], sort(Engines, 0.20, 0.10, 0.6)),
    // The suspension, with hiss; exhaust pops, or hiss. All other sounds of the road consist of hiss only.
    (Drives, &[45], &[], sort(Road, 0.60, 0.29, 0.85).how(How::Low)),
    (Drives, &[31], &[], sort(Road, 0.20, 1.0, 0.4).how(How::Low)),
    (Drives, &[39, 529, 605, 884, 885, 886], &[], not(Road)),
    (Anywhere, &[31, 39, 45, 529, 605, 884, 885, 886], &[], sort(Road, 0.41, 0.29, 0.6)),
    (Anywhere, &[], &[0x0838_012B], sort(Road, 1.7, 0.95, 0.75)),
    // Debris after a crash, and objects that are run over; a post, which is stronger; glass.
    (Anywhere, &[257, 532, 576, 670, 692, 697, 701, RATTLE as u16, 706, 707, 709, 711, 712, 718, 753, 1500, 1503, 1561, HITS as u16], &[], RATTLES),
    (Anywhere, &[603], &[], sort(Crashes, 0.40, 0.18, 0.6).debris()),
    (Anywhere, &[1603, 1637, 1638, 1639, 1640], &[], sort(Crashes, 1.1, 0.60, 0.75)),
    // Swimming strokes; under water; all sounds of boats in the water.
    (Anywhere, &[50], &[], sort(Water, 0.70, 0.028, 0.8).most(WHOLE)),
    (Anywhere, &[1078], &[], sort(Water, 1.05, 0.054, 0.8).most(WHOLE)),
    (Drives, &[203, 262, 1582, 1605, 1722], &[0x775D_82F2], sort(Water, 0.85, 0.20, 0.85)),
    (Anywhere, &[203, 262, 1582, 1605, 1722], &[0x775D_82F2], sort(Water, 2.0, 0.20, 0.85).most(WHOLE)),
    // Thunder: thunder.rs renders the sharp claps only.
    (Anywhere, &[269], &[0x6282_8E2A], not(Weather)),
    // The landing with a parachute; the canopy as it opens, and the wind in it.
    (Anywhere, &[505], &[], sort(Parachute, 0.60, 0.11, 0.6).with(FIGHTS)),
    (Anywhere, &[260, 496, 497, 498], &[0x5635_2C1C, 0xE71B_D32A], sort(Parachute, 0.55, 0.54, 0.6)),
    // The phone and the weapon wheel, and the handling sounds in it.
    (Anywhere, &[], &[0x0E15_D162], sort(Phone, 0.30, 0.036, 0.75)),
    (Anywhere, &[], &[CLICK], sort(Phone, 0.60, 0.10, 0.7).most(CHOICE)),
    (Anywhere, &[33], &[], sort(Phone, 0.30, 0.047, 0.75)),
    // The steps in menus; a page that slides in, and a switch in a vehicle; an item used from the weapon wheel.
    (Anywhere, &[451], &[], not(Menus)),
    (Anywhere, &[], &[0x13BB_2756, 0x31FF_1BC8], sort(Menus, 0.50, 0.66, 0.6).most(CHOICE)),
    (Anywhere, &[560, 732, 1628], &[], sort(Menus, 0.35, 0.19, 0.75).most(CHOICE)),
];
const SHOTS: Sort = raw(Shots);
const ENGINES: Sort = raw(Engines);
/// Generated by the title's synthesizer.
const RUNS: Sort = sort(Engines, 0.30, 0.05, 0.95).how(How::Lasts);
const RATTLES: Sort = sort(Crashes, 0.20, 0.08, 0.7).debris();
/// Share of the debris that is rendered now (`f32` bits).
static SHEDS: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

/// From the sound thread: the share of the debris that is rendered now (crash.rs), 0 if debris.rs renders it; on foot always
/// 1.
pub(super) fn sheds(share: f32) {
    put(&SHEDS, share);
}

/// Sounds without a row: by the pack that contains their bank (kinds.rs), otherwise as [`Other`].
static NEW: [Sort; 3] = [SHOTS, ENGINES, sort(Other, 0.25, 0.10, 0.7)];
static MADE: Sort = RUNS;
static RATTLES_ON: Sort = RATTLES.with(WHEELS);
/// Muted sounds of the road, and of a thrown object, which clicks.rs renders.
static NOTHING: [Sort; 2] = [not(Road), not(Handling)];

/// The rendering of a sound with the level `first` and the frequency `hz` in its first frame. `known`: the kind
/// assigned by kinds.rs.
fn find(what: What, known: Kind, first: f32, hz: f32, drives: bool) -> &'static Sort {
    if what == What::Made {
        return &MADE;
    }
    let here = |place: Where| place == Anywhere || drives == (place == Drives);
    let row = SORTS.iter().find(|(place, banks, pieces, _)| {
        here(*place)
            && match what {
                What::Bank(bank) => u16::try_from(bank).is_ok_and(|b| banks.contains(&b)),
                What::Piece(piece) => pieces.contains(&piece),
                What::Made => false,
            }
    });
    match (what, row) {
        (What::Piece(CRASH), _) if drives && first < HUMS => &NOTHING[0],
        (What::Bank(RATTLE), _) if drives && first < QUIET => &RATTLES_ON,
        (What::Bank(HITS), _) if !drives && hz > HARD => &NOTHING[1],
        (What::Piece(CLICK), _) if hz > STRUCK => &RATTLES,
        (_, Some(row)) => &row.3,
        _ => &NEW[match known { Shots => 0, Engines => 1, _ => 2 }],
    }
}

/// Whether an effect of the mod replaces a sound that starts with the level `first`, such as a crash or a fall. Called
/// once for each voice when it begins; the voice is then muted until it ends.
fn instead(what: What, first: f32) -> bool {
    super::cardio::instead(what) || super::wheels::instead(what, first) || super::items::instead(what) || super::menus::instead(what) || super::pried::instead(what) || super::fittings::instead(what) || super::vial::instead(what) || super::wires::wants(what) || super::clicks::instead(what) || super::phone::instead(what) || super::fuel::instead(what) || super::debris::wants(what) && !super::wheels::throws(what)
}

/// State of a voice from one frame of the title's mixer to the next. Used on the mixer thread only.
struct Voice {
    /// Null: the voice began with another feel.
    sort: AtomicPtr<Sort>,
    /// Peak level in the title's mix, as reached or expected; the highest level reached so far; and the gain at the end
    /// of the last frame.
    top: AtomicU32,
    loud: AtomicU32,
    by: AtomicU32,
    /// Additional gain of this voice.
    part: AtomicU32,
    /// Time since the sound reached its level, up to the end of the last frame (s); negative: it has not yet.
    since: AtomicU32,
    /// State of the low-pass filter.
    low: [[AtomicU32; 2]; 2],
}
static VOICES: [Voice; SOURCES] =
    [const { Voice { sort: AtomicPtr::new(null_mut()), top: AtomicU32::new(0), loud: AtomicU32::new(0), by: AtomicU32::new(0), part: AtomicU32::new(0), since: AtomicU32::new(0), low: [const { [const { AtomicU32::new(0) }; 2] }; 2] } }; SOURCES];

/// Usual peak of the samples of a bank's waveform, relative to full scale (observed: 0.5 to 1). Unknown for a piece.
const WAVE: f32 = 0.8;
/// The longest time from the beginning of a sound until it counts as having reached its level, for [`Sort::lasts`] (s).
const REACHES: f32 = 0.25;
/// Time (s) in which the peak level of a continuous sound decays to a third.
const FORGETS: f32 = 2.2;

fn get(of: &AtomicU32) -> f32 {
    f32::from_bits(of.load(Relaxed))
}

fn put(to: &AtomicU32, x: f32) {
    to.store(x.to_bits(), Relaxed);
}

/// The source `id` begins another sound, with the level `first` and the frequency `hz` in this frame. Returns its kind.
pub(super) fn begins(id: u16, what: What, known: Kind, first: f32, hz: f32) -> Kind {
    let drives = crate::title::driving();
    let sort = find(what, known, first, hz, drives);
    let kind = sort.kind;
    let near = if kind == Explosions { super::blasts::gain() } else { 1.0 };
    if kind == Explosions && sort.lasts < f32::INFINITY && near > 0.0 {
        // The rest of a collision does not make a blast weaker.
        super::power::whole(sort.lasts);
    }
    // A thrown object is not a fall of the player.
    let sort = if !std::ptr::eq(sort, &NOTHING[1]) && (instead(what, first) || kind == Shots && super::recoil::takes()) { &NOTHING[0] } else { sort };
    // The flashlight is rendered by small.rs.
    let sort = if super::small::hushed(what, kind) { &NOTHING[1] } else { sort };
    // Replaced by other modules: the title's sounds during an exercise with weights (weights.rs), a tone of the metal
    // detector (small.rs), and the title's sounds of a fishing rod in use (fishing.rs).
    let sort = if super::weights::muted(kind) || super::small::toned(what) || super::fishing::muted(known) || super::fishing::reels(what) { &NOTHING[1] } else { sort };
    if let Some(voice) = VOICES.get(usize::from(id)) {
        voice.sort.store(std::ptr::from_ref(sort).cast_mut(), Relaxed);
        voice.low.as_flattened().iter().chain([&voice.top, &voice.loud, &voice.by]).for_each(|x| x.store(0, Relaxed));
        put(&voice.since, -REACHES);
        let part = super::strokes::edge(kind) * near;
        put(&voice.part, if what == What::Piece(CLICK) && kind == Phone { click(super::RING.got(), hz) } else { part });
    }
    kind
}

/// The source plays a sound that is not rendered by this module.
pub(super) fn forget(id: u16) {
    if let Some(voice) = VOICES.get(usize::from(id)) {
        voice.sort.store(null_mut(), Relaxed);
    }
}

/// Rendering of one frame of a voice.
pub(super) struct Frame {
    pub kind: Kind,
    pub lane: Option<usize>,
    /// Gain at the end and at the start of the frame.
    pub by: [f32; 2],
    /// The samples were replaced.
    pub own: bool,
    /// The sound bypasses the filter.
    pub raw: bool,
    /// The voice has reached its peak level for the first time. Many sounds begin almost silently, with a click up to
    /// 60 ms later.
    pub strikes: bool,
}

/// Low-pass filter, applied twice (cutoff frequency in Hz).
const LOW: [f32; 3] = low_pass(340.0);

impl Voice {
    /// Share of the level at the end of this frame, for a sound that keeps its level for `lasts` seconds; `there`: it has
    /// reached half of its expected level.
    fn fades(&self, lasts: f32, there: bool) -> f32 {
        if lasts == f32::INFINITY {
            return 1.0;
        }
        let since = if there { get(&self.since).max(0.0) } else { get(&self.since) } + FRAME as f32 / 48_000.0;
        put(&self.since, since);
        10f32.powf(-FADES / 20.0 * (since - lasts).max(0.0))
    }

    fn low(&self, samples: &mut [f32; FRAME]) {
        let [b, a1, a2] = LOW;
        let mut kept = self.low.each_ref().map(|l| l.each_ref().map(get));
        for x in samples.iter_mut() {
            for [one, two] in &mut kept {
                let y = b * *x + *one;
                *one = 2.0 * b * *x - a1 * y + *two;
                *two = b * *x - a2 * y;
                *x = y;
            }
        }
        // Denormal numbers would slow down the calculation.
        self.low.as_flattened().iter().zip(kept.as_flattened()).for_each(|(to, x)| put(to, if x.abs() < 1e-12 { 0.0 } else { *x }));
    }
}

/// Processes the next frame of the source `id`: `samples` with the peak `loud`, and the title's gain at the end
/// (`gain`) and at the start of the frame (`before`); `wave`: the sound is from a bank. Changed samples are written to
/// `own`. None: the voice began with another feel.
pub(super) fn step(id: u16, wave: bool, samples: &[f32; FRAME], loud: f32, [gain, before]: [f32; 2], own: &mut [f32; FRAME]) -> Option<Frame> {
    let voice = VOICES.get(usize::from(id))?;
    // SAFETY: the pointer refers to one of the statics above, or is null.
    let sort = unsafe { voice.sort.load(Relaxed).as_ref() }?;
    let (was, heard) = (get(&voice.top), get(&voice.loud));
    let now = loud * gain.max(before);
    let left = if sort.how == How::Lasts { 1.0 - FRAME as f32 / (FORGETS * 48_000.0) } else { 1.0 };
    let top = now.max(if wave { WAVE * gain } else { 0.0 }).max(was * left);
    put(&voice.top, top);
    put(&voice.loud, heard.max(now));
    let strikes = now > 0.0 && now >= 0.5 * top && heard < 0.5 * top;
    let mut frame = Frame { kind: sort.kind, lane: sort.lane, by: [0.0; 2], own: false, raw: sort.how == How::Raw, strikes };
    if sort.how == How::Not {
        return Some(frame);
    }
    if sort.door && super::fittings::kicked() {
        // It ends within this frame.
        frame.by[1] = if was == 0.0 { 0.0 } else { get(&voice.by) };
        put(&voice.by, 0.0);
        return Some(frame);
    }
    if frame.raw {
        // Constant, except where the sound reaches its limit or is faded out: then it changes over the frame.
        let part = get(&voice.part);
        let by = sort.by(top * part) * part * voice.fades(sort.lasts, heard.max(now) >= 0.5 * top);
        frame.by = [by, if was == 0.0 { by } else { get(&voice.by) }];
        put(&voice.by, by);
        return Some(frame);
    }
    let left = match sort.how {
        How::Lasts => get(&RUNNING),
        // Of the debris, as long as it lasts: a sound may begin before the impact is known, and go on for long after it.
        _ if sort.debris && crate::title::driving() => get(&SHEDS),
        _ => 1.0,
    };
    let by = sort.by(top) * left;
    frame.by = [by, if was == 0.0 { by } else { get(&voice.by) }];
    if was > 0.0 && now > 1.1 * was && by > 0.0 {
        // The voice becomes louder than expected. The gain has to be reduced before the new peak, not only at the end
        // of the frame.
        let grows = (gain - before) / FRAME as f32;
        let there = (0u16..).zip(samples).position(|(i, x)| x.abs() * (before + grows * f32::from(i)) > was).unwrap_or(FRAME).max(1);
        for (i, (to, x)) in own.iter_mut().zip(samples).enumerate() {
            let part = i.min(there) as f32 / there as f32;
            *to = x * (frame.by[1] + (by - frame.by[1]) * part) / by;
        }
        (frame.by[1], frame.own) = (by, true);
    }
    if sort.how == How::Low {
        if !frame.own {
            *own = *samples;
        }
        voice.low(own);
        frame.own = true;
    }
    put(&voice.by, by);
    let part = get(&voice.part);
    frame.by = frame.by.map(|by| by * part);
    Some(frame)
}

/// Share of the level that is left of the engine of a road vehicle at its present speed (`f32` bits).
static RUNNING: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

/// Called before each block: the share for a sound of a running engine ([`RUNS`]), which decreases with the speed of the
/// vehicle as the effect of the mod does (revving.rs).
pub(super) fn runs(share: f32) {
    put(&RUNNING, share.clamp(0.0, 1.0));
}

/// For the log, per kind: the number of sounds, and the highest level (`f32` bits; positive values sort alike).
static TOLD: [[AtomicU32; 2]; KINDS] = [const { [const { AtomicU32::new(0) }; 2] }; KINDS];

/// Registers the level of a voice in this frame with all gains applied; `one`: it has just reached its peak.
pub(super) fn tell(kind: Kind, one: bool, loud: f32) {
    if loud > 0.0 {
        let [many, top] = &TOLD[kind as usize];
        many.fetch_add(u32::from(one), Relaxed);
        top.fetch_max(loud.to_bits(), Relaxed);
    }
}

/// Counts and levels since the last call, at the actuators at 100 %. None: nothing was perceptible.
pub(super) fn told() -> Option<String> {
    let each = (0..KINDS as u8).filter_map(|kind| {
        let [many, top] = TOLD[usize::from(kind)].each_ref().map(|t| t.swap(0, Relaxed));
        let top = LOUDER * f32::from_bits(top);
        (top >= 0.01).then(|| format!("{:?} {many}x up to {top:.2}", Kind::of(kind)))
    });
    let each: Vec<_> = each.collect();
    (!each.is_empty()).then(|| format!("the title's own haptics: {}", each.join(", ")))
}

/// Whether the sound has a row of its own (probe.rs).
pub(super) fn known(what: What) -> bool {
    [false, true].iter().all(|&drives| !NEW.iter().any(|new| std::ptr::eq(find(what, Other, 1.0, 100.0, drives), new)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOW: What = What::Bank(436);
    /// A sound with a curve: the door of a building.
    const KNOCK: What = What::Bank(255);
    const CLICKS: What = What::Piece(CLICK);
    /// A sound without an upper limit: the tick of the weapon wheel.
    const TICK: What = What::Piece(0x0E15_D162);
    /// Source ids that no other test uses.
    const ID: u16 = 3000;

    /// Moving through a list at seven steps per second: start of each click (ms), level in the title's mix, and
    /// frequency (Hz). Each step has two clicks; the last one is a selection.
    #[test]
    fn the_steps_through_a_list_remain_separate() {
        let _one = super::super::tests::one();
        LAST.0.store(0, Relaxed);
        let run = [(27, 0.115, 312.0), (81, 0.06, 391.0), (219, 0.115, 312.0), (273, 0.06, 391.0), (358, 0.115, 312.0), (412, 0.06, 391.0), (523, 0.115, 312.0), (577, 0.06, 391.0), (758, 0.099, 224.0)];
        // Another step after a pause of one second, and one that is too late to belong to a row.
        let all: Vec<_> = run.into_iter().chain([(1800, 0.115, 312.0), (2140, 0.115, 312.0)]).collect();
        let (mut out, mut wave) = (vec![0.0f32; all.len()], vec![0.0f32; 2400 * 48]);
        for n in 0..450usize {
            for (i, &(ms, loud, hz)) in all.iter().enumerate() {
                let Some(frame) = n.checked_sub(ms * 48 / FRAME).filter(|f| *f < 3) else { continue };
                // Approximates the title's waveform: a pulse of 7.5 ms with a smooth envelope.
                let samples: [f32; FRAME] = std::array::from_fn(|i| {
                    let t = (frame * FRAME + i) as f32 / 48_000.0;
                    if t < 0.0075 { (std::f32::consts::TAU * 370.0 * t).sin() * (std::f32::consts::PI * t / 0.0075).sin().powi(2) } else { 0.0 }
                });
                let id = ID + 100 + i as u16;
                let top = samples.iter().fold(0.0f32, |t, x| t.max(x.abs()));
                if frame == 0 {
                    begins(id, CLICKS, Phone, top * loud, hz);
                }
                let by = step(id, false, &samples, top, [loud; 2], &mut [0.0; FRAME]).unwrap().by;
                assert_eq!(by[0], by[1]);
                out[i] = out[i].max(top * loud * by[0] * LOUDER);
                wave[n * FRAME..][..FRAME].iter_mut().zip(samples).for_each(|(to, x)| *to += x * loud * by[0] * LOUDER);
            }
            super::super::RING.push(&[0.0; FRAME], &[0.0; FRAME]);
        }
        println!("{out:.3?}");
        let near = |a: f32, b: f32| (a - b).abs() < 0.012;
        assert!([1, 3, 5, 7].iter().all(|&i| out[i] == 0.0), "one click for a step: {out:?}");
        assert!([(0, 0.50), (2, 0.40), (4, 0.325), (6, 0.325), (8, 0.45), (9, 0.50), (10, 0.50)].iter().all(|&(i, is)| near(out[i], is)), "{out:?}");
        let felt = |from: usize, to: usize| super::super::felt::over(&wave[from * 48..to * 48]);
        let [first, second, last] = [felt(10, 100), felt(200, 300), felt(500, 600)];
        println!("{first:.1} {second:.1} {last:.1} dB");
        assert!((24.5..26.0).contains(&first) && second < first - 1.5 && last > 21.0 && last < first - 3.0, "{first} {second} {last}");
        LAST.0.store(0, Relaxed);
    }

    #[test]
    fn each_sound_is_in_one_row() {
        for drives in [false, true] {
            let here: Vec<_> = SORTS.iter().filter(|r| r.0 == if drives { Drives } else { OnFoot }).chain(SORTS.iter().filter(|r| r.0 == Anywhere)).collect();
            let (mut banks, mut pieces) = (std::collections::HashSet::new(), std::collections::HashSet::new());
            // A row for one place precedes the general one, and each sound occurs once per place.
            for (place, b, p, _) in SORTS.iter().filter(|r| r.0 == Anywhere) {
                assert!(b.iter().all(|b| banks.insert(b)) && p.iter().all(|p| pieces.insert(p)), "{place:?} {b:?} {p:?}");
            }
            for (place, b, p, own) in here {
                let ptr = |what| std::ptr::from_ref(find(what, Other, 1.0, 100.0, drives));
                assert!(*place == Anywhere || b.iter().all(|&b| std::ptr::eq(ptr(What::Bank(b.into())), own)) && p.iter().all(|&p| std::ptr::eq(ptr(What::Piece(p)), own)));
            }
        }
        let kind = |what, known, drives| find(what, known, 1.0, 100.0, drives).kind;
        assert_eq!([Shots, Engines, Doors, Phone].map(|known| kind(What::Bank(5000), known, false)), [Shots, Engines, Other, Other], "by its pack, or by nothing");
        assert_eq!((kind(What::Bank(1642), Crashes, false), kind(What::Bank(1642), Crashes, true), kind(What::Made, Other, true)), (Falls, Crashes, Engines));
    }

    /// Each curve is monotonic up to its limit, reaches the specified level, and does not amplify sounds that are much
    /// weaker than usual any further.
    #[test]
    fn a_hard_one_is_harder_than_a_weak_one() {
        for (_, banks, pieces, sort) in SORTS.iter().filter(|r| r.3.how != How::Not && r.3.how != How::Raw) {
            let out = |top: f32| top * sort.by(top) * LOUDER;
            assert!((out(sort.at) / sort.to.min(sort.most) - 1.0).abs() < 1e-4, "{banks:?} {pieces:?}");
            let all: Vec<f32> = (0..200).map(|i| out(sort.at * 1.07f32.powi(i - 150))).collect();
            assert!(all.windows(2).all(|w| w[1] > w[0] || w[0] > 0.999 * sort.most) && all.windows(2).all(|w| w[1] / w[0] < 1.0701), "{banks:?} {pieces:?}");
            assert!((0.3..=1.0).contains(&sort.power) && sort.to < 7.0);
        }
        // The player's body on the ground: a range of 26 dB in the title's mix becomes 19.5 dB.
        let falls = find(What::Bank(1570), Falls, 1.0, 100.0, false);
        let apart = 20.0 * (0.8 * falls.by(0.8) / (0.04 * falls.by(0.04))).log10();
        assert!((19.0..20.0).contains(&apart), "{apart}");
    }

    /// Renders a voice as in `give` (kinds.rs). Returns each sample at the actuators, and the same without the gain of
    /// this module. `gains`: the title's gain at the end of each frame.
    fn played(id: u16, what: What, wave: &[f32], gains: impl Fn(usize) -> f32) -> (Vec<f32>, Vec<f32>) {
        let (mut out, mut raw, mut before) = (vec![], vec![], gains(0));
        for (n, samples) in wave.as_chunks::<FRAME>().0.iter().enumerate() {
            let (loud, gain) = (samples.iter().fold(0.0f32, |t, x| t.max(x.abs())), gains(n));
            if n == 0 {
                begins(id, what, Other, loud * gain, 100.0);
            }
            let mut own = [0.0; FRAME];
            let frame = step(id, matches!(what, What::Bank(_)), samples, loud, [gain, before], &mut own).unwrap();
            for i in 0..FRAME {
                let at = (i + 1) as f32 / FRAME as f32;
                let mixed = before * frame.by[1] + (gain * frame.by[0] - before * frame.by[1]) * at;
                out.push(if frame.own { own[i] } else { samples[i] } * mixed * LOUDER);
                raw.push(samples[i] * (before + (gain - before) * at));
            }
            before = gain;
        }
        (out, raw)
    }

    fn top(of: &[f32]) -> f32 {
        of.iter().fold(0.0, |t, x| t.max(x.abs()))
    }

    fn tone(hz: f32, frames: usize, hull: impl Fn(f32) -> f32) -> Vec<f32> {
        (0..frames * FRAME).map(|i| { let t = i as f32 / 48_000.0; (std::f32::consts::TAU * hz * t).sin() * hull(t) }).collect()
    }

    /// Sounds with [`How::Raw`] have no curve and bypass the filter, regardless of their level.
    #[test]
    fn what_stays_raw_is_as_strong_as_with_the_raw_feel() {
        let whose = |what, known, drives| { let sort = find(what, known, 0.5, 100.0, drives); (sort.kind, sort.how == How::Raw, sort.to / LOUDER) };
        for bank in [427, 433, 1784, 5000] {
            assert_eq!(whose(What::Bank(bank), Shots, false), (Shots, true, 0.25), "{bank}");
        }
        assert_eq!(whose(What::Bank(418), Explosions, false), (Explosions, true, 0.25));
        assert_eq!([whose(What::Bank(1027), Engines, true), whose(What::Bank(877), Engines, true)].map(|w| (w.1, w.2)), [(true, 0.75); 2]);
        // The doors of vehicles are stronger than that.
        let door = whose(What::Bank(40), Doors, true);
        assert!((door.0, door.1) == (Doors, true) && (door.2 / 0.75 - BODY_OF_A_CAR).abs() < 1e-5);
        assert_eq!((whose(What::Bank(1079), Other, true), whose(What::Piece(0x58E0_C1A4), Other, false)), ((Engines, true, 0.25), (Handling, true, 0.25)));
        // The sounds of a fight keep their levels and use the strength for fights.
        assert_eq!([436, 13, 14, 484].map(|bank| whose(What::Bank(bank), Fights, false)), [(Fights, true, 0.5); 4]);
        assert_eq!([whose(What::Piece(0x03AB_A2BD), Fights, false), whose(What::Bank(1624), Other, false), whose(What::Bank(252), Jumps, false)], [(Fights, true, 0.5), (Fights, true, 0.25), (Fights, true, 0.75)]);
        for (k, gain) in [(0, 0.001), (1, 0.05), (2, 2.0)] {
            begins(ID + 6 + k, What::Bank(433), Shots, gain, 100.0);
            for samples in [0.5, 0.9, 0.01] {
                let frame = step(ID + 6 + k, true, &[samples; FRAME], samples, [gain, 0.5 * gain], &mut [0.0; FRAME]).unwrap();
                assert!(frame.raw && !frame.own && frame.by.iter().all(|by| (by - 0.25).abs() < 1e-6), "{gain}: {:?}", frame.by);
            }
        }
        begins(ID + 6, KNOCK, Doors, 0.1, 100.0);
        assert!(!step(ID + 6, true, &[0.5; FRAME], 0.5, [0.2; 2], &mut [0.0; FRAME]).unwrap().raw);
    }

    /// The loudest sounds of the title, such as the tug of a fish (2.05 in its mix), do not exceed the limit; what stays
    /// below it is unchanged. The change of the gain is spread over one frame.
    #[test]
    fn a_raw_sound_has_an_upper_limit() {
        for (_, banks, pieces, sort) in SORTS.iter().filter(|r| r.3.how == How::Raw) {
            let out = |top: f32| top * sort.by(top) * LOUDER;
            let most = if pieces.contains(&0x0DD5_CAD2) { HANDLED } else { LOUDEST };
            assert!((0..60).map(|i| 1.2f32.powi(i - 30)).all(|top| out(top) <= most * 1.0001 && ((out(top) - sort.to * top).abs() < 1e-4 * out(top) || out(top) > 0.999 * most)), "{banks:?} {pieces:?}");
        }
        let (id, what) = (ID + 40, What::Piece(0x0DD5_CAD2));
        begins(id, what, Handling, 0.2, 100.0);
        let by = |loud: f32| step(id, false, &[loud; FRAME], loud, [1.0; 2], &mut [0.0; FRAME]).unwrap().by;
        let (faint, tug, on) = (by(0.2), by(2.05), by(2.05));
        assert!(faint == [0.75; 2] && tug[1] == 0.75 && (tug[0] * 2.05 * LOUDER - HANDLED).abs() < 1e-3 && on == [tug[0]; 2], "{faint:?} {tug:?} {on:?}");
    }

    /// The blast of an explosion is over after less than a second, however long the title's sound goes on. The parts of a
    /// vehicle that land later begin with their own level, a third of that in the title's mix, and are shorter still.
    #[test]
    fn an_explosion_is_over_in_time() {
        let wave = |starts: f32| tone(60.0, 4000, move |t| if t < starts { 0.02 } else { 0.85 * (-(t - starts) / 1.5).exp() });
        let db = |out: &[f32], raw: &[f32], ms: usize| 20.0 * (top(&out[48 * ms..48 * (ms + 50)]) / top(&raw[48 * ms..48 * (ms + 50)]) / (KINDS_ARE[Explosions as usize] * LOUDER)).log10();
        let (out, raw) = played(ID + 41, What::Bank(418), &wave(0.0), |_| 0.25);
        let of = [0, 300, 600, 900, 1300].map(|ms| db(&out, &raw, ms));
        println!("the blast: {of:.1?} dB");
        assert!(of[0].abs() < 0.1 && of[1].abs() < 0.1 && (-9.0..-5.0).contains(&of[2]) && (-18.0..-14.0).contains(&of[3]) && of[4] < -26.0, "{of:?}");
        assert!(out.windows(2).all(|x| (x[1] - x[0]).abs() < 0.02), "no step");
        // A quiet beginning of up to 0.25 s does not count.
        let (out, raw) = played(ID + 42, What::Bank(258), &wave(0.2), |_| 0.25);
        let of = [210, 350, 700, 1000].map(|ms| db(&out, &raw, ms));
        println!("the parts: {of:.1?} dB");
        assert!((of[0] + 9.1).abs() < 0.2 && (of[1] + 9.1).abs() < 0.2 && (-20.0..-15.0).contains(&of[2]) && of[3] < -25.0, "{of:?}");
        // What stays below half of its expected level is faded out too.
        let faint = tone(60.0, 2000, |_| 0.2);
        let (out, raw) = played(ID + 43, What::Bank(419), &faint, |_| 0.25);
        assert!(db(&out, &raw, 1500) < -25.0);
        // The sounds after that are muted, and shots keep their whole length.
        assert_eq!(top(&played(ID + 44, What::Bank(420), &wave(0.0), |_| 0.25).0), 0.0);
        let (out, raw) = played(ID + 45, What::Bank(433), &wave(0.0), |_| 0.25);
        assert!((db(&out, &raw, 0) - db(&out, &raw, 2000)).abs() < 0.1);
    }

    #[test]
    fn the_wave_stays_as_it_is_from_its_very_start() {
        // Rises for 60 ms to the usual peak of a bank's waveforms, then decays.
        let wave = tone(140.0, 60, |t| 0.8 * (t / 0.060).min(1.0) * (-(t - 0.060).max(0.0) / 0.05).exp());
        let (out, raw) = played(ID, KNOCK, &wave, |_| 0.4);
        let by = top(&out) / top(&raw);
        assert!(out.iter().zip(&raw).all(|(o, r)| (o - r * by).abs() < 1e-5), "one strength for all of it");
        assert!((top(&out) / (0.32 * find(KNOCK, Doors, 1.0, 100.0, false).by(0.32) * LOUDER) - 1.0).abs() < 0.03);
    }

    /// A click, followed by one that is ten times as loud.
    #[test]
    fn a_sound_that_gets_louder_is_limited_and_does_not_regain_its_strength() {
        for late in [2000, 2048, 2049, 2130, 2303] {
            let mut wave = tone(300.0, 40, |t| if t < 0.010 { 0.04 } else { 0.0 });
            let loud = tone(170.0, 40, |t| (-t / 0.02).exp());
            wave.iter_mut().skip(late).zip(&loud).for_each(|(x, l)| *x += 0.5 * l);
            // A weaker one during the decay.
            wave.iter_mut().skip(7000).zip(&loud).for_each(|(x, l)| *x += 0.02 * l);
            let (out, raw) = played(ID + 1, TICK, &wave, |_| 0.8);
            let sort = find(TICK, Handling, 1.0, 100.0, false);
            let most = top(&raw) * sort.by(top(&raw)) * LOUDER;
            assert!(top(&out) <= 1.001 * most && top(&out) > 0.98 * most, "{late}: {} {most}", top(&out));
            let by: Vec<f32> = out.iter().zip(&raw).filter(|(_, r)| r.abs() > 1e-4).map(|(o, r)| o / r).collect();
            assert!(by.windows(2).all(|w| w[1] <= 1.001 * w[0]), "{late}: only down");
            // The gain changes without an audible step.
            let jumps = out.windows(2).zip(raw.windows(2)).map(|(o, r)| (o[1] - o[0]).abs() - 1.2 * by[0] * (r[1] - r[0]).abs()).fold(0.0, f32::max);
            assert!(jumps < 0.02, "{late}: {jumps}");
        }
    }

    /// The sound of a running engine follows the speed of the vehicle, without a step. Its start, and all other sounds, do
    /// not.
    #[test]
    fn a_running_engine_is_silent_at_speed() {
        let _one = super::super::tests::one();
        let wave = vec![0.5; 400 * FRAME];
        let of = |what: What| {
            let shares = |n: usize| if let Some(share) = [(0, 1.0), (100, 0.4), (200, 0.0), (300, 1.0)].iter().find(|s| s.0 == n) { runs(share.1) };
            played(ID + 5, what, &wave, |n| { shares(n); 0.05 }).0
        };
        let at = |out: &[f32]| [50, 150, 250, 350].map(|n| out[n * FRAME + 100]);
        for what in [What::Made, What::Piece(0x0178_927C)] {
            let out = of(what);
            let [full, less, none, again] = at(&out);
            assert!(full > 0.1 && (less - 0.4 * full).abs() < 0.01 * full && none == 0.0 && (again - full).abs() < 0.03 * full, "{full} {less} {none} {again}");
            assert!(out.windows(2).skip(FRAME).all(|w| (w[1] - w[0]).abs() < 1.5 * full / FRAME as f32));
        }
        for what in [What::Bank(42), What::Piece(0x0E91_DFE7), KNOCK] {
            let [a, b, c, d] = at(&of(what));
            assert!(a > 0.0 && a == b && b == c && c == d, "{what:?}: {a} {b} {c} {d}");
        }
    }

    #[test]
    fn an_engine_regains_its_level_after_a_loud_moment() {
        let _one = super::super::tests::one();
        let wave = vec![0.5; 4000 * FRAME];
        let (out, _) = played(ID + 2, What::Made, &wave, |n| if (100..200).contains(&n) { 0.4 } else { 0.02 });
        let at = |n: usize| out[n * FRAME + 100];
        assert!(at(210) < 0.9 * at(99) && at(600) < 0.95 * at(99) && at(1500) > 0.99 * at(99), "{} {} {} {}", at(99), at(210), at(600), at(1500));
        assert!(out.windows(2).skip(FRAME * 201).all(|w| (w[1] - w[0]).abs() < 1e-4), "softly");
        // The gain of other sounds stays constant during their decay.
        let (out, _) = played(ID + 2, KNOCK, &wave, |n| if n < 200 { 0.4 } else { 0.02 });
        assert_eq!(out[300 * FRAME], out[3999 * FRAME]);
    }

    #[test]
    fn of_a_bump_only_the_knock_is_left_and_of_tyres_nothing() {
        crate::title::drives(true);
        let mut dice = 7u32;
        let hiss: Vec<f32> = (0..60 * FRAME).map(|_| { dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); 1.6 * (dice as f32 / u32::MAX as f32 - 0.5) }).collect();
        let knock = tone(70.0, 60, |t| 0.8 * (-t / 0.05).exp());
        let bumps = What::Bank(45);
        let [low, rest] = [&knock, &hiss].map(|w| played(ID + 3, bumps, w, |_| 0.2).0);
        assert!((0.20..0.45).contains(&top(&low)) && top(&rest) < 0.3 * top(&low), "{} {}", top(&low), top(&rest));
        assert_eq!(top(&played(ID + 3, What::Bank(885), &knock, |_| 0.2).0), 0.0);
        // The hum of skidding begins at zero, a crash at its peak.
        let hum = tone(100.0, 60, |t| t.min(0.2) * 5.0);
        let blow = tone(100.0, 60, |t| (-t / 0.05).exp());
        let [hums, crash] = [&hum, &blow].map(|w| top(&played(ID + 3, What::Piece(CRASH), w, |_| 0.17).0));
        assert!(hums == 0.0 && (0.35..0.6).contains(&crash), "{hums} {crash}");
        crate::title::drives(false);
        assert_eq!(top(&played(ID + 3, What::Piece(CRASH), &blow, |_| 0.17).0), 0.0, "the player's own feet");
    }

    /// One sound of a building's door stays within the range of the actuators, however loud it is; ordinary ones keep their level.
    #[test]
    fn a_door_of_a_building_does_not_exceed_the_range() {
        let _one = super::super::tests::one();
        let slam = tone(170.0, 40, |t| (-t / 0.03).exp());
        let of = |bank: u32, gain: f32| top(&played(ID + 7, What::Bank(bank), &slam, |_| gain).0);
        for (bank, to, at, power) in [(450, 1.4, 0.80, 0.75), (1610, 0.85, 0.20, 0.85)] {
            let [quiet, usual, loud] = [0.05, 0.15, 1.3].map(|gain| (of(bank, gain), to * (gain / at as f32).powf(power)));
            println!("{bank}: {quiet:.2?} {usual:.2?} {loud:.2?}");
            assert!([quiet, usual].iter().all(|(is, meant)| (is / meant - 1.0).abs() < 0.12) && loud.0 <= 0.96 && loud.1 > 1.5);
        }
    }

    /// The piece of the click is also that of struck wood and metal, which have higher frequencies: these are debris, and do not
    /// count as steps of a list.
    #[test]
    fn what_is_struck_is_no_click() {
        let _one = super::super::tests::one();
        LAST.0.store(0, Relaxed);
        for (drives, hz) in [false, true].into_iter().flat_map(|drives| [790.0, 1403.0, 2959.0].map(|hz| (drives, hz))) {
            let sort = find(CLICKS, Phone, 0.01, hz, drives);
            assert!(sort.kind == Crashes && sort.debris, "{hz}");
        }
        assert_eq!(begins(ID + 60, CLICKS, Phone, 0.01, 1403.0), Crashes);
        assert_eq!((LAST.0.load(Relaxed), get(&VOICES[usize::from(ID + 60)].part)), (0, 1.0));
        for hz in [198.0, 237.0, 246.0, 312.0, 391.0] {
            assert_eq!(find(CLICKS, Phone, 0.1, hz, true).kind, Phone, "{hz}");
        }
        assert_eq!(begins(ID + 60, CLICKS, Phone, 0.1, 312.0), Phone);
        assert!(LAST.0.load(Relaxed) != 0);
        LAST.0.store(0, Relaxed);
    }

    /// The debris of an impact is rendered in a vehicle as crash.rs has it, and on foot always.
    #[test]
    fn debris_is_silent_in_a_vehicle_unless_there_was_an_impact() {
        let _one = super::super::tests::one();
        let rattle = tone(170.0, 40, |t| (-t / 0.03).exp());
        let of = |drives: bool, share: f32, bank: u32| {
            crate::title::drives(drives);
            sheds(share);
            top(&played(ID + 6, What::Bank(bank), &rattle, |_| 0.2).0)
        };
        for bank in [704, 718, 603] {
            let [whole, half, none, on_foot] = [(true, 1.0), (true, 0.5), (true, 0.0), (false, 0.0)].map(|(drives, share)| of(drives, share, bank));
            assert!(whole > 0.1 && (half / whole - 0.5).abs() < 0.02 && none == 0.0 && on_foot > 0.1, "{bank}: {whole} {half} {none} {on_foot}");
        }
        // A bump of the road is none.
        assert_eq!(of(true, 0.0, 45), of(true, 1.0, 45));
        // The share applies for as long as a sound lasts: a part that drags along falls silent, and one whose sound begins just
        // before the impact is known is rendered.
        let drags = tone(170.0, 40, |_| 1.0);
        let goes = |from: f32, to: f32| {
            sheds(from);
            let all = played(ID + 6, What::Bank(704), &drags, |n| { sheds(if n < 20 { from } else { to }); 0.2 }).0;
            [top(&all[..20 * FRAME]), top(&all[22 * FRAME..])]
        };
        let [ends, begins] = [goes(1.0, 0.0), goes(0.0, 1.0)];
        assert!(ends[0] > 0.1 && ends[1] == 0.0 && begins[0] == 0.0 && begins[1] > 0.1, "{ends:?} {begins:?}");
        sheds(1.0);
        crate::title::drives(false);
    }

    #[test]
    fn the_log_line_lists_the_level_of_each_kind() {
        told();
        tell(Shots, true, 0.03);
        tell(Shots, false, 0.042);
        tell(Shots, true, 0.01);
        tell(Doors, true, 0.0002);
        tell(Falls, true, 0.0);
        assert_eq!((told().as_deref(), told()), (Some("the title's own haptics: Shots 2x up to 0.42"), None));
    }

    /// While the flashlight is drawn or put away, the title's handling sounds are muted; other sounds are not affected.
    #[test]
    fn the_titles_haptics_of_the_flashlight_are_muted() {
        let _one = super::super::tests::one();
        let all = |hush: f32| {
            super::super::small::hush(hush);
            [What::Piece(0x0DD5_CAD2), What::Piece(0x10D3_065E), What::Bank(484), BLOW, What::Bank(433)].map(|what| {
                begins(ID + 5, what, Other, 0.1, 100.0);
                step(ID + 5, false, &[0.5; FRAME], 0.5, [0.2; 2], &mut [0.0; FRAME]).unwrap().by[0] > 0.0
            })
        };
        assert_eq!([all(0.0), all(0.5), all(0.0)], [[true; 5], [false, false, false, true, true], [true; 5]]);
    }

    /// A tick of the weapon wheel: 59 ms near silence, then the click.
    #[test]
    fn a_click_is_where_it_is_loud_and_not_where_its_sound_begins() {
        let mut own = [0.0; FRAME];
        let mut strikes = |what: What, louds: &[f32]| -> Vec<usize> {
            begins(ID + 5, what, Other, louds[0] * 0.1, 100.0);
            (0..louds.len()).filter(|&n| step(ID + 5, matches!(what, What::Bank(_)), &[louds[n]; FRAME], louds[n], [0.1; 2], &mut own).unwrap().strikes).collect()
        };
        assert_eq!(strikes(What::Bank(451), &[0.02, 0.02, 0.0, 0.01, 0.06, 0.75, 0.30, 0.8, 0.1]), [5]);
        assert_eq!((strikes(What::Bank(1618), &[0.7, 0.3, 0.9, 0.0]), strikes(BLOW, &[0.0, 0.2, 0.1])), (vec![0], vec![]));
        assert_eq!(strikes(CLICKS, &[0.0, 0.01, 0.0]), [1], "a piece can be anything");
    }

    #[test]
    fn a_voice_that_began_with_another_feel_is_reported() {
        let samples = [0.5; FRAME];
        let mut own = [0.0; FRAME];
        let mut one = |id: u16| step(id, true, &samples, 0.5, [0.1; 2], &mut own).map(|f| (f.kind, f.by[0] > 0.0));
        assert_eq!(one(ID + 4), None);
        begins(ID + 4, BLOW, Fights, 0.05, 100.0);
        assert_eq!(one(ID + 4), Some((Fights, true)));
        forget(ID + 4);
        assert_eq!((one(ID + 4), one(SOURCES as u16)), (None, None));
        // A thrown object, and the player's body.
        begins(ID + 4, What::Bank(HITS), Crashes, 0.05, 2000.0);
        assert_eq!(one(ID + 4), Some((Handling, false)));
        begins(ID + 4, What::Bank(HITS), Crashes, 0.05, 700.0);
        assert_eq!(one(ID + 4), Some((Falls, true)));
        // Replaced by an effect of the mod.
        begins(ID + 4, What::Bank(1618), Handling, 0.05, 100.0);
        assert_eq!(one(ID + 4), Some((Handling, false)));
    }
}
