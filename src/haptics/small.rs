//! Haptics of small events: the switch of a flashlight; thrown objects, as they leave the hand and as they hit something
//! or break; objects that a ped or the player drops; binoculars, cameras and the zoom of a gun's scope; the metal
//! detector; and the phone (phone.rs). The title has no haptics for most of them. small.rs, falls.rs, flies.rs, looks.rs,
//! detector.rs and phone.rs in src/ detect the events, which are rendered here as a few short grains (grain.rs).
//!
//! One event is rendered at a time, and none while a stronger effect masks it, such as a gunshot, a hit on the player
//! or an explosion: the event is omitted, and the rest of an active one is cancelled. A separate check for a fight is
//! not needed.
//!
//! The sound of an event is heard two or three frames of the game after the event (70 to 120 ms). The haptics are
//! delayed accordingly; the delay is measured with the title's own sounds of these events. If the title has haptics for
//! the throw of an object, none are generated.
//!
//! A flashlight has the click of its switch and nothing else: press and release, with rising pitch as the light goes on
//! and with falling pitch as it goes off or the flashlight is put away. The title's own handling haptics are muted
//! while the flashlight is taken out and put away (level.rs and clicks.rs query this). If it is put away with the
//! weapon wheel, the click replaces the wheel's tick.
//!
//! While the zoom ring of a scope is turned, the title plays a thock as it begins to move and as it stops, and a click every 110 to 190 ms
//! between them. Each of these has one dry click at the same time (ticks.rs), so that what is heard and what is felt are one. The detents
//! that looks.rs derives from the zoom of the camera are used only for a scope without such sounds, and its stop at the end of the range
//! makes the last thock a firm one.
//!
//! Single events reach both hands, the hand that acts by 4 to 6 dB more, at 30 dB or more above the perception
//! threshold (felt.rs), and last 25 ms or longer. One-handed clicks of 10 to 20 ms at 28 dB are not noticeable during
//! the game.

use std::sync::atomic::{AtomicU64, Ordering::*};

use super::grain::{Grains, HIGHEST, Shape, Shape::*};
use super::fittings::Side;
use super::heard::{Begun, Reader, What};
use super::kinds::Kind::{self, Handling};
use super::phone::Phone;
pub(crate) use super::phone::RINGTONES;
use super::rain::RATE;
use super::ticks::{Click, For, Ticks, Wave};
use super::{LOUDER, RING};

/// An object that falls to the ground near the player.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Falling {
    /// A phone, a can, a cup.
    Light,
    /// A bottle.
    Glass,
    /// A gun.
    Heavy,
}
const FALLING: [Falling; 3] = [Falling::Light, Falling::Glass, Falling::Heavy];

/// The surface on which it lands.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Onto {
    Hard,
    /// Planks, a wooden floor.
    Hollow,
    /// Earth, grass, snow.
    Soft,
}
const ONTO: [Onto; 3] = [Onto::Hard, Onto::Hollow, Onto::Soft];

/// What something large is made of that falls over.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Made {
    Metal,
    /// Also stone, and what is not known.
    Wood,
    Plastic,
}
const MADE: [Made; 3] = [Made::Metal, Made::Wood, Made::Plastic];

/// What a thrown knife or hatchet hits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Into {
    /// The blade sticks and vibrates.
    Wood,
    /// Stone or metal: the blade bounces off.
    Hard,
    Ground,
    Body,
}
const INTO: [Into; 4] = [Into::Wood, Into::Hard, Into::Ground, Into::Body];

/// Events of binoculars, a camera, the phone's camera or a gun's scope.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Look {
    /// The item is lifted to the eyes, with one contact per side; and it is taken down.
    Lifts,
    Lowers,
    /// The zoom passes a detent; and it reaches its end.
    Turns,
    Stops,
    /// Change of the lens, night vision, or the shutter.
    Clicks,
}
const LOOKS: [Look; 5] = [Look::Lifts, Look::Lowers, Look::Turns, Look::Stops, Look::Clicks];

/// The events.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Does {
    /// A light is switched on or off; and the flashlight is put away.
    Light(bool),
    Stows,
    /// An object leaves the hand: its index, below [`THINGS`], with the flag [`BLADE`] for a blade.
    Throws(u8),
    /// A thrown blade hits something, with a level in fifteenths.
    Sticks(Into, u8),
    /// A thrown blade is picked up.
    Takes,
    /// A thrown or dropped object breaks at this distance from the player (tenths of a metre).
    Breaks(u8),
    /// An object lands on a surface, with a level in fifteenths: one that another ped drops; and one that the player drops
    /// or throws away.
    Falls(Falling, Onto, u8),
    Drops(Falling, Onto, u8),
    /// What the player has eaten or drunk lands in a bin; whether it is hard, a bottle or a can (kitchen.rs).
    Binned(bool),
    /// Something large that the player has knocked over hits the ground, on this side of the player, with a level in fifteenths.
    Topples(Made, Side, u8),
    /// A message arrives.
    Message,
    /// The phone rings with this ringtone (from 1 on); 0: it stops.
    Rings(u8),
    /// Binoculars, a camera or a scope.
    Looks(Look),
    /// A tone of the metal detector, by the interval before it (hundredths of a second).
    Tone(u8),
}
use Does::*;

/// Number of groups with a strength setting of their own, in the order used in settings.rs. The setting of the second one
/// applies to fists.rs and melee.rs; no event here belongs to it.
pub(crate) const SMALL: usize = 6;
const NAMES: [&str; SMALL] = ["flashlight", "fists", "throwing", "phone", "binoculars", "detector"];
/// Number of thrown objects that are distinguished.
pub(crate) const THINGS: usize = 32;
/// Flag of a blade, such as a knife or a hatchet, which slides off the fingers; and the index of the grenade.
pub(crate) const BLADE: u8 = 0x80;
pub(crate) const GRENADES: u8 = 0;

impl Does {
    /// The event as a number from 1 to 65535: its type in the lower byte, its parameter in the upper one.
    fn number(self) -> u64 {
        let of = |which: u64, more: u8| which | u64::from(more) << 8;
        let lands = |what: Falling, on: Onto, strong: u8| what as u8 | (on as u8) << 2 | strong.min(15) << 4;
        match self {
            Light(on) => of(1, on.into()),
            Throws(thing) => of(3, thing),
            Breaks(far) => of(4, far),
            Message => of(5, 0),
            Rings(which) => of(6, which),
            Stows => of(7, 0),
            Falls(what, on, strong) => of(8, lands(what, on, strong)),
            Drops(what, on, strong) => of(13, lands(what, on, strong)),
            Sticks(into, strong) => of(9, into as u8 | strong.min(15) << 4),
            Takes => of(10, 0),
            Looks(what) => of(11, what as u8),
            Tone(interval) => of(12, interval),
            Topples(made, side, strong) => of(14, made as u8 | (side as u8) << 2 | strong.min(15) << 4),
            Binned(hard) => of(15, hard.into()),
        }
    }

    fn of(number: u64) -> Option<Self> {
        let more = (number >> 8) as u8;
        let lands = || Some((*FALLING.get(usize::from(more & 3))?, *ONTO.get(usize::from(more >> 2 & 3))?, more >> 4));
        Some(match number & 0xFF {
            1 => Light(more != 0),
            3 => Throws(more),
            4 => Breaks(more),
            5 => Message,
            6 => Rings(more),
            7 => Stows,
            9 => Sticks(*INTO.get(usize::from(more & 0xF))?, more >> 4),
            10 => Takes,
            11 => Looks(*LOOKS.get(usize::from(more))?),
            12 => Tone(more),
            8 => lands().map(|(what, on, strong)| Falls(what, on, strong))?,
            13 => lands().map(|(what, on, strong)| Drops(what, on, strong))?,
            15 => Binned(more != 0),
            14 => Topples(*MADE.get(usize::from(more & 3))?, Side::at(more >> 2), more >> 4),
            _ => return None,
        })
    }

    /// Index of the strength setting that applies.
    fn whose(self) -> usize {
        match self {
            Light(_) | Stows => 0,
            Throws(_) | Breaks(_) | Falls(..) | Drops(..) | Topples(..) | Sticks(..) | Takes | Binned(_) => 2,
            Message | Rings(_) => 3,
            Looks(_) => 4,
            Tone(_) => 5,
        }
    }

    /// The title's own sounds that can accompany the event on the controller. When the flashlight is put away, this is
    /// the tick of the weapon wheel, if the wheel was used. The same sound occurs while binoculars are used.
    fn own(self) -> &'static [What] {
        match self {
            Throws(_) => &[THROW],
            Sticks(..) => &STRUCK,
            Stows | Looks(_) => &[TICK],
            Tone(_) => &TONES,
            _ => &[],
        }
    }

    /// Whether `sound` is one of them. With the phone's camera, this applies to every sound of the phone and of menus.
    fn has(self, sound: &Begun) -> bool {
        self.own().contains(&sound.what) || matches!(self, Looks(_)) && matches!(sound.kind, Kind::Phone | Kind::Menus)
    }

    /// Time after the event for which it is kept (frames).
    fn lasts(self) -> u64 {
        if self == Stows { TICKS } else { ITS_OWN }
    }
}

/// Events on their way from the script and from the title's threads to the sound thread: the number of the event, and
/// from bit 16 on its time in frames of the title's mixer (`Ring::got`). 0: empty.
static WAITS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Reports an event that happens now. It is omitted if all slots are in use.
pub(crate) fn does(what: Does) {
    does_since(what, 0.0);
}

/// Reports an event that happened `ago` seconds ago.
pub(crate) fn does_since(what: Does, ago: f32) {
    let at = RING.got().saturating_sub((ago * RATE) as u64);
    match what {
        Stows => STOWED.store(at.max(1), Relaxed),
        Looks(Look::Lifts | Look::Lowers) => LIFTED.store(at.max(1), Relaxed),
        Tone(_) => TONED.store(at.max(1), Relaxed),
        Binned(hard) => return super::kitchen::lands(hard, at),
        _ => {}
    }
    let is = what.number() | at << 16;
    let put = |to: &AtomicU64| to.compare_exchange(0, is, Release, Relaxed).is_ok();
    let _ = WAITS.iter().any(put);
}

/// The next reported event, and its time.
fn next() -> Option<(Does, u64)> {
    WAITS.iter().map(|w| if w.load(Relaxed) != 0 { w.swap(0, Acquire) } else { 0 }).find_map(|n| Some((Does::of(n)?, n >> 16)))
}

/// Removes and returns all reported events.
#[cfg(test)]
pub(crate) fn told() -> Vec<Does> {
    std::iter::from_fn(next).map(|t| t.0).collect()
}

/// When the flashlight was last put away (mixer frames; 0: never); and until when the title's handling haptics are
/// muted, as they belong to the flashlight.
static STOWED: AtomicU64 = AtomicU64::new(0);
static HUSH: AtomicU64 = AtomicU64::new(0);
/// When binoculars or a camera were last lifted to the eyes or taken down.
static LIFTED: AtomicU64 = AtomicU64::new(0);

/// When a scope was last in use (mixer frames; 0: never).
static SCOPED: AtomicU64 = AtomicU64::new(0);

/// Called by the script in each frame in which the player looks through the scope of a gun.
pub(crate) fn scoped() {
    SCOPED.store(RING.got().max(1), Relaxed);
}

/// Called by the script: mutes the title's handling haptics for this time from now on (s). 0: ends the muting.
pub(crate) fn hush(seconds: f32) {
    HUSH.store(if seconds > 0.0 { RING.got() + (seconds * RATE) as u64 } else { 0 }, Relaxed);
}

/// For level.rs, when a sound of the title begins: whether it is muted, as it belongs to the flashlight, to a gun that is handled
/// (reload.rs), to a blow that fists.rs renders, to a bump (bump.rs), or to a fishing rod that rod.rs renders. With the
/// flashlight, the swish of an item that is drawn is included; it is not of the kind `Handling`.
pub(super) fn hushed(what: What, kind: Kind) -> bool {
    (kind == Handling || what == AIR) && RING.got() < HUSH.load(Relaxed) || super::reload::muted(kind) || super::fists::muted(what) || super::bump::muted(what) || super::rod::muted(kind)
}

/// Whether the weapon wheel's tick at `at` belongs to putting the flashlight away, or to lifting binoculars or taking
/// them down. These events have haptics of their own, which replace the tick.
pub(super) fn stows(at: u64) -> bool {
    [&STOWED, &LIFTED].into_iter().map(|then| then.load(Relaxed)).any(|then| then != 0 && (then.saturating_sub(ONCE)..then + TICKS).contains(&at))
}

/// When the last tone of the metal detector was started (mixer frames; 0: never).
static TONED: AtomicU64 = AtomicU64::new(0);
/// The title's haptic sounds that can belong to a tone (kinds.rs assigns them to the phone), and the time after the
/// start of a tone within which one of them does: it begins after 52 to 62 ms and is 40 ms long.
const TONES: [What; 3] = [What::Bank(33), What::Piece(0x0E15_D162), What::Piece(0x2601_4BE2)];
const OF_TONE: u64 = 7200;
/// The last sound identified that way, for the diagnostic output.
static TONE_IS: AtomicU64 = AtomicU64::new(0);

/// Whether a haptic sound of the title that plays now belongs to a tone of the metal detector.
pub(super) fn toned(what: What) -> bool {
    let toned = TONED.load(Relaxed);
    let is = toned != 0 && TONES.contains(&what) && RING.got().saturating_sub(toned) < OF_TONE;
    if is {
        TONE_IS.store(what.number() + 1, Relaxed);
    }
    is
}

/// Factor for a haptic sound of the title with the feels that play it unchanged. A tone of the metal detector is ten
/// times as loud as the other sounds of its kind, so that the limiter would act all the time. It is reduced to 40 to
/// 50% of the range, and scaled by its strength setting.
pub(super) fn tames(what: What) -> f32 {
    const TAMED: f32 = 0.12;
    if toned(what) { TAMED * crate::settings::haptics_detector() } else { 1.0 }
}

/// Diagnostic builds: the haptic sound that the title plays with a tone, once identified.
pub(crate) fn tone_is() -> Option<What> {
    TONE_IS.load(Relaxed).checked_sub(1).map(What::of)
}

// Times in frames of the title's mixer.
/// A tick can begin this long before the event to which it belongs.
const ONCE: u64 = 2880;
/// Time after an event within which the title's own sound for it can begin.
const ITS_OWN: u64 = 7680;
/// The tick of the weapon wheel, and the swish of an item that is drawn. The sound with the tick begins 74 to 88 ms
/// after the script reports that an item has been put away, and the tick itself comes 59 ms later. `TICKS`: time after
/// the event within which a tick belongs to it; `WAITS_FOR_IT`: additional delay of the click, during which the sound
/// can begin; `TICKS_BY`: time of the tick after the start of the sound if it is not detected.
const TICK: What = What::Bank(451);
const AIR: What = What::Bank(484);
const TICKS: u64 = 12_000;
const WAITS_FOR_IT: u64 = 1920;
const TICKS_BY: u64 = 4320;
/// If a light is switched off and put away within this time, there is only one click.
const DARK: u64 = 28_800;
/// Delay between an event and the title's own sound, used until it has been measured; and the additional time for which
/// that sound is awaited.
const LATE: f32 = 3360.0;
const LATER: f32 = 960.0;
/// The title's haptics for a throw: a click in the right hand. They exist at least for the grenade.
const THROW: What = What::Piece(0x10D3_065E);
/// The title's sound for a fist or a foot that hits a ped.
#[cfg(test)]
const BLOW: What = What::Bank(436);
/// The title's sounds for thrown objects that hit something, for example an axe (level at the start: 0.28 to 0.32).
/// From the level `ENOUGH` on they are perceptible, and no haptics are generated.
const STRUCK: [What; 4] = [What::Bank(436), What::Bank(14), What::Bank(1483), What::Bank(1627)];
const ENOUGH: f32 = 0.1;

// Levels at 100% (1 is the full scale of the actuators), as described above. The detents of a zoom, which repeat quickly,
// have 29 dB.
/// Side of what the right hand does: the left one gets 0.6 of the level (-4.4 dB).
const MOSTLY_RIGHT: f32 = 0.5;
/// One contact of a switch: frequency of the click and of the low-frequency pulse behind it (Hz), level of the click,
/// and level of the pulse as a share of it.
type Contact = ([f32; 2], f32, f32);
/// A switch: the contacts of its press and of its release, and the time between them (s).
type Switch = ([Contact; 2], f32);
/// The switch of a light as it goes off and on: equally strong, 34 to 36 dB.
const SWITCH: [Switch; 2] = [
    ([([186.0, 96.0], 0.52, 0.50), ([136.0, 78.0], 0.43, 0.60)], 0.052),
    ([([164.0, 84.0], 0.52, 0.55), ([216.0, 134.0], 0.42, 0.45)], 0.046),
];
/// Random variation of the pitch, of the level and of the time between the contacts.
const SWITCHES: [f32; 3] = [0.03, 0.06, 0.06];
/// Delay of the low-frequency pulse after the click (s).
const LATER_BY: f32 = 0.0035;
/// Grains that follow each other: time of each (s), frequency (Hz), shape and level.
type Series = [(f32, f32, Shape, f32)];
/// A throw: rising pitch as the object leaves the fingers.
const FLICK: &Series = &[(0.0, 110.0, Round, 0.29), (0.026, 136.0, Round, 0.37), (0.050, 170.0, Crisp, 0.53)];
/// A blade slides off the fingers: friction, then a dry end.
const SLIPS: &Series = &[(0.0, 146.0, Round, 0.19), (0.021, 184.0, Crisp, 0.35)];
/// A thrown blade hits, by [`INTO`]: frequency of the impact and of the low-frequency pulse behind it (Hz), their
/// shapes and levels.
const STICKS: [([f32; 2], [Shape; 2], [f32; 2]); INTO.len()] =
    [([158.0, 96.0], [Crisp, Round], [0.42, 0.27]), ([246.0, 188.0], [Crisp, Crisp], [0.52, 0.22]), ([106.0, 66.0], [Round, Round], [0.29, 0.14]), ([88.0, 62.0], [Round, Thud], [0.27, 0.16])];
/// After the impact: in wood the blade vibrates, from stone and metal it bounces off. Frequency (Hz), shape, and per
/// grain its time (s) and its level as a share of the impact's.
const TREMBLES: (f32, Shape, &[(f32, f32)]) = (152.0, Long, &[(0.0165, 0.42), (0.0330, 0.20)]);
const BOUNCES: (f32, Shape, &[(f32, f32)]) = (228.0, Crisp, &[(0.0270, 0.45)]);
/// A thrown blade is picked up: its handle meets the palm, then the fingers close.
const GRIPS: Switch = ([([168.0, 100.0], 0.35, 0.50), ([198.0, 122.0], 0.23, 0.45)], 0.030);
/// Binoculars or a camera at the player's eyes: one soft contact per hand, the left one first, the other one after this
/// time (s), and a lower one in both hands as they are taken down. Frequencies (Hz) and level.
const EYES: ([f32; 2], f32, f32) = ([108.0, 88.0], 0.25, 0.058);
const LOWERS: ([f32; 2], f32) = ([88.0, 64.0], 0.25);
const EYES_SIDE: f32 = 0.6;
/// The zoom: a detent (Hz, level), the firm stop at its end (frequency of the impact and of the low-frequency pulse,
/// Hz, level, side), and a switch or a shutter.
const CATCHES: (f32, f32) = (212.0, 0.41);
const ENDS: ([f32; 2], f32, f32) = ([146.0, 70.0], 0.65, 0.35);
const CLICKS: Switch = ([([204.0, 124.0], 0.51, 0.45), ([232.0, 146.0], 0.35, 0.40)], 0.038);
/// The ring of a scope: the bank with its sounds; the waves with a click or a thock, which come 13 to 30 ms after the beginning of the
/// sound; and which of them are thocks. The other waves of the bank are the friction of the ring.
const RINGS: u32 = 425;
const RINGING: [Wave; 9] = [(0, 12), (1, 12), (2, 12), (3, 12), (4, 12), (7, 12), (8, 12), (10, 12), (12, 12)];
const THOCKS: [u16; 2] = [0, 2];
/// Shape, frequency (Hz) and level of a click, of a thock, and of the thock at the end of the range: 31, 29 and 34 dB; and the peak level
/// in the title's mix at which a click and a thock have it. A slowly turned ring is quieter.
const RING_FEELS: [(Shape, f32, f32); 3] = [(Tick, 172.0, 0.35), (Tick, 132.0, 0.21), (Knock, 98.0, 0.23)];
const RING_LOUD: [f32; 2] = [0.027, 0.018];
/// The sounds belong to a scope for this time after its last use, and replace the detents for this time after the last click (frames). After
/// so many detents in a row without a sound, the detents are used.
const SCOPE_ENDS: u64 = 24_000;
const RING_LASTS: u64 = 28_800;
const RINGLESS: u8 = 2;
/// Number of clicks in one block.
const AT_ONCE: usize = 3;
/// A tone of the metal detector: a soft pulse of 70 ms at the resonance of the actuators (Hz), and its level. At short
/// intervals the level decreases to this share, between these two intervals (s), so that the pulses remain separate.
const PULSE: (f32, f32) = (57.0, 0.072);
const DENSE: (f32, [f32; 2]) = (0.75, [0.15, 0.45]);
/// Minimum level of another effect that masks a tone.
const COVERS_A_TONE: f32 = 0.6;
/// Breaking glass: level of the first splinter, duration of all splinters (s), and the distances from the player up to
/// which the level is unchanged and from which on there is none (m).
const SPLINTER: f32 = 0.32;
const SPLINTERS: f32 = 0.115;
pub(crate) const BREAKS_ALL: f32 = 3.0;
pub(crate) const BREAKS_NOTHING: f32 = 20.0;
/// A falling object lands, by [`FALLING`]: frequency of the impact and of the low-frequency pulse behind it (Hz); level
/// of the impact, and level of the pulse as a share of it; then a second impact with its delay (s), its frequency (Hz)
/// and its level as a share of the first one. `LOWER`: factors for pitch and level by [`ONTO`]. On hard ground near the
/// player, the level is 34 to 37 dB.
const LANDS: [([f32; 2], [f32; 2], (f32, f32, f32)); 3] =
    [([215.0, 128.0], [0.570, 0.45], (0.046, 236.0, 0.42)), ([246.0, 170.0], [0.660, 0.20], (0.031, 252.0, 0.50)), ([152.0, 84.0], [0.560, 0.75], (0.037, 208.0, 0.45))];
const LOWER: [(f32, f32); ONTO.len()] = [(1.0, 1.0), (0.76, 0.90), (0.60, 0.41)];
/// Something large falls over, by [`MADE`]: as in [`LANDS`]; the second part is its other end. 37 dB at the highest level, 35 dB for
/// plastic. `LIES_ASIDE`: the side on which it lies, the other hand gets 3 dB less.
const TOPPLES: [([f32; 2], [f32; 2], (f32, f32, f32)); 3] =
    [([232.0, 148.0], [0.810, 0.34], (0.042, 250.0, 0.62)), ([150.0, 98.0], [0.644, 0.50], (0.030, 122.0, 0.40)), ([204.0, 128.0], [0.622, 0.30], (0.0, 0.0, 0.0))];
const LIES_ASIDE: f32 = 0.36;
/// Factor for the level, instead of the one in `LOWER`, for an object that the player drops: 34 to 37 dB on each surface.
const OWN: [f32; ONTO.len()] = [1.15, 1.00, 0.72];
/// Random variation of the pitch of a ring's click; and of the pitch and of the level of the others.
const RING_UNLIKE: f32 = 0.025;
const UNLIKE: f32 = 0.08;
const STRONGER: f32 = 0.15;

/// An effect this many times as strong as an event masks it. The edge of a hit is never masked, as it accompanies the
/// hit.
const COVERS: f32 = 1.5;
/// The same for the switch of a light. The click confirms an action of the player, so only a gunshot or a similar
/// effect at 0.8 or more masks it.
const COVERS_A_SWITCH: f32 = 1.6;
/// Time constant with which the detected level of the other effects decays (s). It bridges the gaps between two waves.
const FORGETS: f32 = 0.030;

/// A reported event and its time, the title's own sound for it once that has begun, and whether it is still to be
/// rendered.
#[derive(Clone, Copy)]
struct Told {
    what: Does,
    at: u64,
    own: Option<Begun>,
    comes: bool,
}
/// Maximum number of events kept at the same time; further ones are omitted.
const MOST: usize = 6;

/// Renders the events. Used on the sound thread.
pub(super) struct Small {
    grains: Grains,
    phone: Phone,
    /// The title's own sounds; the events reported recently; the measured delay between an event and the title's sound
    /// (frames; None: not measured yet); and the thrown objects for which the title has haptics, one bit each.
    heard: Reader,
    told: [Option<Told>; MOST],
    late: Option<f32>,
    has: u32,
    /// The ring of a scope: the clicks in its sounds, the time of the last one, and the number of detents without a sound since then.
    ring: Ticks,
    rang: u64,
    ringless: u8,
    /// Current level of the other effects.
    felt: f32,
    /// Level from which on another effect masks the active event, and the remaining length of the event (frames).
    covers: f32,
    left: usize,
    /// When a light was last switched off (mixer frames).
    dark: u64,
    /// Statistics: the number of events rendered per group, and the number of events masked by a stronger effect.
    came: [u32; SMALL],
    covered: u32,
    /// Diagnostic builds: number of lines written.
    lines: u32,
}

/// The grains of an object as it leaves the hand.
fn thrown(thing: u8) -> &'static Series {
    if thing & BLADE != 0 { SLIPS } else { FLICK }
}

impl Small {
    pub(super) fn new(seed: u64) -> Self {
        // Discards events that were reported while no haptics were playing.
        while next().is_some() {}
        Self { grains: Grains::new(seed), phone: Phone::new(seed.rotate_left(9)), heard: Reader::new(), told: [None; MOST], late: None, has: 1 << GRENADES, ring: Ticks::new(For::Scope), rang: 0, ringless: 0, felt: 0.0, covers: 0.0, left: 0, dark: 0, came: [0; SMALL], covered: 0, lines: 0 }
    }

    /// Called before each block. `from`: the title's mixer frame of its first sample; `block`: the title's haptics in
    /// it; `beside`: level of the other clicks; `shares`: the configured strengths, None: not available with the
    /// current feel.
    pub(super) fn hears(&mut self, from: u64, block: &[[f32; 2]], beside: f32, shares: Option<[f32; SMALL]>) {
        let top = block.as_flattened().iter().fold(0.0f32, |top, x| top.max(x.abs()));
        self.felt = (top * LOUDER).max(beside).max(self.felt * (-(block.len() as f32) / (FORGETS * RATE)).exp());
        if self.left > 0 && self.felt > self.covers {
            self.grains.call_off();
            self.left = 0;
        }
        while let Some((what, at)) = next() {
            // Switched off, or not available with the current feel.
            if shares.is_none_or(|s| s[what.whose()] <= 0.0) {
                continue;
            }
            let heard = at + self.late.unwrap_or(LATE) as u64;
            match what {
                Message => self.phone.message(at, heard),
                Rings(which) => self.phone.rings(usize::from(which).checked_sub(1), at, heard),
                // The light was switched off shortly before.
                Stows if self.dark != 0 && at.saturating_sub(self.dark) < DARK => continue,
                _ => {
                    if what == Stows {
                        // The light goes off because the flashlight is put away.
                        self.told.iter_mut().filter(|t| t.is_some_and(|t| t.comes && t.what == Light(false))).for_each(|t| *t = None);
                    }
                    if let Some(to) = self.told.iter_mut().find(|t| t.is_none()) {
                        *to = Some(Told { what, at, own: None, comes: true });
                    }
                    continue;
                }
            }
            self.came[what.whose()] += u32::from(what != Rings(0));
        }
        self.phone.hears(from, block.len(), self.felt, shares.map_or(0.0, |s| s[Message.whose()]));
        for sound in self.heard.by_ref() {
            let its = |t: &&mut Told| t.own.is_none() && t.what.has(&sound) && (t.at..t.at + ITS_OWN).contains(&sound.at);
            if let Some(t) = self.told.iter_mut().flatten().find(its) {
                // These sounds have delays of their own, which do not apply to other events.
                if !matches!(t.what, Stows | Looks(_) | Tone(_)) {
                    let (late, is) = (self.late, (sound.at - t.at) as f32);
                    self.late = Some(late.map_or(is, |late| late + 0.3 * (is - late)));
                }
                t.own = Some(sound);
                if let Throws(thing) = t.what {
                    self.has |= 1u32.checked_shl((thing & !BLADE).into()).unwrap_or(0);
                }
            }
        }
        self.rings(from, block.len(), shares.map_or(0.0, |s| s[Looks(Look::Turns).whose()]));
        let until = from + block.len() as u64;
        for i in 0..MOST {
            let Some(mut t) = self.told[i] else { continue };
            let due = self.due(&t);
            if t.comes && due < until {
                t.comes = false;
                self.begin(&t, due.saturating_sub(from) as f32 / RATE, shares.map_or(0.0, |s| s[t.what.whose()]));
            }
            self.told[i] = Some(t).filter(|t| until < t.at + t.what.lasts());
        }
        self.left = self.left.saturating_sub(block.len());
    }

    /// Renders the ring of a scope as it sounds, `share` times as strong as at 100%.
    fn rings(&mut self, from: u64, frames: usize, share: f32) {
        let used = SCOPED.load(Relaxed);
        let is = share > 0.0 && used != 0 && from < used + SCOPE_ENDS;
        let (mut clicks, mut n) = ([None; AT_ONCE], 0);
        self.ring.hears(is.then_some(RINGS), &RINGING, from, frames, |click| {
            if let Some(to) = clicks.get_mut(n) {
                (*to, n) = (Some(click), n + 1);
            }
        });
        for Click { wave, after, loud } in clicks.into_iter().flatten() {
            (self.rang, self.ringless) = (from + after, 0);
            let thock = THOCKS.contains(&wave);
            // The script has reported the end of the range, but its own stop is not due yet.
            let ends = thock && self.told.iter_mut().flatten().filter(|t| t.comes && t.what == Looks(Look::Stops)).map(|t| t.comes = false).count() > 0;
            let (shape, hz, level) = RING_FEELS[if ends { 2 } else { usize::from(thock) }];
            let part = if ends { 1.0 } else { (loud / RING_LOUD[usize::from(thock)]).sqrt().clamp(0.55, 1.15) };
            let level = share * level * part;
            if self.felt > level * COVERS {
                self.covered += 1;
                continue;
            }
            self.came[Looks(Look::Turns).whose()] += 1;
            let hz = hz * self.grains.unlike(RING_UNLIKE);
            self.grains.hit(after as f32 / RATE, hz, shape, level, MOSTLY_RIGHT);
            (self.covers, self.left) = (level * COVERS, self.left.max(after as usize + 480));
        }
    }

    /// Whether the ring of the scope is heard, instead of which a detent or a stop at the time `at` would be felt.
    fn rung(&mut self, at: u64) -> bool {
        let used = SCOPED.load(Relaxed);
        if used == 0 || at >= used + SCOPE_ENDS {
            return false;
        }
        if at < self.rang + RING_LASTS {
            return true;
        }
        self.ringless = self.ringless.saturating_add(1);
        self.ringless <= RINGLESS
    }

    /// When the event is to be rendered: together with the title's own sound for it, or when that would begin.
    fn due(&self, t: &Told) -> u64 {
        let usual = t.at + self.late.unwrap_or(LATE) as u64;
        match t.own {
            _ if t.what.own().is_empty() => usual,
            None if t.what == Stows => usual + WAITS_FOR_IT,
            // At the tick itself, not at the start of the sound.
            Some(tick) if t.what == Stows => tick.struck().unwrap_or(tick.at + TICKS_BY),
            None => usual + LATER as u64,
            Some(own) => own.at.min(usual + LATER as u64),
        }
    }

    /// Renders an event that begins in `after` seconds, `share` times as strong as at 100%.
    fn begin(&mut self, t: &Told, after: f32, share: f32) {
        let what = t.what;
        if matches!(what, Looks(Look::Turns | Look::Stops)) && self.rung(self.due(t)) {
            return;
        }
        let by = share
            * match (what, t.own) {
                // The title has haptics of its own.
                (Throws(_), Some(_)) => 0.0,
                (Throws(thing), _) if self.has.checked_shr((thing & !BLADE).into()).unwrap_or(0) & 1 != 0 => 0.0,
                (Breaks(far), _) => ((BREAKS_NOTHING - f32::from(far) / 10.0) / (BREAKS_NOTHING - BREAKS_ALL)).clamp(0.0, 1.0),
                (Falls(_, on, strong), _) => LOWER[on as usize].1 * f32::from(strong) / 15.0,
                (Drops(_, on, strong), _) => OWN[on as usize] * f32::from(strong) / 15.0,
                (Sticks(..), Some(own)) if own.loud().into_iter().any(|loud| loud >= ENOUGH) => 0.0,
                (Sticks(_, strong) | Topples(.., strong), _) => f32::from(strong) / 15.0,
                // The title's own tick is played. When the item is lifted or taken down, that tick is muted instead
                // (clicks.rs).
                (Looks(Look::Turns | Look::Stops | Look::Clicks), Some(_)) => 0.0,
                _ => 1.0,
            };
        let loud = by
            * match what {
                Light(on) => SWITCH[usize::from(on)].0[0].1,
                Stows => SWITCH[0].0[0].1,
                Throws(thing) => thrown(thing).iter().fold(0.0, |top: f32, grain| top.max(grain.3)),
                Sticks(into, _) => STICKS[into as usize].2[0],
                Takes => GRIPS.0[0].1,
                Breaks(_) => SPLINTER,
                Falls(what, ..) | Drops(what, ..) => LANDS[what as usize].1[0],
                Topples(made, ..) => TOPPLES[made as usize].1[0],
                Looks(Look::Lifts) => EYES.1,
                Looks(Look::Lowers) => LOWERS.1,
                Looks(Look::Turns) => CATCHES.1,
                Looks(Look::Stops) => ENDS.1,
                Looks(Look::Clicks) => CLICKS.0[0].1,
                Tone(interval) => {
                    let (least, [from, to]) = DENSE;
                    PULSE.1 * (least + (1.0 - least) * ((f32::from(interval) / 100.0 - from) / (to - from)).clamp(0.0, 1.0))
                }
                Message | Rings(_) | Binned(_) => 0.0,
            };
        // No level, or another event is active: only the events of binoculars that end a zoom replace it.
        let over = matches!(what, Looks(Look::Stops | Look::Clicks | Look::Lowers));
        if !(loud > 0.0) || self.left > 0 && !over {
            return self.logs(t, share, if loud > 0.0 { "omitted, another event is active" } else { "omitted, level 0 or the title has its own" });
        }
        let covers = match what {
            Light(_) | Stows => loud * COVERS_A_SWITCH,
            Tone(_) => COVERS_A_TONE,
            _ => loud * COVERS,
        };
        if self.felt > covers {
            self.covered += 1;
            return self.logs(t, share, "omitted, masked by a stronger effect");
        }
        self.came[what.whose()] += 1;
        if what == Light(false) {
            self.dark = t.at.max(1);
        }
        self.grains.call_off();
        let long = match what {
            Light(on) => self.switch(SWITCH[usize::from(on)], after, by),
            Stows => self.switch(SWITCH[0], after, by),
            Throws(thing) => self.series(thrown(thing), after, by),
            Sticks(into, _) => self.sticks(into, after, by),
            Takes => self.switch(GRIPS, after, by),
            Breaks(_) => {
                self.splinters(after, SPLINTER * by, SPLINTERS);
                SPLINTERS
            }
            Falls(what, on, _) => self.lands(what, on, on != Onto::Soft, after, loud),
            Drops(what, on, _) => self.lands(what, on, true, after, loud),
            Topples(made, side, _) => self.topples(made, side, after, loud),
            Looks(Look::Clicks) => self.switch(CLICKS, after, by),
            Looks(what) => self.looks(what, after, loud),
            // All tones are identical, as in the game.
            Tone(_) => {
                self.grains.hit(after, PULSE.0, Swell, loud, 0.0);
                0.070
            }
            Message | Rings(_) | Binned(_) => 0.0,
        };
        (self.covers, self.left) = (covers, ((after + long) * RATE) as usize);
        self.logs(t, share, "given");
    }

    /// Diagnostic builds: reports each event, except for those that repeat quickly.
    fn logs(&mut self, t: &Told, share: f32, became: &str) {
        let switch = matches!(t.what, Light(_) | Stows);
        if super::measure::ON && (switch || self.lines < 300 && !matches!(t.what, Tone(_) | Looks(Look::Turns))) {
            self.lines += 1;
            let begins = 1000.0 * self.due(t).saturating_sub(t.at) as f32 / RATE;
            let [left, right] = self.grains.levels();
            tracing::info!("TEST small: {:?}: {became}; due {begins:.0} ms after the event, level {left:.2} left, {right:.2} right, strength {:.0}%, other effects {:.2}", t.what, 100.0 * share, self.felt);
        }
    }

    /// Schedules a grain with random variation.
    fn one(&mut self, after: f32, hz: f32, shape: Shape, loud: f32, side: f32) {
        let (hz, loud) = (hz * self.grains.unlike(UNLIKE), loud * self.grains.unlike(STRONGER));
        self.grains.hit(after, hz, shape, loud, side);
    }

    /// Schedules the press and the release of a switch, `by` times as strong as at 100%. Returns the total length (s).
    fn switch(&mut self, (contacts, apart): Switch, after: f32, by: f32) -> f32 {
        let [hz, by, apart] = [(1.0, SWITCHES[0]), (by, SWITCHES[1]), (apart, SWITCHES[2])].map(|(x, part)| x * self.grains.unlike(part));
        for (at, ([click, pulse], loud, part)) in [after, after + apart].into_iter().zip(contacts) {
            let loud = by * loud;
            self.grains.strike(at, (click * hz, Crisp, loud), (pulse * hz, Round, part * loud), LATER_BY, MOSTLY_RIGHT);
        }
        apart + 0.020
    }

    /// Schedules the haptics of binoculars or a camera. Returns the total length (s).
    fn looks(&mut self, what: Look, after: f32, loud: f32) -> f32 {
        let (high, loud) = (self.grains.unlike(UNLIKE), loud * self.grains.unlike(STRONGER));
        let two = |[touch, weight]: [f32; 2], shape: Shape, part: f32| ((touch * high, shape, loud), (weight * high, shape, part * loud));
        match what {
            // The left hand first.
            Look::Lifts => {
                let ((one, less), then) = (two(EYES.0, Round, 0.5), EYES.2 * self.grains.unlike(0.12));
                self.grains.strike(after, one, less, LATER_BY, -EYES_SIDE);
                let other = self.grains.unlike(0.1);
                self.grains.strike(after + then, (one.0 * other, one.1, one.2 * other), less, LATER_BY, EYES_SIDE);
                then + 0.030
            }
            Look::Lowers => {
                let (one, less) = two(LOWERS.0, Round, 0.5);
                self.grains.strike(after, one, less, LATER_BY, 0.0);
                0.030
            }
            Look::Turns => {
                self.grains.hit(after, CATCHES.0 * high, Crisp, loud, MOSTLY_RIGHT);
                0.007
            }
            Look::Stops => {
                let (knock, (hz, _, weight)) = two(ENDS.0, Crisp, 0.6);
                self.grains.strike(after, knock, (hz, Round, weight), LATER_BY, ENDS.2);
                0.025
            }
            // A switch, see `begin`.
            Look::Clicks => 0.0,
        }
    }

    /// Schedules the grains of an object that leaves the right hand, `by` times as strong as at 100%. Returns the total
    /// length (s).
    fn series(&mut self, grains: &Series, after: f32, by: f32) -> f32 {
        // The speed of a throw and its pitch vary.
        let (quick, hz) = (self.grains.unlike(0.15), self.grains.unlike(UNLIKE));
        for &(then, high, shape, loud) in grains {
            let loud = loud * by * self.grains.unlike(STRONGER);
            self.grains.hit(after + then * quick, high * hz, shape, loud, MOSTLY_RIGHT);
        }
        grains.last().map_or(0.0, |last| last.0) + 0.015
    }

    /// Schedules splinters of glass: clicks at random intervals and with random sides, whose level decreases over
    /// `long` seconds.
    fn splinters(&mut self, after: f32, loud: f32, long: f32) {
        let mut then = 0.0;
        while then < long - 0.010 {
            let (hz, side) = (185.0 + 45.0 * self.grains.dice.roll(), 1.6 * self.grains.dice.roll() - 0.8);
            self.one(after + then, hz, Crisp, loud * (1.0 - 0.75 * then / long), side);
            then += 0.013 + 0.018 * self.grains.dice.roll();
        }
    }

    /// Schedules the impact of a thrown blade, `by` times as strong as near the player. Returns the total length (s).
    fn sticks(&mut self, into: Into, after: f32, by: f32) -> f32 {
        let (hz, shapes, louds) = STICKS[into as usize];
        let (high, by) = (self.grains.unlike(UNLIKE), by * self.grains.unlike(STRONGER));
        let [knock, weight] = [0, 1].map(|i| (hz[i] * high, shapes[i], louds[i] * by));
        self.grains.strike(after, knock, weight, LATER_BY, 0.0);
        let (hz, shape, rest) = match into {
            Into::Wood => TREMBLES,
            Into::Hard => BOUNCES,
            Into::Ground | Into::Body => return 0.036,
        };
        for &(then, part) in rest {
            self.one(after + then, hz, shape, part * knock.2, 0.0);
        }
        rest.last().map_or(0.0, |last| last.0) + 0.017
    }

    /// Schedules the landing of a small object in both hands: an impact on one edge, then a second one if `twice`, which
    /// an object of another ped does not have on a soft surface. Returns the total length (s).
    fn lands(&mut self, what: Falling, on: Onto, twice: bool, after: f32, loud: f32) -> f32 {
        let (hz, [_, heavy], (then, rest, part)) = LANDS[what as usize];
        let lower = LOWER[on as usize].0 * self.grains.unlike(UNLIKE);
        let loud = loud * self.grains.unlike(STRONGER);
        let [tick, weight] = hz.map(|hz| hz * lower);
        let shape = if on == Onto::Soft { Round } else { Crisp };
        self.grains.strike(after, (tick, shape, loud), (weight, shape, heavy * loud), LATER_BY, 0.0);
        if !twice {
            return 0.020;
        }
        let then = then * self.grains.unlike(0.2);
        self.one(after + then, rest * lower, shape, part * loud, 0.0);
        then + 0.010
    }

    /// Schedules the impact of something large that falls over. Returns the total length (s).
    fn topples(&mut self, made: Made, side: Side, after: f32, loud: f32) -> f32 {
        let (hz, [_, heavy], (then, other, part)) = TOPPLES[made as usize];
        let (high, loud, side) = (self.grains.unlike(UNLIKE), loud * self.grains.unlike(0.5 * STRONGER), LIES_ASIDE * side.place());
        let [tick, weight] = hz.map(|hz| hz * high);
        self.grains.strike(after, (tick, Crisp, loud), (weight, Crisp, heavy * loud), LATER_BY, side);
        if part > 0.0 {
            let then = then * self.grains.unlike(0.15);
            self.one(after + then, other * high, Crisp, part * loud, side);
        }
        then + 0.014
    }

    /// Adds the haptics to a part of the block and returns the highest level that is due soon (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        // Limited, as the sum of the grains exceeds full scale at a strength of 300%.
        self.grains.blend(to);
        (self.grains.soon(super::order::AHEAD).min(HIGHEST) / LOUDER).max(self.phone.add(to))
    }

    /// Statistics since the last call. None: no events.
    pub(super) fn told(&mut self) -> Option<String> {
        let (came, covered) = (std::mem::take(&mut self.came), std::mem::take(&mut self.covered));
        let each: Vec<String> = came.iter().zip(NAMES).filter(|(n, _)| **n > 0).map(|(n, name)| format!("{name} {n}x")).collect();
        let not = (covered > 0).then(|| format!("{covered} not, beside something stronger"));
        let all: Vec<String> = each.into_iter().chain(not).collect();
        (!all.is_empty()).then(|| format!("small things: {}", all.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{FRAME, heard, kinds::Kind};

    const ALL: Option<[f32; SMALL]> = Some([1.0; SMALL]);
    /// Source numbers that no other test uses.
    const ID: u16 = 3200;
    /// Delay of the rendered block relative to the title's mixer (mixer frames); and the number of the frame in which
    /// an event is rendered while the title's delay has not been measured.
    const LAG: usize = 3;
    const DUE: usize = LATE as usize / FRAME + LAG - 1;

    /// The title's mixer and the sound thread, for exclusive use by one test.
    struct Pad {
        small: Small,
        _one: std::sync::MutexGuard<'static, ()>,
    }

    impl Pad {
        fn new() -> Self {
            let one = super::super::tests::one();
            // The mixer has been running for a while.
            (0..400).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
            Self { small: Small::new(5), _one: one }
        }

        /// Runs for `frames` mixer frames and returns the signal at the actuators. `title`: level of the title's
        /// haptics in each frame; `sounds`: the title's sounds that begin, each with its frame, its identification and
        /// its level.
        fn with(&mut self, frames: usize, shares: Option<[f32; SMALL]>, title: impl Fn(usize) -> f32, sounds: &[(usize, What, f32)]) -> Vec<[f32; 2]> {
            let mut all = Vec::new();
            for n in 0..frames {
                for (id, &(_, what, loud)) in (ID..).zip(sounds).filter(|(_, s)| s.0 == n) {
                    heard::plays(id, what, n as u32, [loud; 2], RING.got(), || (Kind::Fights, 200.0));
                }
                RING.push(&[0.0; FRAME], &[0.0; FRAME]);
                self.small.hears(RING.got() - (LAG * FRAME) as u64, &[[title(n) / LOUDER; 2]; FRAME], 0.0, shares);
                let mut block = [[0.0; 2]; FRAME];
                block.chunks_mut(128).for_each(|piece| _ = self.small.add(piece));
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
            }
            all
        }

        /// The same for an event that is reported now, without other effects.
        fn feels(&mut self, what: Does) -> Vec<[f32; 2]> {
            does(what);
            self.with(40, ALL, |_| 0.0, &[])
        }

    }

    fn hand(of: &[[f32; 2]], i: usize) -> Vec<f32> {
        of.iter().map(|x| x[i]).collect()
    }

    fn top(of: &[f32]) -> f32 {
        of.iter().fold(0.0, |top, x| top.max(x.abs()))
    }

    /// Approximate frequency (Hz), from the ratio of the slope to the level.
    fn high(of: &[f32]) -> f32 {
        let far: f32 = of.windows(2).map(|w| (w[1] - w[0]).abs()).sum();
        RATE / std::f32::consts::TAU * far / of.iter().map(|x| x.abs()).sum::<f32>()
    }

    /// Start and end of the signal (ms).
    fn from_to(of: &[f32]) -> [f32; 2] {
        let there = |x: &f32| x.abs() > 0.001;
        [of.iter().position(there), of.iter().rposition(there)].map(|i| i.map_or(0.0, |i| i as f32 / 48.0))
    }

    /// Delay of the rendered signal relative to the title's mixer (ms).
    fn lag() -> f32 {
        (LAG - 1) as f32 * 256.0 / 48.0
    }

    /// Something large that falls over: 37 dB at the highest level (plastic 35), 8 dB less for the smallest, a little more on the side
    /// where it lies, and over within 70 ms.
    #[test]
    fn something_large_that_falls_over_is_a_knock_of_its_material() {
        let mut pad = Pad::new();
        let mut is = |made, side, strong| {
            let of = pad.feels(Topples(made, side, strong));
            let there: Vec<usize> = (0..of.len()).filter(|i| of[*i] != [0.0; 2]).collect();
            ([0, 1].map(|hand| super::super::felt::over(&of.iter().map(|x| x[hand]).collect::<Vec<_>>())), (there[there.len() - 1] - there[0]) as f32 / 48.0)
        };
        for (made, over) in [(Made::Metal, 37.0), (Made::Wood, 37.0), (Made::Plastic, 35.0)] {
            let mean = |all: Vec<f32>| all.iter().sum::<f32>() / all.len() as f32;
            let [high, low] = [15, 6].map(|strong| mean((0..8).map(|_| is(made, Side::Both, strong).0[0]).collect()));
            let (aside, long) = is(made, Side::Right, 15);
            println!("{made:?}: {high:.1} dB, the smallest {low:.1} dB, on the right {aside:.1?}, {long:.0} ms");
            assert!((high - over).abs() < 0.8 && (7.0..9.0).contains(&(high - low)) && (2.0..4.0).contains(&(aside[1] - aside[0])) && long < 70.0);
        }
    }

    #[test]
    fn every_event_is_transferred_unchanged() {
        let _pad = Pad::new();
        let falls = [Falls, Drops].into_iter().flat_map(|lands| FALLING.into_iter().flat_map(move |what| ONTO.map(|on| lands(what, on, 4 * what as u8 + on as u8 + 5))));
        for what in [Light(true), Light(false), Stows, Throws(0), Throws(255), Breaks(0), Breaks(200), Takes].into_iter().chain(falls).chain(MADE.into_iter().flat_map(|made| [Side::Both, Side::Left, Side::Right].map(|side| Topples(made, side, 9)))).chain([Binned(true), Binned(false)]).chain(INTO.map(|into| Sticks(into, 9))).chain(LOOKS.map(Looks)).chain([Tone(13), Tone(255)]) {
            assert!((1..1 << 16).contains(&what.number()) && Does::of(what.number()) == Some(what), "{what:?}");
            assert!(what.whose() < SMALL);
        }
        assert_eq!([0, 0xFF, 0xF02, 0x308, 0xC08, 0x50B, 0x30D, 0xC0D].map(Does::of), [None; 8]);
        // Events that exceed the number of slots are omitted; after that, slots are free again.
        (0..9).for_each(|_| does(Light(true)));
        assert_eq!(told().len(), WAITS.len());
        does(Light(false));
        assert_eq!(told(), [Light(false)]);
    }

    /// The switch of a light: two contacts in both hands, the left one 4 to 5 dB weaker. The pitch rises as the light
    /// goes on and falls as it goes off or the flashlight is put away; all three are equally strong.
    #[test]
    fn a_switch_is_a_press_and_a_release_in_both_hands() {
        let mut pad = Pad::new();
        for (what, wait, rises) in [(Light(false), LATE, false), (Light(true), LATE, true), (Stows, LATE + WAITS_FOR_IT as f32, false)] {
            let (mut pitch, mut felt) = ([0.0; 2], [0.0; 2]);
            for _ in 0..20 {
                let of = pad.feels(what);
                let [left, right] = [0, 1].map(|i| hand(&of, i));
                let [from, to] = from_to(&right);
                assert!((52.0..80.0).contains(&(to - from)) && (from - lag() - wait / 48.0).abs() < 1.0, "{what:?}: {from} to {to} ms");
                assert!((top(&left) / top(&right) - 0.6).abs() < 0.01, "{what:?}: {} left, {} right", top(&left), top(&right));
                let part = |a: f32, b: f32| &right[((from + a) * 48.0) as usize..((from + b) * 48.0) as usize];
                let (press, gap, release) = (part(0.0, 28.0), part(28.0, 40.0), part(40.0, 85.0));
                assert!(top(press) > top(release) && top(release) > 0.65 * top(press) && top(gap) < 0.05 * top(press), "{what:?}: {} {} {}", top(press), top(gap), top(release));
                for (i, (contact, hand)) in [(press, &left), (release, &right)].into_iter().enumerate() {
                    pitch[i] += high(contact) / 20.0;
                    felt[i] += super::super::felt::over(hand) / 20.0;
                }
            }
            println!("{what:?}: {pitch:.0?} Hz, {felt:.1?} dB");
            assert!((pitch[1] > 1.15 * pitch[0]) == rises && (pitch[0] > 1.15 * pitch[1]) != rises, "{what:?}: {pitch:?} Hz");
            assert!((29.0..32.0).contains(&felt[0]) && (33.0..36.5).contains(&felt[1]), "{what:?}: {felt:?} dB");
        }
        assert_eq!((pad.small.told().as_deref(), pad.small.told()), (Some("small things: flashlight 60x"), None));
    }

    /// The zoom of a scope: at the thocks and the clicks of its ring, and at nothing else; the detents only without a ring that is heard.
    #[test]
    fn the_zoom_of_a_scope_is_felt_as_its_ring_sounds() {
        use super::super::ahead::{self, Look as Window};
        let mut pad = Pad::new();
        super::super::latency::reset(20.0);
        ahead::frame([0; 3], true);
        // `ring`: beginning of each sound (ms), its wave, and its gain; `told`: what the script reports (ms).
        let mut feels = |ring: &[(usize, u32, f32)], told: &[(usize, Look)], used: bool| {
            let mut all = vec![];
            for n in 0..300 {
                if used {
                    scoped();
                }
                told.iter().filter(|t| t.0 * 3 / 16 == n).for_each(|t| does(Looks(t.1)));
                for (id, (at, wave, gain)) in (900..).zip(ring) {
                    let begins = at * 3 / 16;
                    if (begins..begins + 9).contains(&n) {
                        // A click after 21 ms in a faint rustle.
                        let looks: Vec<Window> = (0..36).map(|i| Window { top: if i == 16 { 0.2 } else { 0.004 }, hz: 4000.0 }).collect();
                        ahead::heard_in_tests(id, What::Bank(RINGS), *wave, [*gain; 2], RING.got(), if n == begins { &looks } else { &[] });
                    }
                }
                ahead::frame([1, 0, 0], true);
                all.extend(pad.with(1, ALL, |_| 0.0, &[]));
            }
            pad.with(200, ALL, |_| 0.0, &[]);
            let right = hand(&all, 1);
            let (mut starts, mut last): (Vec<usize>, usize) = (vec![], 0);
            for (i, _) in right.iter().enumerate().filter(|x| x.1.abs() > 0.004) {
                if starts.is_empty() || i > last + 1440 {
                    starts.push(i);
                }
                last = i;
            }
            let is: Vec<(f32, f32)> = starts.iter().map(|&i| (i as f32 / 48.0 - lag(), super::super::felt::over(&right[i.saturating_sub(48)..(i + 1920).min(right.len())]))).collect();
            println!("{is:.1?}");
            is
        };
        // Out to the end of the range: a thock, four clicks, and the stop, which the script reports just before the last thock.
        let ring = [(100, 0, 0.09), (210, 8, 0.135), (330, 1, 0.135), (450, 3, 0.135), (570, 7, 0.135), (680, 2, 0.09)];
        let detents: Vec<_> = (0..7).map(|i| (130 + 80 * i, Look::Turns)).chain([(665, Look::Stops)]).collect();
        let is = feels(&ring, &detents, true);
        assert!(is.len() == 6 && is.iter().zip(ring).all(|(is, (at, ..))| (is.0 - at as f32 - 21.0).abs() < 8.0), "{is:?}");
        assert!((27.0..30.5).contains(&is[0].1) && is[1..5].iter().all(|c| (29.5..32.5).contains(&c.1)) && (32.5..36.0).contains(&is[5].1), "{is:?}");
        // Slowly: each click is weaker, and the ring stops within the range.
        let slow = feels(&[(100, 2, 0.03), (300, 4, 0.03), (500, 0, 0.03)], &[(250, Look::Turns)], true);
        assert!(slow.len() == 3 && slow.iter().all(|c| (22.0..28.5).contains(&c.1)), "{slow:?}");
        // A scope without such sounds: the detents, except for the first two of them. And binoculars.
        let is = feels(&[], &detents, true);
        assert!(is.len() == 6, "{is:?}");
        let is = feels(&[], &detents, false);
        assert!(is.len() >= 7, "{is:?}");
        ahead::frame([0; 3], true);
        super::super::latency::reset(0.0);
    }

    /// Putting the flashlight away is one click in every case. If the weapon wheel is used, it comes at the time of the
    /// wheel's tick, which it replaces.
    #[test]
    fn a_flashlight_put_away_is_one_click_instead_of_the_wheels_tick() {
        let mut pad = Pad::new();
        let begins = |of: &[[f32; 2]]| from_to(&hand(of, 1))[0] - lag();
        let away = |pad: &mut Pad, dark: Option<usize>, tick: Option<usize>| {
            does(Stows);
            // The light may go off one or two frames earlier or later, and the tick follows 11 frames after the start
            // of its sound.
            let mut all = Vec::new();
            for n in 0..60 {
                if dark == Some(n) {
                    does(Light(false));
                }
                if tick.is_some_and(|t| n == t + 11) {
                    heard::strikes(ID, RING.got());
                }
                let sounds: Vec<_> = tick.filter(|t| *t == n).map(|_| (0, TICK, 0.07)).into_iter().collect();
                all.extend(pad.with(1, ALL, |_| 0.0, &sounds));
            }
            all
        };
        let ms = |frames: usize| frames as f32 * 256.0 / 48.0;
        // With the weapon wheel; and with a button, slightly later than events without a sound of the title.
        for tick in [14, 15, 16] {
            let is = begins(&away(&mut pad, None, Some(tick)));
            assert!((is - ms(tick + 11)).abs() < 6.0, "{tick}: after {is} ms");
        }
        let is = begins(&away(&mut pad, None, None));
        assert!((is - (LATE + WAITS_FOR_IT as f32) / 48.0).abs() < 1.0, "after {is} ms");
        assert_eq!(pad.small.told().unwrap(), "small things: flashlight 4x");
        // The light is switched off beforehand, for a short or a longer time.
        for (frames, clicks) in [(1, 1), (5, 1), (60, 1), (140, 2)] {
            does(Light(false));
            pad.with(frames, ALL, |_| 0.0, &[]);
            away(&mut pad, None, Some(14));
            assert_eq!(pad.small.told().unwrap(), format!("small things: flashlight {clicks}x"), "{frames} frames");
            pad.with(140, ALL, |_| 0.0, &[]);
        }
        // Ticks of the wheel: well before, at the same time, shortly after, and for a later selection.
        does(Stows);
        let now = RING.got();
        assert_eq!([now - 9600, now, now + 7000, now + 24_000].map(stows), [false, true, true, false]);
    }

    /// The title's handling haptics are muted for the given time, those of hits and gunshots are not.
    #[test]
    fn nothing_else_of_the_flashlight_is_felt() {
        let _pad = Pad::new();
        let all = || [(What::Piece(0x0DD5_CAD2), Handling), (THROW, Handling), (AIR, Kind::Fights), (BLOW, Kind::Fights), (What::Bank(427), Kind::Shots)].map(|(what, kind)| hushed(what, kind));
        hush(0.0);
        assert_eq!(all(), [false; 5]);
        hush(0.5);
        assert_eq!(all(), [true, true, true, false, false]);
        (0..94).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
        assert_eq!(all(), [false; 5], "that is over");
        hush(0.5);
        hush(0.0);
        assert_eq!(all(), [false; 5], "another item is taken");
    }

    /// A falling object: 34 dB or more at full strength on hard ground, at most 70 ms long, and weaker with each
    /// impact. A gun is lower in pitch, and soft ground attenuates all of them. What the player drops has 34 dB or more on
    /// each surface.
    #[test]
    fn a_falling_object_is_short_and_weaker_with_each_impact() {
        use Onto::*;
        let mut pad = Pad::new();
        let mut felt = |lands: fn(Falling, Onto, u8) -> Does, what, on, strong| -> [f32; 2] {
            let (mut much, mut height) = (0.0, 0.0);
            let does = lands(what, on, strong);
            let long = if does == Falls(what, Soft, strong) { 15.0..35.0 } else { 25.0..70.0 };
            for _ in 0..20 {
                let of = pad.feels(does);
                assert_eq!(hand(&of, 0), hand(&of, 1), "in front of the player");
                let right = hand(&of, 1);
                let [from, to] = from_to(&right);
                assert!(long.contains(&(to - from)) && (from - lag() - LATE / 48.0).abs() < 1.0, "{does:?}: from {from} to {to} ms");
                (much, height) = (much + super::super::felt::best(&of) / 20.0, height + high(&right) / 20.0);
            }
            [much, height]
        };
        let all = FALLING.map(|what| ONTO.map(|on| felt(Falls, what, on, 15)));
        let own = FALLING.map(|what| ONTO.map(|on| felt(Drops, what, on, 15)[0]));
        assert!(own.as_flattened().iter().all(|much| (34.0..38.5).contains(much)), "{own:.1?}");
        let phone = [15, 9, 6, 3].map(|strong| felt(Falls, Falling::Light, Hard, strong)[0]);
        assert!((34.3..36.5).contains(&all[0][0][0]) && (34.0..36.5).contains(&all[1][0][0]) && (35.0..38.0).contains(&all[2][0][0]), "{all:.1?}");
        for of in all {
            assert!(of[0][1] > of[1][1] && of[1][1] > of[2][1] && of[1][0] > of[0][0] - 2.5 && (2.5..8.5).contains(&(of[0][0] - of[2][0])), "{of:.1?}");
        }
        assert!(all[1][0][1] > 1.08 * all[0][0][1] && all[2][0][1] < 0.9 * all[0][0][1]);
        assert!(phone.windows(2).all(|two| two[0] > two[1] + 2.0) && phone[1] > 29.0 && phone[3] < 23.5, "{phone:.1?}");
    }

    #[test]
    fn no_two_are_alike() {
        let mut pad = Pad::new();
        for what in [Light(true), Throws(3), Breaks(0), Falls(Falling::Light, Onto::Hard, 15)] {
            let all: std::collections::HashSet<u32> = (0..50).map(|_| top(&hand(&pad.feels(what), 1)).to_bits()).collect();
            assert!(all.len() > 45, "{what:?}: {}", all.len());
        }
    }

    #[test]
    fn nothing_small_beside_something_stronger() {
        let mut pad = Pad::new();
        let mut felt = |title: &dyn Fn(usize) -> f32| {
            does(Throws(5));
            top(&hand(&pad.with(40, ALL, title, &[]), 1))
        };
        // A throw is rendered later, as the title's own sound is awaited.
        assert!(felt(&|_| 1.0) == 0.0 && felt(&|n| if n == DUE + 3 { 1.0 } else { 0.0 }) == 0.0, "a shot at the same moment");
        assert!(felt(&|_| 0.02) > 0.03, "an engine that idles");
        // A gunshot 31 ms earlier.
        assert!(felt(&|n| if n == DUE - 2 { 2.7 } else { 0.0 }) == 0.0 && felt(&|n| if n == 0 { 0.3 } else { 0.0 }) > 0.03);
        assert_eq!(pad.small.told().unwrap(), "small things: throwing 2x, 3 not, beside something stronger");
        // A switch is masked by a gunshot only, not by a step.
        for (title, comes) in [(0.45, true), (0.95, false)] {
            does(Light(true));
            assert_eq!(top(&hand(&pad.with(40, ALL, |_| title, &[]), 1)) > 0.0, comes);
        }
        assert_eq!(pad.small.told().unwrap(), "small things: flashlight 1x, 1 not, beside something stronger");
        // A gunshot while the event is active: the grains that have not begun are cancelled.
        does(Throws(5));
        let of = hand(&pad.with(40, ALL, |n| if n == DUE + 8 { 1.0 } else { 0.0 }, &[]), 1);
        let shot = (DUE + 8) * FRAME;
        assert!(top(&of[..shot]) > 0.02 && top(&of[shot + 100..]) < 0.02, "{} {}", top(&of[..shot]), top(&of[shot + 100..]));
        assert_eq!(pad.small.told().unwrap(), "small things: throwing 1x");
    }

    #[test]
    fn one_event_at_a_time_at_the_configured_strength() {
        let mut pad = Pad::new();
        [true, false, true].into_iter().for_each(|on| does(Light(on)));
        pad.with(40, ALL, |_| 0.0, &[]);
        assert_eq!(pad.small.told().unwrap(), "small things: flashlight 1x");
        // Switched off; at 300%; and with another feel.
        let tops = [Some([0.0; SMALL]), Some([3.0; SMALL]), None].map(|shares| {
            does(Light(true));
            top(&hand(&pad.with(40, shares, |_| 0.0, &[]), 1))
        });
        // At 300% the switch is limited to full scale.
        assert!(tops[0] == 0.0 && (0.95..=HIGHEST).contains(&tops[1]) && tops[2] == 0.0, "{tops:?}");
        assert_eq!(told(), [], "nothing waits for the feel to change");
    }

    /// The delay of the title's own sounds is measured, and also applies to events for which it has none.
    #[test]
    fn an_event_comes_when_the_titles_sound_would_begin() {
        let mut pad = Pad::new();
        for later in [6, 20] {
            for _ in 0..12 {
                does(Throws(GRENADES));
                pad.with(40, ALL, |_| 0.0, &[(later, THROW, 0.1)]);
            }
            let is = from_to(&hand(&pad.feels(Light(true)), 1))[0] - lag();
            assert!((is - later as f32 * 256.0 / 48.0).abs() < 3.0, "{later}: after {is} ms");
        }
    }

    /// Every single event has 30 dB or more above the perception threshold in the stronger hand, and 25 dB or more in
    /// the other one.
    #[test]
    fn single_events_are_felt_in_both_hands() {
        let mut pad = Pad::new();
        let all = [Light(false), Light(true), Stows, Throws(3), Throws(3 | BLADE), Takes, Breaks(0), Falls(Falling::Light, Onto::Hard, 15)];
        let own = FALLING.into_iter().flat_map(|what| ONTO.map(|on| Drops(what, on, 15)));
        for what in all.into_iter().chain(own).chain(INTO.map(|into| Sticks(into, 15))).chain([Look::Lifts, Look::Lowers, Look::Stops, Look::Clicks].map(Looks)) {
            let (mut felt, mut long) = ([0.0; 2], 0.0);
            for _ in 0..20 {
                let of = pad.feels(what);
                let mut hands = [0, 1].map(|i| super::super::felt::over(&hand(&of, i)));
                hands.sort_by(f32::total_cmp);
                felt = [0, 1].map(|i| felt[i] + hands[i] / 20.0);
                let [from, to] = from_to(&of.iter().map(|x| x[0].abs().max(x[1].abs())).collect::<Vec<_>>());
                long += (to - from) / 20.0;
            }
            println!("{what:?}: {felt:.1?} dB, {long:.0} ms");
            assert!(felt[0] > 25.0 && (29.8..38.5).contains(&felt[1]) && long > 20.0, "{what:?}: {felt:.1?} dB, {long:.0} ms");
        }
    }

    /// A thrown blade: friction and a dry end as it leaves the hand. In wood it vibrates after the impact, from stone
    /// it bounces off, in soil and in a body the impact is dull. Picking it up is a contact of the handle and one of
    /// the fingers.
    #[test]
    fn a_thrown_blade_has_a_release_and_an_impact_by_material() {
        let mut pad = Pad::new();
        let mut felt = |what| -> [f32; 4] {
            let mut sums = [0.0; 4];
            for _ in 0..20 {
                let of = pad.feels(what);
                let [left, right] = [0, 1].map(|i| hand(&of, i));
                let [from, to] = from_to(&right);
                assert!(from - lag() - LATE / 48.0 < if what == Takes { 1.0 } else { LATER / 48.0 + 1.0 }, "{what:?}: after {from} ms");
                for (sum, x) in sums.iter_mut().zip([super::super::felt::best(&of), high(&right), to - from, top(&left) / top(&right)]) {
                    *sum += x / 20.0;
                }
            }
            println!("{what:?}: {:.1} dB, {:.0} Hz, {:.0} ms, left to right {:.2}", sums[0], sums[1], sums[2], sums[3]);
            sums
        };
        let [slips, takes] = [Throws(3 | BLADE), Takes].map(&mut felt);
        let [wood, hard, ground, body] = INTO.map(|into| felt(Sticks(into, 15)));
        for one in [slips, takes] {
            assert!((30.0..33.5).contains(&one[0]) && (24.0..52.0).contains(&one[2]) && (0.55..0.65).contains(&one[3]), "{one:.1?}");
        }
        assert!([wood, hard, ground, body].iter().all(|w| (30.0..34.5).contains(&w[0]) && w[3] > 0.95));
        assert!((38.0..56.0).contains(&wood[2]) && (28.0..40.0).contains(&hard[2]) && ground[2].max(body[2]) < 42.0);
        assert!(hard[1] > 1.3 * wood[1] && wood[1] > 1.1 * ground[1] && ground[1] > 1.1 * body[1]);
        // At half the distance range, and at its end.
        assert!((4.0..8.0).contains(&(hard[0] - felt(Sticks(Into::Hard, 8))[0])));
        assert_eq!(pad.feels(Sticks(Into::Hard, 0)), vec![[0.0; 2]; 40 * FRAME]);
        // If the title's own impact is perceptible, none is generated.
        let own = [0.3, 0.02].map(|loud| {
            does(Sticks(Into::Body, 15));
            top(&hand(&pad.with(40, ALL, |_| 0.0, &[(12, What::Bank(1627), loud)]), 1))
        });
        assert!(own[0] == 0.0 && own[1] > 0.1, "{own:?}");
    }

    /// Binoculars: one soft contact per hand as they are lifted, the left one first, and a lower one in both hands as
    /// they are taken down; a dry detent of the zoom, a firm stop at its end, and a switch with press and release.
    #[test]
    fn binoculars_have_contacts_detents_and_an_end_stop() {
        let mut pad = Pad::new();
        let mut felt = |what| -> [f32; 5] {
            let mut sums = [0.0; 5];
            for _ in 0..20 {
                let of = pad.feels(Looks(what));
                let [left, right] = [0, 1].map(|i| hand(&of, i));
                let both: Vec<f32> = of.iter().map(|x| x[0].abs().max(x[1].abs())).collect();
                let [from, to] = from_to(&both);
                assert!((from - lag() - (LATE + LATER) / 48.0).abs() < 1.0, "{what:?}: after {from} ms");
                for (sum, x) in sums.iter_mut().zip([super::super::felt::best(&of), high(&right), to - from, top(&left), top(&right)]) {
                    *sum += x / 20.0;
                }
            }
            sums
        };
        let [lifts, lowers, turns, stops, clicks] = LOOKS.map(&mut felt);
        println!("lifts {lifts:.2?}, lowers {lowers:.2?}, turns {turns:.2?}, stops {stops:.2?}, clicks {clicks:.2?}");
        let levels = [30.0..32.0, 29.8..32.0, 30.0..32.0, 36.5..39.0, 33.5..36.0];
        assert!([lifts, lowers, turns, stops, clicks].iter().zip(levels).all(|(is, range)| range.contains(&is[0])));
        assert!((65.0..95.0).contains(&lifts[2]) && (20.0..32.0).contains(&lowers[2]) && turns[2] < 8.0 && (20.0..28.0).contains(&stops[2]) && (45.0..65.0).contains(&clicks[2]));
        // Level in the left hand relative to the right one.
        let sides = [lifts, lowers, turns, stops, clicks].map(|each| each[3] / each[4]);
        assert!(sides.iter().zip([0.85..1.15, 1.0..1.001, 0.55..0.65, 0.65..0.80, 0.55..0.65]).all(|(side, range)| range.contains(side)), "{sides:?}");
        assert!(lowers[1] < lifts[1] && lifts[1] < stops[1] && stops[1] < clicks[1] && clicks[1] < turns[1]);
        let of = pad.feels(Looks(Look::Lifts));
        let first = (from_to(&hand(&of, 0))[0] * 48.0) as usize;
        let [one, other] = [first..first + 1440, first + 2160..first + 4320].map(|part| [0, 1].map(|i| top(&hand(&of[part.clone()], i))));
        assert!(one[0] > 1.7 * one[1] && other[1] > 1.7 * other[0], "{one:?} {other:?}");
    }

    /// Zooming at 27 frames per second: every detent is felt, at the interval at which the zoom passes them, and the
    /// stop after them.
    #[test]
    fn the_detents_of_a_zoom_keep_their_intervals() {
        let mut pad = Pad::new();
        for (apart, title) in [(0.046, 0.0), (0.063, 0.0), (0.120, 0.05)] {
            let (frame, mut all, mut told) = (7.0 * FRAME as f32 / RATE, Vec::new(), 0u8);
            for n in 0..50u8 {
                // The detents passed since the last frame.
                let now = f32::from(n) * frame;
                while told < 14 && f32::from(told) * apart <= now {
                    does_since(Looks(if told == 13 { Look::Stops } else { Look::Turns }), now - f32::from(told) * apart);
                    told += 1;
                }
                all.extend(pad.with(7, ALL, |_| title, &[]));
            }
            all.extend(pad.with(90, ALL, |_| title, &[]));
            let mut starts: Vec<usize> = vec![];
            for (i, x) in all.iter().enumerate() {
                if x[1].abs() > 0.004 && starts.last().is_none_or(|last| i - last > 1440) {
                    starts.push(i);
                }
            }
            let between: Vec<f32> = starts.windows(2).map(|two| (two[1] - two[0]) as f32 / RATE).collect();
            assert!(starts.len() == 14 && between.iter().all(|b| (b - apart).abs() < 0.0012), "{apart}: {between:.4?}");
            assert_eq!(pad.small.told().unwrap(), "small things: binoculars 14x");
        }
    }

    /// A tick of the title takes the place of a detent, the stop or a click. As the binoculars are lifted or taken
    /// down, the title's tick is muted instead.
    #[test]
    fn a_tick_of_the_titles_is_not_felt_twice() {
        let mut pad = Pad::new();
        for what in LOOKS {
            does(Looks(what));
            let at = RING.got();
            let ours = top(&hand(&pad.with(40, ALL, |_| 0.0, &[(14, TICK, 0.07)]), 1));
            let lifts = matches!(what, Look::Lifts | Look::Lowers);
            assert_eq!((ours > 0.05, stows(at + 6700)), (lifts, lifts), "{what:?}: {ours}");
            pad.with(80, ALL, |_| 0.0, &[]);
        }
        // The title's own click for the phone's camera.
        does(Looks(Look::Clicks));
        heard::plays(ID, What::Bank(33), 1, [0.1; 2], RING.got() + 5 * FRAME as u64, || (Kind::Phone, 300.0));
        assert_eq!(top(&hand(&pad.with(40, ALL, |_| 0.0, &[]), 1)), 0.0);
        pad.with(80, ALL, |_| 0.0, &[]);
        // These sounds do not change the measured delay. No haptics if switched off.
        assert_eq!(pad.small.late, None);
        does(Looks(Look::Clicks));
        let off: [f32; SMALL] = std::array::from_fn(|i| f32::from(u8::from(i != Looks(Look::Clicks).whose())));
        assert_eq!(top(&hand(&pad.with(40, Some(off), |_| 0.0, &[]), 1)), 0.0);
    }

    /// A tone of the metal detector: a pulse at the resonance of the actuators that rises over several milliseconds,
    /// equal in both hands, without an edge. It begins in the mixer frame in which the title's own sound of the tone
    /// would.
    #[test]
    fn a_tone_of_the_detector_is_a_soft_pulse() {
        let mut pad = Pad::new();
        for (interval, level) in [(255, 23.0..25.5), (45, 23.0..25.5), (13, 21.0..23.0)] {
            does(Tone(interval));
            let of = pad.with(60, ALL, |_| 0.0, &[(11, What::Piece(0x2601_4BE2), 0.4)]);
            assert_eq!(hand(&of, 0), hand(&of, 1));
            let right = hand(&of, 1);
            let ([from, to], loud, felt) = (from_to(&right), top(&right), super::super::felt::best(&of));
            println!("interval {interval}: {from:.1} to {to:.1} ms, {loud:.3}, {:.0} Hz, {felt:.1} dB", high(&right));
            assert!((from - lag() - 11.0 * 256.0 / 48.0).abs() < 4.0 && (50.0..72.0).contains(&(to - from)), "{from} to {to} ms");
            assert!(level.contains(&felt) && (50.0..64.0).contains(&high(&right)), "{felt} dB, {} Hz", high(&right));
            // The envelope: less than 45% of the peak in the first 8 ms, the peak after 15 ms or later.
            let first = (from * 48.0) as usize;
            let peak = right.iter().position(|x| x.abs() == loud).unwrap() - first;
            assert!(top(&right[first..first + 384]) < 0.45 * loud && peak > 720, "{} of {loud}, peak after {} ms", top(&right[first..first + 384]), peak / 48);
        }
        // All tones are identical, and only a much stronger effect masks them, as other effects are always active under
        // water.
        let again = |pad: &mut Pad, title: f32| { does(Tone(40)); top(&hand(&pad.with(60, ALL, |_| title, &[]), 1)) };
        let first = again(&mut pad, 0.0);
        assert!(first > 0.05 && again(&mut pad, 0.0) == first && again(&mut pad, 0.4) == first && again(&mut pad, 0.9) == 0.0);
    }

    /// At the shortest interval the pulses remain separate, without a continuous vibration.
    #[test]
    fn the_fastest_tones_are_separate_pulses() {
        let mut pad = Pad::new();
        let mut all = Vec::new();
        for n in 0..250usize {
            // A tone every 0.133 s, with the title's own sound 55 ms later.
            if n % 25 == 0 && n < 200 {
                does(Tone(13));
            }
            let own: Vec<_> = (n % 25 == 10 && n < 200).then_some((0, What::Piece(0x2601_4BE2), 0.4)).into_iter().collect();
            all.extend(pad.with(1, ALL, |_| 0.0, &own));
        }
        let right = hand(&all, 1);
        let loud = top(&right);
        let quiet = right.chunks(480).filter(|part| top(part) < 0.05 * loud).count();
        let pulses = right.chunks(240).map(|part| top(part) > 0.5 * loud).collect::<Vec<_>>().windows(2).filter(|two| !two[0] && two[1]).count();
        assert!((8..=24).contains(&pulses) && quiet * 480 > right.len() * 40 / 100, "{pulses} pulses, {quiet} quiet parts of {}", right.len() / 480);
        assert_eq!(pad.small.told().unwrap(), "small things: detector 8x");
    }

    /// Only sounds of the phone's kind that begin within 150 ms of a tone belong to it.
    #[test]
    fn the_titles_own_sound_of_a_tone_is_identified() {
        let _pad = Pad::new();
        let all = || [What::Piece(0x2601_4BE2), What::Piece(0x0E15_D162), What::Bank(33), TICK, BLOW].map(toned);
        TONED.store(0, Relaxed);
        assert_eq!(all(), [false; 5]);
        does(Tone(100));
        assert_eq!((all(), tone_is()), ([true, true, true, false, false], Some(What::Bank(33))));
        (0..29).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
        assert_eq!(all(), [false; 5]);
        told();
    }

    /// Three grains with rising pitch. If the title has haptics for the throw, these are played instead.
    #[test]
    fn a_throw_is_a_flick_where_the_title_has_none() {
        let mut pad = Pad::new();
        for _ in 0..20 {
            let of = pad.feels(Throws(7));
            let [left, right] = [0, 1].map(|i| hand(&of, i));
            let [from, to] = from_to(&right);
            assert!((0.44..0.64).contains(&top(&right)) && (0.55..0.65).contains(&(top(&left) / top(&right))) && (45.0..80.0).contains(&(to - from)), "{}, {from} to {to} ms", top(&right));
            let at = |ms: f32| (ms * 48.0) as usize;
            let (first, last) = (high(&right[at(from)..at(from + 15.0)]), high(&right[at(to - 10.0)..at(to)]));
            assert!(last > 1.25 * first, "it rises: {first} {last}");
        }
        assert_eq!(pad.feels(Throws(GRENADES)), vec![[0.0; 2]; 40 * FRAME], "that one is known");
        // The title has haptics for this object: from now on only these are played.
        does(Throws(9));
        assert_eq!(pad.with(40, ALL, |_| 0.0, &[(12, THROW, 0.1)]), vec![[0.0; 2]; 40 * FRAME]);
        assert!(top(&hand(&pad.feels(Throws(9)), 1)) == 0.0 && top(&hand(&pad.feels(Throws(8)), 1)) > 0.0 && top(&hand(&pad.feels(Throws(255)), 1)) > 0.0);
    }

    #[test]
    fn glass_that_breaks_is_a_few_splinters_and_nothing_far_away() {
        let mut pad = Pad::new();
        for _ in 0..30 {
            let of = pad.feels(Breaks(20));
            let [from, to] = from_to(&of.iter().map(|x| x[0].abs().max(x[1].abs())).collect::<Vec<_>>());
            let mut each = 0;
            let mut quiet = 999;
            for x in &of {
                quiet = if x[0].abs().max(x[1].abs()) > 0.002 { each += usize::from(quiet > 150); 0 } else { quiet + 1 };
            }
            assert!((4..=9).contains(&each) && (60.0..125.0).contains(&(to - from)), "{each} splinters, {from} to {to} ms");
        }
        let mut loud = |far: u8| (0..20).map(|_| top(pad.feels(Breaks(far)).as_flattened())).sum::<f32>() / 20.0;
        let [near, at_eight, at_fifteen, far] = [0, 80, 150, 200].map(&mut loud);
        assert!((0.28..0.37).contains(&near) && at_eight < 0.8 * near && at_eight > 0.6 * near && at_fifteen < 0.4 * near && far == 0.0, "{near} {at_eight} {at_fifteen} {far}");
    }
}
