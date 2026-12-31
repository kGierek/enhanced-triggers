//! Detects that the player switches a radio or a light by hand. Runs in the script each frame while the player stands
//! or walks. The haptics are one click (haptics/items.rs): on, off, or another station.
//!
//! The title has no event for this. Several of its mechanisms can change a radio or a light, and all of them are
//! observed:
//! - radios: the title's natives, queried for the objects within reach;
//! - lamps of the objects near the player: the flag of each lamp, and the flag with which a script disables all lights of an object;
//! - groups of lights: the title's table, in which a state that has been set differs from one that follows the time of day;
//! - the calls of the title's own scripts that switch a radio or lights;
//! - the radio of a room, which is not an object: the station of the loudspeakers near the player (haptics/clubs.rs), while the
//!   radio wheel is open. Not every script hook reports the calls.
//!
//! Such changes have other causes as well: other peds, missions, the time of day. A radio counts if it is within reach
//! and the player stands or interacts with an object. A light counts only while the title runs an interaction of the
//! player with an object, or while a hand is stretched out. Diagnostic builds report each change with the evidence for
//! it, and each object that the player interacts with. The radio of a vehicle is in stereo.rs.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::*, fence};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::animals::{Interaction, interaction};
use crate::falls::{One, PEOPLE, THINGS, far, named, one, size};
use crate::ground::{both, clock, player_component, player_ped};
use crate::haptics::items::{Hand, Switched, listens, switched, used, uses_as};
use crate::haptics::measure;
use crate::loader::peek;
use crate::passing::pool;
use crate::vh::Api;

type Pos = [f32; 3];
pub(crate) type Entity = [u64; 2];

fn distance(a: Pos, b: Pos) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
}

// ---- Calls of the title's scripts --------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Call {
    /// Parameters: (entity), (entity), (entity, station).
    RadioOn,
    RadioOff,
    RadioStation,
    /// The same for an ambient emitter, which is identified by its name.
    EmitterOn,
    EmitterOff,
    EmitterStation,
    /// Parameters: (group, state).
    Group,
    /// Parameters: (entity, whether its lights are disabled).
    Lights,
}
use Call::*;

/// _TURN_ENTITY_RADIO_ON, _TURN_ENTITY_RADIO_OFF, _CHANGE_ENTITY_RADIO_STATION, _TURN_AMBIENT_EMITTER_RADIO_ON,
/// _TURN_AMBIENT_EMITTER_RADIO_OFF, _CHANGE_AMBIENT_EMITTER_RADIO_STATION, _SET_LIGHTS_GROUP_STATE, SET_ENTITY_LIGHTS.
const WATCHED: [(u64, Call); 8] = [
    (0x31B0_1D2D_A84E_FE7B, RadioOn),
    (0xE762_788D_9217_7600, RadioOff),
    (0xBB47_85FF_35F1_69D8, RadioStation),
    (0xAAC8_A97B_64B0_F9E2, EmitterOn),
    (0xAAF5_D19F_6915_3025, EmitterOff),
    (0xF5FA_75CD_1DB3_7E7D, EmitterStation),
    (0xD8D8_6CF6_ABAE_9BD1, Group),
    (0xE2F8_6545_1423_ED79, Lights),
];

/// A stored call: its number (from 1 on; 0 while it is written), the native, and its first parameters.
struct Kept {
    n: AtomicU64,
    id: AtomicU64,
    cells: [AtomicU64; 3],
}
static CALLS: [Kept; 16] = [const { Kept { n: AtomicU64::new(0), id: AtomicU64::new(0), cells: [const { AtomicU64::new(0) }; 3] } }; 16];
static NEXT: AtomicU64 = AtomicU64::new(0);

/// Called on the title's script threads. It only stores the call.
unsafe extern "C" fn called(id: u64, cells: *const u64, many: i32, _: *const u64) {
    let n = NEXT.fetch_add(1, Relaxed);
    let to = &CALLS[n as usize % CALLS.len()];
    to.n.store(0, Relaxed);
    fence(Release);
    to.id.store(id, Relaxed);
    for (i, to) in to.cells.iter().enumerate() {
        // SAFETY: `cells` has `many` elements.
        to.store(if !cells.is_null() && (i as i32) < many { unsafe { cells.add(i).read() } } else { 0 }, Relaxed);
    }
    to.n.store(n + 1, Release);
}

/// The calls from number `next` on. Those that have been overwritten are lost.
fn calls(next: &mut u64) -> Vec<(Call, [u64; 3])> {
    let until = NEXT.load(Acquire);
    let from = (*next).max(until.saturating_sub(CALLS.len() as u64));
    *next = until;
    let read = |n: u64| {
        let of = &CALLS[n as usize % CALLS.len()];
        let valid = || of.n.load(Acquire) == n + 1;
        let is = valid().then(|| (of.id.load(Relaxed), [0, 1, 2].map(|i| of.cells[i].load(Relaxed))))?;
        fence(Acquire);
        valid().then_some(is)
    };
    (from..until).filter_map(read).filter_map(|(id, cells)| Some((WATCHED.iter().find(|w| w.0 == id)?.1, cells))).collect()
}

// ---- Groups of lights --------------------------------------------------------

/// Offsets in the title's image: table of the light groups (capacity, number and address of its entries), and address
/// of the libraries. An entry has 24 bytes: library, group, an unused number, index of the state, another unused
/// number, flags.
const ENTRIES: usize = 0x752_89A8;
const LIBRARIES: usize = 0x752_89A0;
type Entry = [u32; 6];
const PLACE: usize = 3;
const FLAGS: usize = 5;
/// Flag: the state has been set and does not follow the time of day.
const SET: u32 = 2;
/// Number of entries per read, depending on the size of the table; number of reads per frame; and maximum size of the
/// table.
const AT_ONCE: [usize; 3] = [128, 16, 1];
const PER_FRAME: usize = 8;
const LARGEST: usize = 16_384;

/// `N` entries from this address on; none if they are not readable.
fn read<const N: usize>(at: usize) -> Vec<Entry> {
    peek::<[Entry; N]>(at).map_or(Vec::new(), Vec::from)
}

struct Groups {
    at: usize,
    was: Vec<Option<Entry>>,
    next: usize,
}

impl Groups {
    const NEW: Self = Self { at: 0, was: Vec::new(), next: 0 };

    /// Reads a part of the table. Returns the entries whose state has been set or reset since they were last read.
    fn step(&mut self, base: usize) -> Vec<Entry> {
        let [_, many, low, high] = peek::<[u32; 4]>(base + ENTRIES).unwrap_or_default();
        let (at, many) = (both(low, high), many as usize);
        if at == 0 || !(1..=LARGEST).contains(&many) {
            *self = Self::NEW;
            return Vec::new();
        }
        if (at, many) != (self.at, self.was.len()) {
            // Another area has been loaded: its entries are not known yet.
            *self = Self { at, was: vec![None; many], next: 0 };
        }
        let size = AT_ONCE.into_iter().find(|size| *size <= many).unwrap_or(1);
        let (parts, mut changed) = (many.div_ceil(size), Vec::new());
        for _ in 0..PER_FRAME.min(parts) {
            // The last part overlaps the previous one.
            let from = (self.next * size).min(many - size);
            self.next = (self.next + 1) % parts;
            let part = at.wrapping_add(size_of::<Entry>() * from);
            let entries = match size {
                128 => read::<128>(part),
                16 => read::<16>(part),
                _ => read::<1>(part),
            };
            for (was, now) in self.was[from..].iter_mut().zip(entries) {
                if let Some(was) = was.replace(now)
                    && was[..2] == now[..2]
                    && (was[PLACE] != now[PLACE] || (was[FLAGS] ^ now[FLAGS]) & SET != 0)
                    && (was[FLAGS] | now[FLAGS]) & SET != 0
                {
                    changed.push(now);
                }
            }
        }
        changed
    }
}

/// Hashes of the names of an entry's state, group and library.
fn names(base: usize, entry: &Entry) -> Option<[u32; 3]> {
    let [_, _, low, high, library, ..] = peek::<[u32; 8]>(peek::<usize>(base + LIBRARIES)?.wrapping_add(32 * entry[0] as usize))?;
    let group = peek::<[u32; 16]>(both(low, high).wrapping_add(64 * entry[1] as usize))?;
    // There are two lists of states, one of them for the schedule.
    let place = entry[PLACE] as usize;
    let state = if entry[FLAGS] & 6 == SET { both(group[2], group[3]).wrapping_add(16 * place) } else { both(group[6], group[7]).wrapping_add(32 * place) };
    Some([peek::<u32>(state)?, group[12], library])
}

/// Names of states: on, lights_on, enabled; off, lights_off, disabled.
const ON: [u32; 3] = [0x88F2_9488, 0x32B3_FE32, 0x5B12_990F];
const OFF: [u32; 3] = [0x077E_9145, 0x4B93_A176, 0x994E_DFE1];

// ---- Objects near the player -------------------------------------------------

/// Component of a ped with the list of the objects near it (falls.rs uses the list of the peds), offset of the list,
/// address of its function table in the title's image, and maximum number of entries. The list consists of the function
/// table, the handles (nearest first) and their number.
pub(crate) const KNOWS: usize = 0x25;
pub(crate) const LIST: (usize, usize) = (0xD0, 0x634_D3F0);
const MANY: usize = 24;
/// Offset of the component table of the objects in the title's image (falls.rs). In this table: the byte with the index
/// of the component that stores the user of an object, and that of the component with its lamps.
const TOLD: usize = 0xABB_F3B0 + 0x238 * THINGS as usize;
const USED: usize = 0x5A;
const LAMPS: usize = 0x60;
/// Handle of the user in the first component. Number of the lamps in the second one, followed by the pointer to their
/// list. In a lamp, the byte whose lowest bit is set while it is lit. In an object, its flags with the bit that
/// disables all of its lights.
const USER: usize = 0x3D0;
const COUNT: usize = 0x3C;
const LIT: usize = 0x10D;
const DISABLED: (usize, u32) = (0xB0, 0x80);
/// In an object: its handle.
const HANDLE: usize = 0x9C;

/// The handles of the objects near the player, the nearest first.
pub(crate) fn objects(base: usize) -> Vec<u32> {
    let list = player_component(base, KNOWS).and_then(|knows| peek::<[u32; 2 + MANY + 1]>(knows.wrapping_add(LIST.0)));
    // The address of its function table identifies the list.
    let list = list.filter(|l| both(l[0], l[1]) == base + LIST.1 && l[2 + MANY] as usize <= MANY);
    list.map_or(Vec::new(), |l| l[2..2 + l[2 + MANY] as usize].iter().copied().filter(|of| of >> 17 & 0x1F == THINGS).collect())
}

/// One type of component of the objects.
struct Part {
    many: u32,
    which: u32,
    places: usize,
    first: usize,
    long: usize,
}

impl Part {
    fn new(base: usize, which: usize) -> Option<Self> {
        let which = peek::<u8>(base + TOLD + which).filter(|w| *w != u8::MAX)?;
        let told = peek::<[u32; 14]>(base + TOLD)?;
        let [first, long] = peek::<[usize; 2]>(both(told[12], told[13]).wrapping_add(16 * usize::from(which)))?;
        (told[5] != 0).then_some(Self { many: told[5], which: which.into(), places: both(told[8], told[9]), first, long })
    }

    fn of(&self, thing: u32) -> Option<usize> {
        let place = (thing & 0x1_FFFF).wrapping_mul(self.many).wrapping_add(self.which) as usize;
        let place = peek::<u16>(self.places.wrapping_add(2 * place)).filter(|p| *p != u16::MAX)?;
        Some(self.first.wrapping_add(usize::from(place).wrapping_mul(self.long)))
    }
}

/// An object near the player.
struct Near {
    of: u32,
    at: usize,
    place: Pos,
    model: u64,
    size: [f32; 3],
    /// Its script handle. None: not queried yet; zeros: it has none.
    entity: Option<Entity>,
    /// Address of the handle of its user, and addresses of its lamps. 0 and empty: it has no such component.
    user: usize,
    lamps: Vec<usize>,
    /// Result of the last query: whether a lamp is lit; whether the radio is on, and its station.
    lit: Option<bool>,
    radio: Option<(bool, u32)>,
}
/// Maximum number of lamps that are read per object.
const MOST_LAMPS: usize = 6;

impl Near {
    fn new(base: usize, at: usize, is: &One) -> Self {
        let user = Part::new(base, USED).and_then(|part| part.of(is.of)).map_or(0, |at| at.wrapping_add(USER));
        let lamps = || {
            let lamps = Part::new(base, LAMPS)?.of(is.of)?;
            let many = peek::<u32>(lamps.wrapping_add(COUNT))? as usize;
            let list = peek::<usize>(lamps.wrapping_add(COUNT + 4))?;
            Some((0..many.min(MOST_LAMPS)).map_while(|i| peek::<usize>(list.wrapping_add(8 * i))).filter(|lamp| *lamp != 0).collect())
        };
        Self { of: is.of, at, place: is.place, model: named(base, is.made).unwrap_or(0), size: size(is.made).unwrap_or_default(), entity: None, user, lamps: lamps().unwrap_or_default(), lit: None, radio: None }
    }

    /// Whether one of its lamps is lit. None: it has no lamps, or does not exist any more.
    fn lit(&self) -> Option<bool> {
        if self.lamps.is_empty() {
            return None;
        }
        // From the handle to the flags in one read.
        let is = peek::<[u32; (DISABLED.0 - HANDLE) / 4 + 1]>(self.at.wrapping_add(HANDLE)).filter(|is| is[0] == self.of)?;
        let disabled = is[is.len() - 1] & DISABLED.1 != 0;
        Some(!disabled && self.lamps.iter().any(|lamp| peek::<u8>(lamp.wrapping_add(LIT)).is_some_and(|lit| lit & 1 != 0)))
    }
}

// ---- Natives -----------------------------------------------------------------

/// GET_CLOSEST_OBJECT_OF_TYPE (x, y, z, radius, model, 0, 0, 0) -> entity; _GET_ENTITY_RADIO_IS_ON (entity, 1) -> bool;
/// _GET_ENTITY_RADIO_STATION (entity) -> hash; GET_PED_BONE_COORDS (ped, bone, 0, 0, 0) and GET_ENTITY_COORDS (entity,
/// 1) -> position.
const CLOSEST: u64 = 0xB6C9_BC96_1EBC_05DD;
const RADIO_IS_ON: u64 = 0x2D6C_7D8A_7350_6B74;
const STATION: u64 = 0x3834_62BD_52AD_0E50;
const BONE_COORDS: u64 = 0xBF17_94B1_E83F_8039;
const COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
/// Bones of the left and of the right hand (climb.rs).
const HANDS: [u64; 2] = [34606, 22798];

/// Queries to the title. The tests replace them.
trait Natives {
    /// Script handle of the object with this model at this position.
    fn entity(&self, model: u64, place: Pos) -> Entity;
    fn radio(&self, of: Entity) -> (bool, u32);
    fn place(&self, of: Entity) -> Option<Pos>;
    fn hands(&self) -> Option<[Pos; 2]>;
    fn armed(&self) -> bool;
    /// Whether the radio wheel is open, and whether it has just clicked as it opened (haptics/menus.rs).
    fn wheel(&self) -> bool;
    fn clicked(&self) -> bool;
    /// The station of the loudspeakers near the player, 0: none.
    fn station(&self) -> usize;
}

struct Script<'a>(&'a Api, Entity);

fn place([xy, z]: [u64; 2]) -> Option<Pos> {
    let place = [xy as u32, (xy >> 32) as u32, z as u32].map(f32::from_bits);
    (place != [0.0; 3] && place.iter().all(|x| x.is_finite())).then_some(place)
}

/// Whether the radio of an entity is on, and its station.
pub(crate) fn radio(api: &Api, of: Entity) -> (bool, u32) {
    let on = api.has(RADIO_IS_ON) && api.ask(RADIO_IS_ON, &[of[0], of[1], 1])[0] & 0xFF != 0;
    (on, if on && api.has(STATION) { api.ask(STATION, &of)[0] as u32 } else { 0 })
}

/// The position of an entity.
pub(crate) fn place_of(api: &Api, of: Entity) -> Option<Pos> {
    if of == [0; 2] || !api.has(COORDS) { None } else { place(api.ask(COORDS, &[of[0], of[1], 1])) }
}

impl Natives for Script<'_> {
    fn entity(&self, model: u64, [x, y, z]: Pos) -> Entity {
        /// Search radius (m). The nearest object of the model is returned.
        const AROUND: f32 = 0.3;
        if model == 0 || !self.0.has(CLOSEST) {
            return [0; 2];
        }
        self.0.ask(CLOSEST, &[u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32, z.to_bits().into(), AROUND.to_bits().into(), model, 0, 0, 0])
    }

    fn radio(&self, of: Entity) -> (bool, u32) {
        radio(self.0, of)
    }

    fn place(&self, of: Entity) -> Option<Pos> {
        place_of(self.0, of)
    }

    fn hands(&self) -> Option<[Pos; 2]> {
        let Script(api, ped) = self;
        let [left, right] = if api.has(BONE_COORDS) { HANDS.map(|bone| place(api.ask(BONE_COORDS, &[ped[0], ped[1], bone, 0, 0]))) } else { [None; 2] };
        Some([left?, right?])
    }

    fn armed(&self) -> bool {
        crate::title::gun().0 != 0
    }

    fn wheel(&self) -> bool {
        crate::phone::plays(crate::title::base(), WHEEL.0, WHEEL.1)
    }

    fn clicked(&self) -> bool {
        crate::haptics::menus::wheel_clicked() < CLICKS_FOR
    }

    fn station(&self) -> usize {
        crate::haptics::clubs::station()
    }
}

// ---- Detection ---------------------------------------------------------------

/// Maximum distance of a radio that is within reach, and of a lamp that is observed (m).
const REACH: f32 = 2.5;
const FAR: f32 = 12.0;
/// Speed up to which the player counts as standing, and speed from which on the player runs and nothing is observed
/// (m/s).
const STANDS: f32 = 0.8;
const RUNS: f32 = 2.6;
/// Horizontal distance of a hand from the centre of the body from which on it is stretched out (m). It is at most 0.35
/// when walking.
const STRETCHED: f32 = 0.42;
/// Time for which evidence stays valid (s): an interaction; and a stretched hand, which can already be moving back when
/// the light changes.
const USED_FOR: f64 = 0.8;
const REACHED_FOR: f64 = 0.35;
/// Interval at which the list of the objects and the interaction are read (s), and maximum number of new objects read
/// per frame.
const LIST_EVERY: f64 = 0.25;
const USE_EVERY: f64 = 0.06;
const NEW_AT_ONCE: usize = 3;
/// Number of objects queried per frame that are not known to be radios.
const ASKED_AT_ONCE: usize = 2;
/// Two changes within this time are one switch (s). Minimum time between two changes of a station, and between
/// switching a radio on and a change of its station (s).
const APART: f64 = 0.4;
const TUNED_APART: f64 = 0.12;
const TUNES_AFTER: f64 = 0.6;
/// The title plays this sound of this asset while the radio wheel is open on foot. After it is closed, a change of the
/// loudspeakers still belongs to it for this time (s). They have another station once this has been the case for the second
/// value (s), as there is a gap between two of them. After a call of the title's scripts, the same change follows in the
/// loudspeakers within the third value (s).
const WHEEL: (u32, u32) = (0x8DA6_1C38, 0xBE8B_C5E8);
const WHEEL_FOR: f64 = 1.2;
const STEADY: f64 = 0.10;
const FOLLOWS: f64 = 1.0;
/// The radio changes within this time after the wheel has opened with a click (s): that click belongs to the change.
const CLICKS_FOR: f32 = 0.9;
/// Range of the longest side of a radio (m), from a small one to a jukebox.
const RADIOS: std::ops::Range<f32> = 0.07..2.3;
/// Maximum number of stored models, and of stored values that scripts have set; and maximum number of log lines.
const MODELS: usize = 160;
const LINES: u32 = 500;

/// A change of a radio or a light.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Change {
    what: Switched,
    /// Whether it is a light, or a radio at an unknown position: both need more evidence than a radio within reach.
    light: bool,
    /// Whether it is a radio, and whether it was found in the loudspeakers.
    radio: bool,
    heard: bool,
    place: Option<Pos>,
    /// For the log: the source of the change, and the model or the name.
    source: &'static str,
    name: u64,
}

/// Evidence that the player has caused a change.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Evidence {
    used: bool,
    reached: bool,
    stands: bool,
    /// The radio wheel is open, or has just been closed.
    wheel: bool,
}

impl Evidence {
    fn enough(&self, change: &Change) -> bool {
        self.used || self.reached || self.stands && !change.light || self.wheel && change.radio
    }
}

struct Switches {
    /// Time (s) and position of the player in the last frame, and the player's speed (m/s).
    seen: Option<(f64, Pos)>,
    speed: f32,
    near: Vec<Near>,
    new: Vec<u32>,
    /// Times at which the list and the interaction are read next (s), and index of the object that is queried next.
    due: [f64; 2],
    turn: usize,
    /// Models that have been identified as radios.
    radios: Vec<u64>,
    groups: Groups,
    /// The last value that scripts have set for each radio, group or entity.
    values: Vec<(Call, Entity, u32)>,
    next: u64,
    /// The current interaction, the time at which there last was one (s), and the time at which each hand was last
    /// stretched out (s).
    uses: Option<Interaction>,
    used: f64,
    reached: [f64; 2],
    hands: Option<[Pos; 2]>,
    /// Times of the last switch and of the last change of a station (s); and the last state of a group with an unknown
    /// name, with its assumed meaning.
    told: f64,
    tuned: f64,
    unknown: Option<(u32, Switched)>,
    /// The station of the loudspeakers that counts, the one that is heard now, and since when (s); when the radio wheel was
    /// last open (s); and when the last change that was found elsewhere was felt (s).
    station: (usize, usize, f64),
    wheel: f64,
    elsewhere: f64,
    /// Diagnostic builds: the models that have been reported, and the number of lines.
    logged: Vec<u64>,
    lines: u32,
}

impl Switches {
    const NEW: Self = Self {
        seen: None, speed: 0.0, near: Vec::new(), new: Vec::new(), due: [0.0; 2], turn: 0, radios: Vec::new(), groups: Groups::NEW, values: Vec::new(), next: 0,
        uses: None, used: -9.0, reached: [-9.0; 2], hands: None, told: -9.0, tuned: -9.0, unknown: None, station: (0, 0, 0.0), wheel: -9.0, elsewhere: -9.0, logged: Vec::new(), lines: 0,
    };

    /// Stops the observation: in a vehicle, in a cutscene, or while the player runs. Changes in the meantime do not
    /// count.
    fn rest(&mut self) {
        if self.uses.is_some() {
            uses_as(0, 0);
        }
        (self.near, self.new, self.groups, self.uses, self.hands) = (Vec::new(), Vec::new(), Groups::NEW, None, None);
        used(false);
        (self.due, self.used, self.reached) = ([0.0; 2], -9.0, [-9.0; 2]);
    }

    fn log(&mut self, what: std::fmt::Arguments) {
        self.lines += 1;
        if measure::ON && self.lines <= LINES {
            tracing::info!("switches: {what}");
        }
    }

    /// Processes a frame at `at` (s). Returns what the player has switched, and whether with the right hand.
    fn frame(&mut self, base: usize, at: f64, me: &One, natives: &impl Natives) -> Option<(Switched, bool)> {
        let calls = calls(&mut self.next);
        let (then, was) = self.seen.replace((at, me.place)).unwrap_or((at, me.place));
        let took = (at - then) as f32;
        // The title's clock does not advance in a menu, and restarts with a loaded save.
        if took == 0.0 {
            return None;
        }
        if !(0.0..0.5).contains(&took) {
            self.speed = 0.0;
            self.rest();
            return None;
        }
        self.speed += (distance(me.place, was) / took - self.speed) * (took / 0.15).min(1.0);
        if self.speed > RUNS {
            self.rest();
            return None;
        }
        self.look_around(base, at, me);
        self.look_at_use(base, at, me);
        self.hands = if natives.armed() { None } else { natives.hands() };
        for (reached, hand) in self.reached.iter_mut().zip(self.hands.into_iter().flatten()) {
            if far(hand, me.place) >= STRETCHED {
                *reached = at;
            }
        }
        let mut changes = self.radios(me, natives);
        changes.extend(self.lamps());
        changes.extend(self.groups(base));
        changes.extend(calls.into_iter().filter_map(|(call, cells)| self.script(call, cells, natives)));
        changes.extend(self.loudspeakers(at, natives));
        self.judge(at, me, changes)
    }

    /// Reads the list of the objects near the player at its interval, and a few new objects per frame.
    fn look_around(&mut self, base: usize, at: f64, me: &One) {
        if !(self.due[0] - 1.0..self.due[0]).contains(&at) {
            self.due[0] = at + LIST_EVERY;
            let list = objects(base);
            self.near.retain(|n| list.contains(&n.of));
            self.new = list.into_iter().filter(|of| self.near.iter().all(|n| n.of != *of)).collect();
        }
        if self.new.is_empty() {
            return;
        }
        let Some(things) = pool(base, THINGS) else { return };
        for of in self.new.drain(..NEW_AT_ONCE.min(self.new.len())).collect::<Vec<_>>() {
            let Some((at, is)) = things.find(of).and_then(|at| Some((at, one(at, THINGS)?))) else { continue };
            let away = distance(is.place, me.place);
            if is.of != of || away > FAR {
                continue;
            }
            let near = Near::new(base, at, &is);
            if measure::ON && away < REACH && !self.logged.contains(&near.model) && self.logged.len() < MODELS {
                self.logged.push(near.model);
                self.log(format_args!("model {:#x}, {:.2?} m, {away:.1} m away, {} lamps, lit {:?}", near.model, near.size, near.lamps.len(), near.lit()));
            }
            self.near.push(near);
        }
    }

    /// Determines whether the title runs an interaction of the player with an object.
    fn look_at_use(&mut self, base: usize, at: f64, me: &One) {
        if (self.due[1] - 1.0..self.due[1]).contains(&at) {
            return;
        }
        self.due[1] = at + USE_EVERY;
        let is_user = |n: &&Near| n.user != 0 && distance(n.place, me.place) < REACH && peek::<u32>(n.user) == Some(me.of);
        // From the player's task, or from the object itself.
        let uses = interaction(base).or_else(|| self.near.iter().find(is_user).map(|n| Interaction { target: n.of, state: 0 }));
        if measure::ON && uses != self.uses {
            let of = |i: Interaction| {
                let what = self.near.iter().find(|n| n.of == i.target);
                let what = what.map_or("not near".to_owned(), |n| format!("model {:#x}, {:.2?} m, {:.1} m away, {} lamps, lit {:?}", n.model, n.size, distance(n.place, me.place), n.lamps.len(), n.lit()));
                format!("state {:08X} with {:08X}: {what}", i.state, i.target)
            };
            let text = uses.map_or("over".to_owned(), of);
            self.log(format_args!("interaction: {text}"));
        }
        let state = |uses: Option<Interaction>| uses.map_or(0, |i| i.state);
        if state(uses) != state(self.uses) {
            let model = uses.and_then(|i| self.near.iter().find(|n| n.of == i.target)).map_or(0, |n| n.model);
            uses_as(state(uses), model);
        }
        self.uses = uses;
        used(uses.is_some());
        if uses.is_some() {
            self.used = at;
        }
    }

    /// Queries the radios within reach: known ones in each frame, other objects in turn.
    fn radios(&mut self, me: &One, natives: &impl Natives) -> Vec<Change> {
        let within = |n: &Near| RADIOS.contains(&n.size[0]) && distance(n.place, me.place) < REACH;
        // One search per frame.
        if let Some(n) = self.near.iter_mut().find(|n| n.entity.is_none() && within(n)) {
            n.entity = Some(natives.entity(n.model, n.place));
        }
        let can = |n: &Near| n.entity.filter(|e| *e != [0; 2] && within(n));
        let is_radio = |i: &usize| self.radios.contains(&self.near[*i].model);
        let (known, others): (Vec<usize>, Vec<usize>) = (0..self.near.len()).filter(|i| can(&self.near[*i]).is_some()).partition(is_radio);
        let asked: Vec<usize> = known.into_iter().chain((0..ASKED_AT_ONCE.min(others.len())).map(|k| others[(self.turn + k) % others.len()])).collect();
        self.turn = self.turn.wrapping_add(ASKED_AT_ONCE) % 0x1_0000;
        let mut changes = Vec::new();
        for i in asked {
            let Some(entity) = can(&self.near[i]) else { continue };
            let (now, n) = (natives.radio(entity), &mut self.near[i]);
            let was = n.radio.replace(now);
            if now.0 && !self.radios.contains(&n.model) && self.radios.len() < MODELS {
                self.radios.push(n.model);
            }
            let what = match was {
                Some((was, _)) if was != now.0 => if now.0 { Switched::On } else { Switched::Off },
                Some((true, station)) if station != 0 && now.1 != 0 && station != now.1 => Switched::Tuned,
                _ => continue,
            };
            changes.push(Change { what, light: false, radio: true, heard: false, place: Some(n.place), source: "a radio", name: n.model });
        }
        changes
    }

    fn lamps(&mut self) -> Vec<Change> {
        let mut changes = Vec::new();
        for n in self.near.iter_mut().filter(|n| !n.lamps.is_empty()) {
            let now = n.lit();
            if let (Some(was), Some(now)) = (std::mem::replace(&mut n.lit, now), now)
                && was != now
            {
                changes.push(Change { what: if now { Switched::On } else { Switched::Off }, light: true, radio: false, heard: false, place: Some(n.place), source: "a lamp", name: n.model });
            }
        }
        changes
    }

    fn groups(&mut self, base: usize) -> Vec<Change> {
        let changed = self.groups.step(base);
        changed.iter().map(|entry| {
            let [state, group, _] = names(base, entry).unwrap_or_default();
            Change { what: self.by_name(state), light: true, radio: false, heard: false, place: None, source: "a group of lights", name: u64::from(group) << 32 | u64::from(state) }
        }).collect()
    }

    /// The radio of the room, while the radio wheel is open or has just been closed.
    fn loudspeakers(&mut self, at: f64, natives: &impl Natives) -> Option<Change> {
        if natives.wheel() {
            self.wheel = at;
            crate::haptics::menus::wheel_is_open();
        }
        let (now, open) = (natives.station(), (0.0..WHEEL_FOR).contains(&(at - self.wheel)));
        let (counts, heard, since) = &mut self.station;
        if now != *heard {
            (*heard, *since) = (now, at);
        }
        if now == *counts || at - *since < STEADY {
            return None;
        }
        let was = std::mem::replace(counts, now);
        let what = match (was, now) {
            (0, _) => Switched::On,
            (_, 0) => Switched::Off,
            _ => Switched::Tuned,
        };
        (open && !natives.clicked()).then_some(Change { what, light: false, radio: true, heard: true, place: None, source: "the loudspeakers", name: (was as u64) << 8 | now as u64 })
    }

    /// Meaning of a group's state. A state with an unknown name has the opposite meaning of the last different one.
    fn by_name(&mut self, state: u32) -> Switched {
        if ON.contains(&state) {
            return Switched::On;
        }
        if OFF.contains(&state) {
            return Switched::Off;
        }
        let what = match self.unknown {
            Some((last, what)) if last == state => what,
            Some((_, Switched::On)) => Switched::Off,
            _ => Switched::On,
        };
        self.unknown = Some((state, what));
        what
    }

    /// Evaluates a call of the title's scripts. None: it does not change the value.
    fn script(&mut self, call: Call, cells: [u64; 3], natives: &impl Natives) -> Option<Change> {
        let (entity, name) = ([cells[0], cells[1]], [cells[0] & 0xFFFF_FFFF, 0]);
        let (of, key, value) = match call {
            RadioOn | RadioOff => (entity, RadioOn, u32::from(call == RadioOn)),
            RadioStation => (entity, call, cells[2] as u32),
            EmitterOn | EmitterOff => (name, EmitterOn, u32::from(call == EmitterOn)),
            EmitterStation | Group => (name, call, cells[1] as u32),
            Lights => (entity, call, u32::from(cells[2] as u32 != 0)),
        };
        match self.values.iter_mut().find(|v| (v.0, v.1) == (key, of)) {
            Some(known) if known.2 == value => return None,
            Some(known) => known.2 = value,
            None => {
                if self.values.len() == MODELS {
                    self.values.remove(0);
                }
                self.values.push((key, of, value));
            }
        }
        let what = match call {
            RadioOn | EmitterOn => Switched::On,
            RadioOff | EmitterOff => Switched::Off,
            RadioStation | EmitterStation => Switched::Tuned,
            Group => self.by_name(value),
            Lights => if value != 0 { Switched::Off } else { Switched::On },
        };
        let place = if of == entity { natives.place(entity) } else { None };
        // A radio at an unknown position needs as much evidence as a light.
        let light = place.is_none() || matches!(call, Lights);
        Some(Change { what, light, radio: !matches!(call, Group | Lights), heard: false, place, source: "a script", name: (call as u64) << 32 | u64::from(value) })
    }

    /// Selects the change that the player has caused, at most one.
    fn judge(&mut self, at: f64, me: &One, changes: Vec<Change>) -> Option<(Switched, bool)> {
        let lately = |then: f64, long: f64| (0.0..long).contains(&(at - then));
        let evidence = Evidence { used: lately(self.used, USED_FOR), reached: self.reached.iter().any(|then| lately(*then, REACHED_FOR)), stands: self.speed < STANDS, wheel: lately(self.wheel, WHEEL_FOR) };
        let mut told = None;
        for change in changes {
            let same = match change.what {
                Switched::Tuned => lately(self.tuned, TUNED_APART) || lately(self.told, TUNES_AFTER),
                _ => lately(self.told, APART),
            };
            let away = change.place.map(|place| distance(place, me.place));
            let felt = if away.is_some_and(|away| away > if change.light { FAR } else { REACH }) {
                "too far away"
            } else if !evidence.enough(&change) {
                "not the player"
            } else if same || change.heard && lately(self.elsewhere, FOLLOWS) {
                "the same switch"
            } else {
                if change.radio && !change.heard {
                    self.elsewhere = at;
                }
                *(if change.what == Switched::Tuned { &mut self.tuned } else { &mut self.told }) = at;
                told = Some((change.what, self.is_right(&change)));
                "felt"
            };
            let speed = self.speed;
            self.log(format_args!("{:?}: {} {:#x}, {away:.1?} m away, {evidence:?}, {speed:.1} m/s: {felt}", change.what, change.source, change.name));
        }
        told
    }

    /// The hand that is closer to a radio; for a light, the hand that was stretched out last. If this is not known, the
    /// right one.
    fn is_right(&self, change: &Change) -> bool {
        match (change.place.filter(|_| !change.light), self.hands) {
            (Some(place), Some([left, right])) => distance(right, place) <= distance(left, place) + 0.05,
            _ => self.reached[1] >= self.reached[0],
        }
    }
}

/// Registers for the calls that switch radios and lamps. Also called in the script's first frame (lib.rs).
pub(crate) fn listen(api: &Api) {
    for (id, _) in WATCHED {
        let _ = api.has(id) && api.watch(id, called);
    }
}

/// Called by small.rs each frame.
pub(crate) fn poll(api: &Api, ped: Entity) {
    static SWITCHES: Mutex<Switches> = Mutex::new(Switches::NEW);
    /// Time of the last subscription to the calls (ms). It is repeated, as a reload of the hook removes it.
    static SUBSCRIBED: AtomicU64 = AtomicU64::new(0);
    let mut switches = SWITCHES.lock().unwrap_or_else(|e| e.into_inner());
    let base = crate::title::base();
    let there = || Some((f64::from(clock(base)?) / 1000.0, one(player_ped(base)?, PEOPLE)?));
    // Only on foot and outside of cutscenes (haptics/items.rs).
    let Some((at, me)) = Some(()).filter(|_| base != 0 && listens()).and_then(|_| there()) else {
        switches.rest();
        switches.seen = None;
        return;
    };
    // SAFETY: a plain query.
    let ms = unsafe { GetTickCount64() };
    if ms.saturating_sub(SUBSCRIBED.load(Relaxed)) >= 10_000 {
        SUBSCRIBED.store(ms, Relaxed);
        listen(api);
    }
    if let Some((what, right)) = switches.frame(base, at, &me, &Script(api, ped)) {
        switched(what, if right { Hand::Right } else { Hand::Left });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::falls::tests::{Street, number};
    use crate::ground::tests::WHO;
    use std::cell::RefCell;
    use Switched::*;

    const FPS: f64 = 30.0;
    /// The calls of the scripts share one queue, so these tests run one after the other.
    static ONE: Mutex<()> = Mutex::new(());

    /// Simulated memory of the title: a room with the player, objects with lamps, and light groups.
    struct Room {
        street: Street,
        list: usize,
        user: usize,
        lamps: usize,
        tasks: usize,
        entries: usize,
    }
    /// Size of an object's component in this memory.
    const LONG: usize = 0x400;
    /// Number of objects, number of light groups, and sizes of smaller tables.
    const MANY_THINGS: usize = 24;
    const GROUPS: usize = 300;
    const FEW: [usize; 2] = [40, 5];

    impl Room {
        fn new() -> Self {
            let mut street = Street::new();
            let t = &mut street.title;
            let components = t.sorts((0x6_0000, 0xABB_EECC), WHO, &[(KNOWS, 0x200), (0x46, 0x800)]);
            t.put(components[0] + LIST.0, t.base() + LIST.1);
            // Components of each object: the first one for its user, the third one for its lamps (falls.rs uses the
            // second one).
            let base = t.base();
            let told = peek::<[u32; 14]>(base + TOLD).unwrap();
            let (places, lists) = (both(told[8], told[9]), both(told[12], told[13]));
            let (user, lamps) = (t.lump(LONG * 32), t.lump(LONG * 32));
            (t.at(TOLD + USED, 0u8), t.at(TOLD + LAMPS, 2u8), t.put(lists, [user, LONG]), t.put(lists + 32, [lamps, LONG]));
            for n in 0..32 {
                (t.put(places + 2 * (3 * n), u16::MAX), t.put(places + 2 * (3 * n + 2), u16::MAX));
            }
            // Models with a name and a size: object n has the model name 0x1000 + n and is 0.4 m long.
            let models = t.lump(8 * 32);
            t.at(0x76D_5C98, [models, 8]);
            for n in 0..32 {
                let (model, info) = (t.lump(0x60), t.lump(0x68));
                (t.put(model + 0x30, [[-0.2f32, -0.1, -0.05, 0.0], [0.2, 0.1, 0.05, 0.0]]), t.put(model + 0x5C, n as u32));
                (t.put(models + 8 * n, info), t.put(info + 0x60, 0x1000 + n as u64), t.put(street_at(base, n) + 0x20, model));
            }
            let entries = t.lump(24 * GROUPS);
            let (libraries, groups, states) = (t.lump(64), t.lump(64 * GROUPS), t.lump(32 * 8));
            (t.at(ENTRIES, [GROUPS as u32; 2]), t.at(ENTRIES + 8, entries), t.at(LIBRARIES, libraries));
            (t.put(libraries + 32 + 8, groups), t.put(libraries + 32 + 0x10, 0xABCDu32));
            for (i, state) in [0x11u32, ON[1], OFF[1], 0x44].into_iter().enumerate() {
                (t.put(states + 16 * i, state), t.put(states + 32 * i + 128, 0x9000 + i as u32));
            }
            for n in 0..GROUPS {
                (t.put(groups + 64 * n + 8, states), t.put(groups + 64 * n + 0x18, states + 128), t.put(groups + 64 * n + 0x30, 0x7000 + n as u32));
                t.put(entries + 24 * n, [1u32, n as u32, 0, 0, 0, 0]);
            }
            Self { street, list: components[0], user, lamps, tasks: components[1], entries }
        }

        fn base(&self) -> usize {
            self.street.title.base()
        }

        /// Places these objects near the player, at positions relative to the player's feet.
        fn has(&self, things: &[(u32, Pos)]) {
            let t = &self.street.title;
            t.put(self.list + LIST.0 + 0x68, things.len() as u32);
            for (i, &(n, place)) in things.iter().enumerate() {
                t.put(self.list + LIST.0 + 8 + 4 * i, number(THINGS, n));
                self.street.stands(self.street.at(THINGS, n), place);
            }
        }

        /// Adds this component to the object and returns its address.
        fn part(&self, n: u32, which: usize) -> usize {
            let told = peek::<[u32; 14]>(self.base() + TOLD).unwrap();
            self.street.title.put(both(told[8], told[9]) + 2 * (3 * n as usize + which), n as u16);
            [self.user, 0, self.lamps][which] + LONG * n as usize
        }

        /// Adds lamps to the object and returns their addresses.
        fn lights(&mut self, n: u32, many: usize) -> Vec<usize> {
            let at = self.part(n, 2);
            let t = &mut self.street.title;
            let list = t.lump(8 * many);
            let lamps: Vec<usize> = (0..many).map(|_| t.lump(0x120)).collect();
            lamps.iter().enumerate().for_each(|(i, lamp)| t.put(list + 8 * i, *lamp));
            (t.put(at + COUNT, many as u32), t.put(at + COUNT + 4, list));
            lamps
        }

        fn group(&self, n: usize, place: u32, flags: u32) {
            self.street.title.put(self.entries + 24 * n, [1u32, n as u32, 0, place, 0, flags]);
        }

        /// Sets the object with which the title runs an interaction of the player.
        fn interaction(&mut self, with: Option<u32>) {
            let t = &mut self.street.title;
            let (list, task) = (t.lump(0x60), t.lump(0x400));
            (t.put(self.tasks + 0x650, if with.is_some() { list } else { 0 }), t.put(list + 0x20, task), t.put(task + 0xD0, 0x0Du32), t.put(task + 0x198, with.map_or(0, |n| number(THINGS, n))));
        }
    }
    fn street_at(base: usize, n: usize) -> usize {
        pool(base, THINGS).unwrap().find(number(THINGS, n as u32)).unwrap()
    }

    /// Results of the simulated queries: the models that are radios, whether each is on, and its station; and the
    /// hands, relative to the player.
    #[derive(Default)]
    struct World {
        radios: Vec<(u64, bool, u32)>,
        hands: [Pos; 2],
        armed: bool,
        asked: u32,
        wheel: bool,
        clicked: bool,
        station: usize,
    }
    const AT_REST: [Pos; 2] = [[-0.25, 0.05, 0.9], [0.25, 0.05, 0.9]];
    const REACHES: [Pos; 2] = [[-0.25, 0.05, 0.9], [0.1, 0.55, 1.2]];
    const FEET: Pos = [3000.0, -900.0, 13.0];

    impl Natives for RefCell<World> {
        fn entity(&self, model: u64, _: Pos) -> Entity {
            [model, 1]
        }
        fn radio(&self, of: Entity) -> (bool, u32) {
            self.borrow_mut().asked += 1;
            self.borrow().radios.iter().find(|r| r.0 == of[0]).map_or((false, 0), |r| (r.1, if r.1 { r.2 } else { 0 }))
        }
        fn place(&self, of: Entity) -> Option<Pos> {
            // Entity n of the scripts is n metres north of the player.
            Some([FEET[0], FEET[1] + of[0] as f32, FEET[2]])
        }
        fn hands(&self) -> Option<[Pos; 2]> {
            Some(self.borrow().hands.map(|h| std::array::from_fn(|i| h[i] + [FEET[0], FEET[1], FEET[2] - 1.0][i])))
        }
        fn armed(&self) -> bool {
            self.borrow().armed
        }
        fn wheel(&self) -> bool {
            self.borrow().wheel
        }
        fn clicked(&self) -> bool {
            self.borrow().clicked
        }
        fn station(&self) -> usize {
            self.borrow().station
        }
    }

    /// Runs the frames from `from` to `to` (s) and calls `also` before each of them. Returns each detected switch with
    /// its time (s), and whether it was made with the right hand.
    fn run(room: &mut Room, world: &RefCell<World>, switches: &mut Switches, [from, to]: [f64; 2], mut also: impl FnMut(f64, &mut Room, &mut World)) -> Vec<(f64, Switched, bool)> {
        let mut told = Vec::new();
        for n in (from * FPS).round() as u32..(to * FPS).round() as u32 {
            let t = f64::from(n) / FPS;
            also(t, room, &mut world.borrow_mut());
            let me = one(room.street.title.player, PEOPLE).unwrap();
            told.extend(switches.frame(room.base(), 700.0 + t, &me, world).map(|(what, right)| ((t * 100.0).round() / 100.0, what, right)));
        }
        told
    }
    fn world() -> RefCell<World> {
        RefCell::new(World { hands: AT_REST, ..World::default() })
    }

    #[test]
    fn a_radio_is_switched_and_tuned() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let (mut room, world, mut switches) = (Room::new(), world(), Switches::NEW);
        // The radio is one of twelve objects, to the left of the player.
        room.has(&(0..12).map(|n| (n, if n == 4 { [-0.7, 0.3, 1.0] } else { [0.3 * n as f32, 1.2, 0.5] })).collect::<Vec<_>>());
        world.borrow_mut().radios = vec![(0x1004, false, 7)];
        let told = run(&mut room, &world, &mut switches, [0.0, 8.0], |t, _, w| {
            w.radios[0].1 = (2.0..5.0).contains(&t) || t >= 7.0;
            w.radios[0].2 = if t < 3.0 { 7 } else if t < 3.2 { 8 } else { 9 };
        });
        // At first it is not known to be a radio and is queried in turn, so it is detected within 0.2 s. After that it
        // is detected at once.
        assert_eq!(told.iter().map(|t| (t.1, t.2)).collect::<Vec<_>>(), [(On, false), (Tuned, false), (Tuned, false), (Off, false), (On, false)], "{told:?}");
        assert!((2.0..2.21).contains(&told[0].0) && told[1..].iter().zip([3.0, 3.2, 5.0, 7.0]).all(|(t, at)| t.0 == at), "{told:?}");
        // A radio that is already on when the player arrives has not been switched, and neither has one out of reach.
        let (mut switches, mut far_off) = (Switches::NEW, Switches::NEW);
        world.borrow_mut().radios[0].1 = true;
        assert_eq!(run(&mut room, &world, &mut switches, [0.0, 2.0], |_, _, _| ()), []);
        room.has(&[(4, [-2.8, 0.3, 1.0])]);
        assert_eq!(run(&mut room, &world, &mut far_off, [0.0, 3.0], |t, _, w| w.radios[0].1 = t < 1.0), []);
    }

    /// A lamp near the player changes. With a stretched hand or an interaction the player has caused it, otherwise the
    /// time of day or another ped.
    #[test]
    fn a_lamp_needs_evidence() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        for (hands, armed, used, felt) in [(REACHES, false, false, true), (AT_REST, false, false, false), (REACHES, true, false, false), (AT_REST, false, true, true)] {
            let (mut room, world, mut switches) = (Room::new(), world(), Switches::NEW);
            room.has(&[(1, [0.5, 0.9, 1.3]), (2, [1.0, 3.0, 2.4])]);
            let lamps = room.lights(2, 3);
            world.borrow_mut().armed = armed;
            let told = run(&mut room, &world, &mut switches, [0.0, 5.0], |t, room, w| {
                w.hands = if (1.8..2.1).contains(&t) || (3.8..4.1).contains(&t) { hands } else { AT_REST };
                if (t - 1.7).abs() < 0.01 && used {
                    room.interaction(Some(1));
                }
                lamps.iter().for_each(|lamp| room.street.title.put(lamp + LIT, u8::from((2.0..4.0).contains(&t)) | 4));
            });
            assert_eq!(told, if felt { vec![(2.0, On, true), (4.0, Off, true)] } else { vec![] }, "{hands:?} {armed} {used}");
        }
        // By the flag of the whole object, with the user that is stored in the object.
        let (mut room, world, mut switches) = (Room::new(), world(), Switches::NEW);
        room.has(&[(1, [0.5, 0.9, 1.3]), (2, [1.0, 3.0, 2.4])]);
        let (lamp, user, thing) = (room.lights(2, 1)[0], room.part(1, 0), room.street.at(THINGS, 2));
        room.street.title.put(lamp + LIT, 1u8);
        let told = run(&mut room, &world, &mut switches, [0.0, 3.0], |t, room, _| {
            room.street.title.put(user + USER, if t > 1.5 { 0x6_0000 | WHO } else { 0x1_FFFF });
            room.street.title.put(thing + DISABLED.0, if t >= 2.0 { 0xFFu32 } else { 0x7F });
        });
        assert_eq!(told, [(2.0, Off, true)]);
        assert_eq!(switches.uses, Some(Interaction { target: number(THINGS, 1), state: 0 }));
    }

    #[test]
    fn a_group_of_lights_is_switched() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let (mut room, world, mut switches) = (Room::new(), world(), Switches::NEW);
        world.borrow_mut().hands = REACHES;
        let told = run(&mut room, &world, &mut switches, [0.0, 9.0], |t, room, _| {
            let at = |s: f64| (t - s).abs() < 0.01;
            match () {
                // By the time of day: the table shows no switch.
                _ if at(1.0) => room.group(7, 3, 0),
                // Set to lights_on and lights_off, several groups at once.
                _ if at(2.0) => (290..295).for_each(|n| room.group(n, 1, 2)),
                _ if at(3.0) => (290..295).for_each(|n| room.group(n, 2, 2)),
                // Unknown names: each has the opposite meaning of the one before it.
                _ if at(4.0) => room.group(130, 0, 2),
                _ if at(5.0) => room.group(130, 3, 2),
                _ if at(6.0) => room.group(130, 0, 2),
                // Back to the schedule.
                _ if at(7.0) => room.group(290, 1, 0),
                _ => {}
            }
        });
        assert_eq!(told, [(2.0, On, true), (3.0, Off, true), (4.0, On, true), (5.0, Off, true), (6.0, On, true), (7.0, Off, true)]);
        assert_eq!(names(room.base(), &[1, 290, 0, 1, 0, 0]), Some([0x9001, 0x7000 + 290, 0xABCD]));
        // Without a stretched hand nothing counts. After a change of the table its entries are not known yet.
        world.borrow_mut().hands = AT_REST;
        assert_eq!(run(&mut room, &world, &mut switches, [9.0, 11.0], |t, room, _| if (t - 10.0).abs() < 0.01 { room.group(290, 1, 2) }), []);
        world.borrow_mut().hands = REACHES;
        assert_eq!(run(&mut room, &world, &mut switches, [11.0, 13.0], |t, room, _| if (t - 12.0).abs() < 0.01 { (room.group(290, 2, 2), room.street.title.at(ENTRIES + 4, 299u32)); }), []);
        // Small tables are read in parts of other sizes.
        for (n, many) in FEW.into_iter().enumerate() {
            let from = 20.0 + 4.0 * n as f64;
            room.street.title.at(ENTRIES + 4, many as u32);
            let mut other = Switches::NEW;
            let told = run(&mut room, &world, &mut other, [from, from + 3.0], |t, room, _| if (t - from - 2.0).abs() < 0.01 { room.group(many - 1, 1 + n as u32, 2) });
            assert_eq!(told, [(from + 2.0, [On, Off][n], true)], "{many} entries");
        }
    }

    /// Simulates a call of the title's scripts.
    fn call(which: Call, cells: &[u64]) {
        let id = WATCHED.iter().find(|w| w.1 == which).unwrap().0;
        // SAFETY: the number of cells is correct.
        unsafe { called(id, cells.as_ptr(), cells.len() as i32, std::ptr::null()) };
    }

    #[test]
    fn what_scripts_switch_counts_near_the_player() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let (mut room, world, mut switches) = (Room::new(), world(), Switches::NEW);
        let mut all = |hands: [Pos; 2], calls: &[(f64, Call, &[u64])]| {
            world.borrow_mut().hands = hands;
            let mut switches = std::mem::replace(&mut switches, Switches::NEW);
            run(&mut room, &world, &mut switches, [0.0, 4.0], |t, _, _| calls.iter().filter(|c| (c.0 - t).abs() < 0.01).for_each(|c| call(c.1, c.2)))
        };
        // A radio at a distance of one metre: it is switched on and its station is set, each twice, and it is switched
        // off.
        let radio = [(1.0, RadioOn, &[1, 5][..]), (1.5, RadioOn, &[1, 5]), (2.0, RadioStation, &[1, 5, 77]), (2.5, RadioStation, &[1, 5, 77]), (3.0, RadioOff, &[1, 5])];
        assert_eq!(all(AT_REST, &radio), [(1.0, On, true), (2.0, Tuned, true), (3.0, Off, true)]);
        // A radio at a distance of five metres; an emitter, a group and lights, without evidence and with it.
        assert_eq!(all(REACHES, &[(1.0, RadioOn, &[5, 5])]), []);
        let lights: [(f64, Call, &[u64]); 3] = [(1.0, EmitterOn, &[0xAAAA_0000_1234]), (2.0, Group, &[9, OFF[0] as u64]), (3.0, Lights, &[4, 5, 0])];
        assert_eq!(all(AT_REST, &lights), []);
        assert_eq!(all(REACHES, &lights), [(1.0, On, true), (2.0, Off, true), (3.0, On, true)]);
        // One switch, reported by three sources.
        assert_eq!(all(REACHES, &[(1.0, Group, &[9, ON[0] as u64]), (1.07, Lights, &[4, 5, 0]), (1.3, EmitterOn, &[7])]), [(1.0, On, true)]);
        // More calls than can be stored, with fewer cells than are read.
        (0..100).for_each(|n| call(Group, &[n]));
        let mut next = NEXT.load(Relaxed) - 100;
        assert_eq!(calls(&mut next).iter().map(|c| c.1[0]).collect::<Vec<_>>(), (84..100).collect::<Vec<_>>());
        assert!(calls(&mut next).is_empty());
    }

    /// The radio of a room, which is not an object: the loudspeakers' station changes while the radio wheel is open.
    #[test]
    fn the_radio_of_a_room_is_heard_in_its_loudspeakers() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        /// Runs for 9 s with the wheel open during `open`, and each station from its time (s) on.
        fn all(open: std::ops::Range<f64>, stations: &[(f64, usize)], calls: &[(f64, Call, &[u64])]) -> Vec<(f64, Switched)> {
            clicks(open, stations, calls, 9.0..9.0)
        }
        /// The same; the wheel has just clicked during `clicked`.
        fn clicks(open: std::ops::Range<f64>, stations: &[(f64, usize)], calls: &[(f64, Call, &[u64])], clicked: std::ops::Range<f64>) -> Vec<(f64, Switched)> {
            let (mut room, world, mut switches) = (Room::new(), world(), Switches::NEW);
            let told = run(&mut room, &world, &mut switches, [0.0, 9.0], |t, _, world| {
                (world.wheel, world.clicked) = (open.contains(&t), clicked.contains(&t));
                world.station = stations.iter().rev().find(|s| s.0 <= t).map_or(0, |s| s.1);
                calls.iter().filter(|c| (c.0 - t).abs() < 0.01).for_each(|(_, which, cells)| call(*which, cells));
            });
            told.into_iter().map(|(t, what, _)| (t, what)).collect()
        }
        let near = |told: &[(f64, Switched)], meant: &[(f64, Switched)]| told.len() == meant.len() && told.iter().zip(meant).all(|(a, b)| a.1 == b.1 && (0.0..0.2).contains(&(a.0 - b.0)));
        // Switched on, two other stations, off as the wheel closes.
        let told = all(2.0..5.0, &[(3.0, 2), (3.8, 5), (4.5, 1), (5.1, 0)], &[]);
        assert!(near(&told, &[(3.0, On), (3.8, Tuned), (4.5, Tuned), (5.1, Off)]), "{told:?}");
        // The wheel is only opened and closed. A gap while the same station is tuned in again, and one between two of them.
        assert_eq!(all(2.0..5.0, &[(0.0, 3)], &[]), []);
        assert_eq!(all(2.0..5.0, &[(0.0, 3), (3.0, 0), (3.06, 3)], &[]), []);
        assert!(near(&all(2.0..5.0, &[(0.0, 3), (3.0, 0), (3.2, 4)], &[]), &[(3.0, Off)]));
        // Without the wheel: a passing car with its radio on, or the player who walks into a room with one.
        assert_eq!(all(8.5..9.0, &[(1.0, 2), (3.0, 0), (5.0, 7)], &[]), []);
        // The click of the wheel as it opens belongs to the change that follows.
        assert!(near(&clicks(2.0..5.0, &[(0.0, 3), (2.6, 4), (4.0, 5)], &[], 2.3..3.2), &[(4.0, Tuned)]));
        // A call of the script reports the same change earlier.
        assert!(near(&all(2.0..5.0, &[(0.0, 3), (3.2, 4)], &[(3.0, EmitterStation, &[7, 0x1234])]), &[(3.0, Tuned)]));
    }

    #[test]
    fn nothing_is_observed_while_running() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let (mut room, world, mut switches) = (Room::new(), world(), Switches::NEW);
        room.has(&[(4, [0.4, 1.0, 1.0])]);
        (world.borrow_mut().hands, world.borrow_mut().radios) = (REACHES, vec![(0x1004, false, 7)]);
        let told = run(&mut room, &world, &mut switches, [0.0, 6.0], |t, room, w| {
            let player = room.street.title.player;
            // In a circle at 4 m/s from 1 to 3 s. The radio is switched on during this time, and off after it.
            let turn = if (1.0..3.0).contains(&t) { t as f32 * 8.0 } else { 0.0 };
            room.street.stands(player, [0.5 * turn.sin(), 0.5 * (1.0 - turn.cos()), 1.0]);
            w.radios[0].1 = (2.0..5.0).contains(&t);
            room.group(3, if t < 2.5 { 1 } else { 2 }, 2);
        });
        assert_eq!(told.iter().map(|t| t.1).collect::<Vec<_>>(), [Off], "{told:?}");
        // The clock does not advance, and restarts with another save.
        let me = one(room.street.title.player, PEOPLE).unwrap();
        world.borrow_mut().radios[0].1 = true;
        assert_eq!([switches.frame(room.base(), 706.0 - 1.0 / FPS, &me, &world), switches.frame(room.base(), 3.0, &me, &world), switches.frame(room.base(), 3.03, &me, &world)], [None; 3]);
        // Unknown contents of the memory.
        room.street.title.put(room.list + LIST.0, 5usize);
        room.street.title.at(ENTRIES + 8, 0x7FFF_FFFF_0000usize);
        let mut other = Switches::NEW;
        assert_eq!(run(&mut room, &world, &mut other, [0.0, 1.0], |_, _, _| ()), []);
        assert_eq!(run(&mut room, &world, &mut other, [1.0, 1.5], |_, room, _| room.street.title.at(TOLD + 0x30, 0x7FFF_FFFF_0000usize)), []);
        assert!(other.near.is_empty() && other.groups.was.iter().all(|entry| entry.is_none()));
    }

    /// Number of memory reads and of queries per frame in a room with many objects.
    #[test]
    fn a_full_room_takes_few_reads() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let (mut room, world, mut switches) = (Room::new(), world(), Switches::NEW);
        room.has(&(0..MANY_THINGS as u32).map(|n| (n, [0.12 * n as f32, 0.8, 0.5])).collect::<Vec<_>>());
        for n in 0..5 {
            room.lights(3 * n, 2);
        }
        let (mut most, mut sum) = (0, 0);
        for n in 0..90 {
            let before = crate::cost::CHECKS.load(Relaxed);
            run(&mut room, &world, &mut switches, [f64::from(n) / FPS, f64::from(n + 1) / FPS], |_, _, _| ());
            let reads = crate::cost::CHECKS.load(Relaxed) - before;
            (most, sum) = (most.max(reads), sum + reads);
        }
        println!("{most} reads at most, {} as a rule, {} questions about radios a frame", sum / 90, world.borrow().asked / 90);
        assert!(most < 110 && sum / 90 < 35, "{most} at most, {} as a rule", sum / 90);
    }
}
