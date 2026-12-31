//! The fittings of a vehicle, read once per script frame: the front light switch, the turn signals with their relay,
//! the bonnet and boot lids of the player's vehicle and of vehicles nearby, the windows, and a folding roof. The
//! effects are in haptics/fittings.rs.
//!
//! The title's memory (build 1.0.2.1) is only read: the lights and who switched each of them last, the opening ratio of
//! the lids, position and target of the moving parts. The vehicle is observed, not the input, so an operation is
//! detected however it is made: with the stick, on the dashboard or in the title's vehicle menu. Changes made by the
//! title itself, such as lights at dusk, are left out. For a folding roof, the moments at which its parts come to rest
//! are detected; these are its impacts. Groups that are switched off are not read. The state of the turn signals is also
//! passed on to the light bar (see [`signals`]). The headlights of other vehicles are read for beams.rs ([`shining`]).

use std::sync::atomic::{AtomicU8, AtomicU32, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use crate::ground::{both, its, its_by, skeleton, typed};
use crate::haptics::fittings::{Beam, Does, Fold, MOST, Pane, Side, Swing, does};
use crate::loader::peek;
use crate::passing::{Boxes, Near, near, rides};
use crate::vh::Api;

/// Components of a vehicle (see `its` in ground.rs): status flags; animation; doors and windows; lights; moving parts
/// such as window panes; tasks.
const MARKS: usize = 0x09;
const PLAYS: usize = 0x08;
const DOORS: usize = 0x0F;
const LIGHTS: usize = 0x1C;
const PARTS: usize = 0x1F;
const TASKS: usize = 0x2C;

/// Offset in the status flags and the bit that is set while a lamp of the turn signals is lit; it is not set while the
/// signals are off. The title plays the relay's sound whenever it changes.
const LIT: (usize, u32) = (0x18, 1 << 0x14);

/// Indices of the lights evaluated here, the hashes of their names, and the layout of an entry in the list of the
/// lights component (`A_LIGHT` bytes each): as 32-bit words, [2..4] is the address of the light's static data, which
/// holds the hash at `ITS_NAME`, and the low byte of [9] the number of its bit; the low 4 bits of the byte at `WHO` say
/// who switched it last.
const LEFT: usize = 0;
const RIGHT: usize = 1;
const HAZARD: usize = 2;
const FULL: usize = 3;
const NAMES: [u32; 4] = [0xE91D_4563, 0xF9C8_D7FC, 0x4549_7C0D, 0xE3A0_BAC9];
const A_LIGHT: usize = 0x28;
/// Offset of the list in that component: its length, and its address.
const LISTED: usize = 0x6C;
const ITS_NAME: usize = 0x10;
const WHO: usize = 0x25;
/// Values of `WHO` that count as the player: 3 is the player's own control, 4 a script, which includes the title's
/// vehicle menu. Others: 5 is another driver, 0xA the title itself.
const BY_PLAYER: [u8; 2] = [3, 4];

/// The lights of the player's vehicle: position of the front light switch (0 off, 1 automatic, 2 dipped), which of the
/// four lights are on, and whether the lamps of the turn signals are dark at the moment.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Lights {
    knob: u8,
    on: [bool; 4],
    dark: bool,
}

/// The list of lights, its length, and for each of the four lights the address of its entry and the number of its bit.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Listed {
    list: usize,
    many: u32,
    of: [Option<(usize, u8)>; 4],
}

impl Listed {
    fn new(list: usize, many: u32) -> Self {
        let mut all = Self { list, many, of: [None; 4] };
        for at in (0..many.min(64) as usize).map(|i| list.wrapping_add(i * A_LIGHT)) {
            let Some(is) = peek::<[u32; 10]>(at) else { continue };
            let name = peek::<u32>(both(is[2], is[3]).wrapping_add(ITS_NAME));
            if let Some(which) = NAMES.iter().position(|n| Some(*n) == name) {
                all.of[which] = Some((at, is[9] as u8)).filter(|l| l.1 < 64);
            }
        }
        all
    }

    /// Who switched this light last.
    fn who(&self, which: usize) -> Option<u8> {
        Some(peek::<u8>(self.of[which]?.0.wrapping_add(WHO))? & 0xF)
    }
}

/// The lights of the vehicle at address `vehicle`. `listed`: the list as last read; it is read again when its address
/// or its length changes.
fn lights(base: usize, vehicle: usize, listed: &mut Option<Listed>) -> Option<Lights> {
    let is = peek::<[u32; 30]>(its(base, vehicle, LIGHTS)?)?;
    let (many, list) = (is[27], both(is[28], is[29]));
    let found = match listed {
        Some(l) if (l.list, l.many) == (list, many) => *l,
        _ => *listed.insert(Listed::new(list, many)),
    };
    let on = u64::from(is[8]) | u64::from(is[9]) << 32;
    let marks = peek::<u32>(its(base, vehicle, MARKS)?.wrapping_add(LIT.0))?;
    Some(Lights { knob: (is[24] & 7) as u8, on: found.of.map(|l| l.is_some_and(|(_, bit)| on >> bit & 1 != 0)), dark: marks & LIT.1 == 0 })
}

impl Lights {
    /// Whether the turn signals on the left and on the right are switched on; the hazard lights are both.
    fn blinks(&self) -> [bool; 2] {
        [LEFT, RIGHT].map(|side| self.on[side] || self.on[HAZARD])
    }

    /// The hazard lights as [`SIGNALS`] holds them. `moves`: the vehicle moves; they then count as off. A turn signal on
    /// one side is not shown.
    fn signals(&self, moves: bool) -> u8 {
        match (self.blinks(), self.dark) {
            ([true, true], true) if !moves => 1,
            ([true, true], false) if !moves => 2,
            _ => 0,
        }
    }
}

/// Follows [`Lights::dark`] while the hazard lights are on. With the engine off the title no longer updates that flag,
/// although the lamps go on blinking; the rhythm is then generated here.
#[derive(Clone, Copy)]
struct Blinks {
    /// State of the flag, and since when it has had it (s). None: the hazard lights are off.
    flag: Option<(bool, f64)>,
}
/// Time for which the lamps are lit, and dark, in the title's rhythm (s), and the time without a change after which the
/// flag counts as stopped (s).
const BLINK: f64 = 0.385;
const STOPPED: f64 = 0.7;

impl Blinks {
    const NEW: Self = Self { flag: None };

    /// `now` with the state of the lamps at the time `at` (s). `lamps`: whether they are lit, from their animation; if that
    /// cannot be read, the flag is used.
    fn step(&mut self, now: Lights, lamps: Option<bool>, at: f64) -> Lights {
        if now.blinks() != [true, true] {
            self.flag = None;
            return now;
        }
        if let Some(lit) = lamps {
            self.flag = None;
            return Lights { dark: !lit, ..now };
        }
        let since = match self.flag {
            Some((dark, since)) if dark == now.dark => since,
            _ => at,
        };
        self.flag = Some((now.dark, since));
        let for_s = at - since;
        let turned = for_s >= STOPPED && (for_s / BLINK) as u64 % 2 == 1;
        Lights { dark: now.dark != turned, ..now }
    }
}

/// The title draws the lamps as an animation of textures: the first half of the frames is lit, the second half dark. The
/// flag [`LIT`] is derived from it, but only while the engine runs; the animation goes on without it.
///
/// `CLOCK` is the title's time in ms. Component of a vehicle with its animated textures: its type is at `TEXTURES` in the
/// component table; it has their number at +0x14 and their list at +0x18, `A_TEXTURE` bytes each. `IDS`: table of the
/// numbers that textures have in that list, by the hash of the name.
const CLOCK: usize = 0xABB_EF40;
const TEXTURES: usize = 0x5F;
const A_TEXTURE: usize = 0x28;
const IDS: usize = 0x763_B510;
/// Type of the diagnostic records of the lamps: clock, flag, result, and for each lamp the values of [`Texture`].
const NOTED: u8 = 13;
/// Frames per second at normal speed.
const FPS: f32 = 30.0;

/// The number of the texture with this hash, from the title's hash table: groups of 16 control bytes and 16 pairs of hash
/// and number.
fn texture(base: usize, hash: u32) -> Option<u32> {
    let groups = peek::<u32>(base + IDS).filter(|n| n.is_power_of_two() && *n <= 1 << 16)?;
    let list = peek::<usize>(base + IDS + 8)?;
    let mut group = hash >> 7 & (groups - 1);
    for _ in 0..groups.min(32) {
        let at = list.wrapping_add(group as usize * 0x90);
        let marks = peek::<[u8; 16]>(at)?;
        for (i, _) in marks.iter().enumerate().filter(|(_, m)| u32::from(**m) == hash & 0x7F) {
            let [name, id] = peek::<[u32; 2]>(at.wrapping_add(0x10 + 8 * i))?;
            if name == hash {
                return Some(id);
            }
        }
        // A group with a free place ends the search.
        if marks.contains(&0x80) {
            return None;
        }
        group = (group + 1) & (groups - 1);
    }
    None
}

/// An animated texture: when it was started (s; 0: in step with the clock), the time of its last update, its offset (s),
/// its number, frames, way of playing and flags, and its speed.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Texture {
    start: f32,
    last: f32,
    offset: f32,
    id: u32,
    frames: u16,
    mode: u8,
    flags: u8,
    speed: f32,
}

impl Texture {
    fn read(at: usize) -> Option<Self> {
        let is = peek::<[u32; 10]>(at)?;
        let speed = crate::building_doors::half(peek::<u16>(both(is[0], is[1]))?);
        let [start, last, offset] = [2, 3, 4].map(|i| f32::from_bits(is[i]));
        Some(Self { start, last, offset, id: is[5] & 0x7F, frames: is[7] as u16, mode: (is[9] >> 16) as u8, flags: (is[9] >> 24) as u8, speed })
    }

    /// Position in the animation at `now` (s), 0 to 1, computed as by the title. None: not one that blinks.
    fn phase(&self, now: f32) -> Option<f32> {
        let speed = if self.mode == 3 || self.speed <= 0.0 { 1.0 } else { self.speed };
        let normal = f32::from(self.frames) / FPS;
        let long = normal / speed;
        // Its time is set from elsewhere.
        let now = if self.flags & 8 != 0 { self.last } else { now };
        let offset = if self.mode == 0 { self.offset / normal } else { 0.0 };
        let at = (now - self.start) / long - offset;
        ((0.3..=3.0).contains(&long) && at.is_finite()).then(|| at - at.floor())
    }
}

/// Maximum speed of a vehicle at rest, for its hazard lights (m/s).
const RESTING: f32 = 1.0;

/// The hazard lights of the stationary vehicle that the player sits in as its driver: 0 off, 1 their lamps are dark at the
/// moment, 2 lit.
static SIGNALS: AtomicU8 = AtomicU8::new(0);

/// Whether the lamps of the hazard lights are lit, for the light bar. None: they are off, the vehicle moves, or the
/// player does not drive.
pub(crate) fn signals() -> Option<bool> {
    [None, Some(false), Some(true)][usize::from(SIGNALS.load(Relaxed)).min(2)]
}

/// Changes of the lights since the previous frame.
struct Switches {
    was: Option<Lights>,
    /// Number of relay ticks since the signals were switched on (at most [`MOST`]), and whether the player switched
    /// them on.
    nth: u8,
    by_player: bool,
}

impl Switches {
    const NEW: Self = Self { was: None, nth: 0, by_player: false };

    /// Evaluates one frame. The closure tells whether the player switched the given light last. Returns the events of
    /// the front lights and of the turn signals.
    fn step(&mut self, now: Lights, by_player: impl Fn(usize) -> bool) -> [Option<Does>; 2] {
        let Some(was) = self.was.replace(now) else {
            // First look at this vehicle: signals that are already on count as on for some time, so their ticks are
            // weak from the start.
            (self.nth, self.by_player) = (MOST, true);
            return [None; 2];
        };
        let full = |l: &Lights| l.on[FULL];
        let front = if full(&now) != full(&was) && by_player(FULL) && (full(&now) || now.knob == was.knob) {
            Some(if full(&now) { Beam::Full } else { Beam::Back })
        } else if now.knob != was.knob {
            [Beam::Auto, Beam::Off, Beam::Dipped].get(usize::from(now.knob)).copied()
        } else {
            None
        };
        let ([left, right], [was_left, was_right]) = (now.blinks(), was.blinks());
        let relay = if left && !was_left || right && !was_right {
            let side = Side::of(left, right);
            self.by_player = by_player(HAZARD) && now.on[HAZARD] || by_player(LEFT) && now.on[LEFT] || by_player(RIGHT) && now.on[RIGHT];
            self.nth = 0;
            self.by_player.then_some(Does::Stalk(side, true))
        } else if (left, right) != (was_left, was_right) {
            // Reported whoever switches them off: the stalk also falls back by itself as the steering wheel returns.
            self.by_player.then_some(Does::Stalk(Side::of(was_left && !left, was_right && !right), false))
        } else if (left || right) && now.dark != was.dark && self.by_player {
            let nth = self.nth;
            self.nth = (nth + 1).min(MOST);
            Some(Does::Relay(Side::of(left, right), !now.dark, nth))
        } else {
            None
        };
        [front.map(Does::Lamps), relay]
    }
}

/// Tracks the movement of a part by its position and its target; 0 and 1 are the end positions.
#[derive(Clone, Copy)]
struct Goes {
    was: Option<[f32; 2]>,
    /// Position at the start of the movement; None while the part is at rest.
    from: Option<f32>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Went {
    Begins,
    /// The target is reached; true: at a higher value than at the start (for a window: further down).
    Lands(bool),
}
/// Distance from the target within which it counts as reached, and the shortest movement that is reported (share of the
/// whole travel).
const THERE: f32 = 0.004;
const FAR: f32 = 0.06;

impl Goes {
    const NEW: Self = Self { was: None, from: None };

    fn step(&mut self, [to, now]: [f32; 2]) -> Option<Went> {
        let there = (to - now).abs() < THERE;
        let Some([went_to, was]) = self.was.replace([to, now]) else {
            self.from = (!there).then_some(now);
            return None;
        };
        if (to - went_to).abs() > THERE && ((to - now).abs() > FAR || (now - was).abs() > FAR) {
            // A part that is at its target at once gives only the start event.
            self.from = (!there).then_some(now);
            return Some(Went::Begins);
        }
        let from = self.from.filter(|_| there)?;
        self.from = None;
        ((now - from).abs() > FAR).then_some(Went::Lands(now > from))
    }
}

/// What a moving part is: a window pane on one side, or the cover of a lamp.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Sort {
    Pane(Side),
    Cover,
}
/// Bones of the window panes by the hash of their names: front left and right, rear left and right, middle left and
/// right, sunroofs.
const WINDOWS: [(u32, Side); 8] = [
    (0xFF52_3403, Side::Left),
    (0x1DBB_DCCE, Side::Right),
    (0x9D59_7007, Side::Left),
    (0x8C67_3A77, Side::Right),
    (name("window_lm"), Side::Left),
    (name("window_rm"), Side::Right),
    (name("sunroof_f"), Side::Both),
    (name("sunroof_r"), Side::Both),
];
/// Bone numbers of the first six windows. From `PANES_AT` on, the doors component holds two bytes per window, both at a
/// constant less the bone number: at `MOVES` whether the pane moves gradually, at `IS_DOWN` whether it is down, which
/// is valid for panes that do not.
const PANES: [usize; 6] = [0x53, 0x54, 0x55, 0x56, 0x57, 0x58];
const PANES_AT: usize = 0x4C0;
const MOVES: usize = 0x6A;
const IS_DOWN: usize = 0x5E;
/// In the component of the moving parts: their number and the addresses of up to 32 of them. In a part: the address of
/// its function table (at 0; `A_PART` for the type evaluated here), the hash of its bone's name (at 0x0C), and from
/// `PART_GOES` on its target and, 8 bytes further, its position.
const MANY_PARTS: usize = 0x170;
const EACH_PART: usize = 0x70;
const A_PART: usize = 0x651_4390;
const PART_GOES: usize = 0xF4;
/// In the static data of a light: number and address of the list of parts that it moves; and the size of an entry,
/// which begins with the hash of a bone's name.
const ITS_PARTS: usize = 0x74;
const ONE_OF_THEM: usize = 0x0C;

/// The title's hash of a name (Jenkins one-at-a-time, lower case).
pub(crate) const fn name(of: &str) -> u32 {
    let (of, mut h, mut i) = (of.as_bytes(), 0u32, 0);
    while i < of.len() {
        h = h.wrapping_add(of[i].to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// A moving part: its address, what it is, and its movement.
struct Part {
    at: usize,
    sort: Sort,
    goes: Goes,
}

/// The window panes and lamp covers of `vehicle`, each with the hash of its bone's name. `covers`: the bones moved by
/// its lights.
fn parts(base: usize, vehicle: usize, covers: &[u32]) -> Vec<(u32, Part)> {
    let Some(at) = its(base, vehicle, PARTS) else { return Vec::new() };
    let many = peek::<u32>(at.wrapping_add(MANY_PARTS)).map_or(0, |n| n.min(32)) as usize;
    let of = |i: usize| {
        let at = peek::<usize>(at.wrapping_add(EACH_PART + 8 * i))?;
        let is = peek::<[u32; 4]>(at).filter(|is| both(is[0], is[1]) == base + A_PART)?;
        let pane = WINDOWS.iter().find(|w| w.0 == is[3]).map(|w| Sort::Pane(w.1));
        let sort = pane.or(covers.contains(&is[3]).then_some(Sort::Cover))?;
        Some((is[3], Part { at, sort, goes: Goes::NEW }))
    };
    (0..many).filter_map(of).collect()
}

/// Hashes of the bones moved by the vehicle's lights: the covers of its lamps.
fn covers(listed: &Listed) -> Vec<u32> {
    let mut all = Vec::new();
    for i in 0..listed.many.min(64) as usize {
        let Some(is) = peek::<[u32; 4]>(listed.list.wrapping_add(i * A_LIGHT)) else { break };
        let Some([many, low, high]) = peek::<[u32; 3]>(both(is[2], is[3]).wrapping_add(ITS_PARTS)) else { continue };
        for part in 0..many.min(8) as usize {
            all.extend(peek::<u32>(both(low, high).wrapping_add(part * ONE_OF_THEM)));
        }
    }
    all
}

/// Tracks a lid by its opening ratio (0 shut, 1 fully open).
#[derive(Clone, Copy)]
struct Lid {
    was: f32,
    /// Largest opening ratio since the lid was opened, and whether it has reached its upper end; time of the last look
    /// and of the last closing (s).
    most: f32,
    up: bool,
    at: f64,
    shut: f64,
}
/// Opening ratio up to which a lid counts as shut; and the least it must have been open for its closing to be reported
/// (below that it only rattles in its lock).
const SHUT: f32 = 0.015;
const OPEN: f32 = 0.10;
/// A lid has reached its upper end when it is open by at least `HIGH` and moves more slowly than `STANDS` (opening
/// ratio per second).
const HIGH: f32 = 0.45;
const STANDS: f32 = 0.12;
/// Minimum time between two closings, and the gap between two looks from which on the earlier state is discarded (s).
const AGAIN: f64 = 0.35;
const GAP: f64 = 0.6;

impl Lid {
    const NEW: Self = Self { was: f32::NAN, most: 0.0, up: false, at: f64::MIN, shut: f64::MIN };

    fn step(&mut self, at: f64, now: f32) -> Option<Swing> {
        let (was, took) = (std::mem::replace(&mut self.was, now), at - std::mem::replace(&mut self.at, at));
        if !(was.is_finite() && (0.0..GAP).contains(&took)) {
            (self.most, self.up) = (now, now > SHUT);
            return None;
        }
        self.most = self.most.max(now);
        if was <= SHUT && now > SHUT {
            (self.most, self.up) = (now, false);
            return Some(Swing::Opens);
        }
        if was > SHUT && now <= SHUT {
            let falls = self.most >= OPEN && at - self.shut > AGAIN;
            self.most = 0.0;
            if falls {
                self.shut = at;
            }
            return falls.then_some(Swing::Shuts);
        }
        if !self.up && now >= HIGH && now >= self.most - 0.01 && took > 0.0 && f64::from(now - was) / took < f64::from(STANDS) {
            self.up = true;
            return Some(Swing::Up);
        }
        None
    }
}

/// In the doors component: the number of doors and, 12 bytes further, the address of their list, `A_DOOR` bytes per
/// door. In a door, as 32-bit words: [2..4] the address of its movement state, [22] flags, [24] which door it is (4
/// bonnet, 5 boot). In the movement state, from byte 8 on: [0] the opening ratio, [4] flags. `TORN`: the bit in the
/// flags of the door and the one in those of the movement state; either says that the door is torn off.
const LIST: usize = 0x24;
const A_DOOR: usize = 0xC0;
const BONNET: u32 = 4;
const TORN: [u32; 2] = [1 << 18, 1];

/// Bonnet and boot of one vehicle; `told` holds the addresses of the movement state and of the flags of each (0: the
/// vehicle has no such lid).
struct Lids {
    of: Near,
    told: [[usize; 2]; 2],
    each: [Lid; 2],
}

impl Lids {
    fn new(base: usize, of: Near) -> Option<Self> {
        let is = peek::<[u32; 5]>(its_by(base, of.of, DOORS)?.wrapping_add(LIST))?;
        let (many, list) = (is[0].min(24) as usize, both(is[3], is[4]));
        let mut told = [[0; 2]; 2];
        for at in (0..many).map(|i| list.wrapping_add(i * A_DOOR)) {
            let door = peek::<[u32; 25]>(at)?;
            if let Some(told) = told.get_mut(door[24].wrapping_sub(BONNET) as usize) {
                *told = [both(door[2], door[3]), at + 0x58];
            }
        }
        (told != [[0; 2]; 2]).then_some(Self { of, told, each: [Lid::NEW; 2] })
    }

    /// Opening ratio of each lid; None if it does not exist or is torn off.
    fn open(&self) -> [Option<f32>; 2] {
        self.told.map(|[state, marks]| {
            let is = peek::<[u32; 5]>(state.wrapping_add(8)).filter(|_| state != 0)?;
            let torn = is[4] & TORN[1] != 0 || peek::<u32>(marks)? & TORN[0] != 0;
            Some(f32::from_bits(is[0])).filter(|r| !torn && (-0.1..2.0).contains(r)).map(|r| r.clamp(0.0, 1.0))
        })
    }

    /// Proximity, 0 to [`MOST`]: the maximum up to `AT_HAND`, 0 from `REACH` on (m). In the vehicle the player sits in
    /// it is 0.85 of the maximum, as the impact is transmitted through the body.
    fn near(&self) -> u8 {
        let near = ((REACH - self.of.off) / (REACH - AT_HAND)).clamp(0.0, 1.0);
        (f32::from(MOST) * if self.of.off == 0.0 { 0.85 } else { near }).round() as u8
    }

    /// Size class, an index into `SIZES` of haptics/fittings.rs.
    fn size(&self) -> u8 {
        [0.80, 1.16, 1.50].iter().filter(|s| self.of.large > **s).count() as u8
    }
}
const AT_HAND: f32 = 1.8;
const REACH: f32 = 4.5;
/// Interval at which the vehicles near the player are searched and the addresses of their lids are read again (s).
const LOOKS: f64 = 0.25;

/// Transform of a part relative to its parent: quaternion (0 to 3), position (4 to 6, m), scale (8 to 10).
type Place = [f32; 12];
/// Number of transforms read at once, and the largest number of parts that is accepted.
const AT_ONCE: usize = 16;
const MANY: usize = 512;

/// The movable parts of a vehicle's skeleton: address of its table, number of parts, and which of them do not belong to
/// the roof.
struct Bones {
    told: usize,
    many: usize,
    others: Vec<bool>,
    was: Vec<Place>,
    each: Vec<Move>,
}
#[derive(Clone, Copy, Default)]
struct Move {
    /// Highest speed of the current movement (m/s; 0: at rest) and the distance covered so far (m).
    top: f32,
    far: f32,
}
/// In the skeleton's table: the number of bones, followed by the number of movable parts. The address at its beginning
/// points to one [`Place`] per part relative to its parent, the same again in the vehicle's space with one more in
/// front, and for each bone the number of its part (16 bits). `ALL_OTHERS`: numbers of the bones that do not belong to
/// a roof, such as wheels, doors, windows and steering.
const MANY_BONES: usize = 0x1D4;
const ALL_OTHERS: [std::ops::RangeInclusive<usize>; 7] = [0..=2, 5..=78, 83..=92, 95..=95, 120..=122, 127..=130, 391..=394];
/// Speed from which a part counts as moving (m/s). It comes to rest below the first value of `RESTS` (m/s) or below the
/// second, a share of its highest speed. `ARM`: radius at which a rotation is converted into a distance (m). Movements
/// up to `SHORT` give no impact, those from `LONG` on the strongest (m).
const MOVING: f32 = 0.12;
const RESTS: (f32, f32) = (0.045, 0.14);
const ARM: f32 = 0.45;
const SHORT: f32 = 0.14;
const LONG: f32 = 1.4;

/// Distance between two transforms (m), with the rotation taken at the radius `ARM`.
fn went(a: &Place, b: &Place) -> f32 {
    let along = (4..7).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt();
    let same = (0..4).map(|i| a[i] * b[i]).sum::<f32>();
    // A quaternion and its negative are the same rotation.
    let apart = (0..4).map(|i| (a[i] - b[i] * same.signum()).powi(2)).sum::<f32>().sqrt();
    along + ARM * 4.0 * (apart / 2.0).min(1.0).asin()
}

impl Bones {
    /// From the skeleton instance of the vehicle (see ground.rs).
    fn new(base: usize, vehicle: usize) -> Option<Self> {
        let at = |of: usize, there: usize| peek::<usize>(of.wrapping_add(there)).filter(|p| *p != 0);
        let told = skeleton(base, vehicle)?;
        let [bones, many] = peek::<[u32; 2]>(told + MANY_BONES)?.map(|n| n as usize);
        if !(1..=MANY).contains(&many) || !(1..=4096).contains(&bones) {
            return None;
        }
        let which = at(told, 0)? + 2 * many * size_of::<Place>() + 0x30;
        // Table of the model that assigns a bone to each of the title's bone numbers.
        let numbers = at(at(at(vehicle, 0x20)?, 0xF8)?, 0)?;
        let mut others = vec![false; many];
        for number in ALL_OTHERS.into_iter().flatten() {
            let bone = peek::<i16>(numbers + 2 * number).and_then(|b| usize::try_from(b).ok()).filter(|b| *b < bones);
            let part = bone.and_then(|b| peek::<i16>(which + 2 * b)).and_then(|p| usize::try_from(p).ok());
            if let Some(other) = part.and_then(|p| others.get_mut(p)) {
                *other = true;
            }
        }
        Some(Self { told, many, others, was: Vec::with_capacity(many), each: vec![Move::default(); many] })
    }

    /// Current transforms of all parts. None if the table has changed or cannot be read.
    fn look(&self) -> Option<Vec<Place>> {
        let first = peek::<usize>(self.told)?;
        if peek::<u32>(self.told + MANY_BONES + 4)? as usize != self.many {
            return None;
        }
        let mut all = Vec::with_capacity(self.many + AT_ONCE);
        while all.len() < self.many {
            let at = first.wrapping_add(all.len() * size_of::<Place>());
            match peek::<[Place; AT_ONCE]>(at) {
                Some(some) => all.extend(some),
                // Fewer than `AT_ONCE` are left that can be read: one at a time.
                None => all.push(peek::<Place>(at)?),
            }
        }
        all.truncate(self.many);
        Some(all)
    }

    /// Evaluates the transforms `took` seconds after the previous ones. Returns the longest distance covered by a part
    /// that comes to rest now (m).
    fn step(&mut self, now: Vec<Place>, took: f32) -> Option<f32> {
        let was = std::mem::replace(&mut self.was, now);
        if was.len() != self.was.len() || !(0.001..0.5).contains(&took) {
            return None;
        }
        let mut lands = None;
        for (i, m) in self.each.iter_mut().enumerate().filter(|(i, _)| !self.others[*i]) {
            let far = went(&was[i], &self.was[i]);
            let fast = far / took;
            if m.top > 0.0 || fast > MOVING {
                (m.top, m.far) = (m.top.max(fast), m.far + far);
                if fast < RESTS.0.max(RESTS.1 * m.top) {
                    if m.far > SHORT {
                        lands = Some(lands.map_or(m.far, |l: f32| l.max(m.far)));
                    }
                    *m = Move::default();
                }
            }
        }
        lands
    }
}

/// In the tasks component: the address of the task list; in the list, the index of the active task and the address of
/// the first one; in a task, a word with its type in the low 11 bits and its state in bits 18 to 24. `A_ROOF`: the type
/// that moves a roof. `IS_AWAY`: offset and bit in the animation component that say that the roof is down.
const TO_DO: usize = 0x88;
const UNDER_WAY: usize = 0x10;
const FIRST_TASK: usize = 0x20;
const WHAT_IT_IS: usize = 0xD0;
const A_ROOF: u32 = 0x240;
const IS_AWAY: (usize, u8) = (0x1C0, 4);
/// In the model: the hash of the animation that folds the roof, the hash that stands for none, and a word that must be
/// 0 for a folding roof.
const FOLDS: usize = 0x250;
const FOLDS_NOT: u32 = 0x3ADB_3357;
const MARKED: usize = 0x1DC;

fn folds(vehicle: usize) -> bool {
    let model = peek::<usize>(vehicle.wrapping_add(0x20)).unwrap_or(0);
    let by = peek::<u32>(model.wrapping_add(FOLDS)).unwrap_or(0);
    by != 0 && by != FOLDS_NOT && peek::<u32>(model.wrapping_add(MARKED)) == Some(0)
}

/// State of the roof in the title's numbers: 0 up, 1 going down, 2 down, 3 going up; 4 to 6 as in `STATES` of top.rs.
fn roof(base: usize, vehicle: usize) -> Option<u8> {
    let task = || {
        let all = peek::<usize>(its(base, vehicle, TASKS)?.wrapping_add(TO_DO))?;
        let which = usize::try_from(peek::<i32>(all.wrapping_add(UNDER_WAY))?).ok()?;
        let is = peek::<u32>(peek::<usize>(all.wrapping_add(8 * which + FIRST_TASK))?.wrapping_add(WHAT_IT_IS))?;
        (is & 0x7FF == A_ROOF).then_some(((is << 7) as i32 >> 25) as u8).filter(|s| *s <= 6)
    };
    let away = || Some(if peek::<u8>(its(base, vehicle, PLAYS)?.wrapping_add(IS_AWAY.0))? & IS_AWAY.1 != 0 { 2 } else { 0 });
    task().or_else(away)
}

/// Tracks the movement of a folding roof.
struct Folds {
    was: Option<u8>,
    /// While it moves: the start (s), its parts (None if they cannot be read), and the time of the last look (s).
    moves: Option<(f64, Option<Bones>, f64)>,
    /// Time of the last impact (s).
    landed: f64,
}
/// Parts that come to rest within `TOGETHER` seconds are one impact. During the first `LATCHES` seconds of a movement
/// none is reported, as the effect of the latches is played then.
const TOGETHER: f64 = 0.09;
const LATCHES: f64 = 0.30;

impl Folds {
    const NEW: Self = Self { was: None, moves: None, landed: f64::MIN };

    /// Evaluates one frame at `at` (s). `is`: state of the roof; `bones` finds its parts.
    fn step(&mut self, at: f64, is: u8, bones: impl FnOnce() -> Option<Bones>) -> Option<Does> {
        let was = self.was.replace(is)?;
        if matches!(is, 1 | 3) && self.moves.is_none() {
            self.moves = Some((at, bones(), at));
            // No start event if the roof was already moving when the vehicle was entered. After a stop on the way
            // `moves` is still set, so that continuing is not a second start.
            return (was != is).then_some(Does::Roof(Fold::Begins));
        }
        if matches!(is, 0 | 2) {
            return self.moves.take().map(|_| Does::Roof(if is == 2 { Fold::Down } else { Fold::Up }));
        }
        let (since, bones, looked) = self.moves.as_mut()?;
        let all = bones.as_mut()?;
        let Some(now) = all.look() else {
            *bones = None;
            return None;
        };
        let far = all.step(now, (at - std::mem::replace(looked, at)) as f32)?;
        if at - *since < LATCHES || at - self.landed < TOGETHER {
            return None;
        }
        self.landed = at;
        Some(Does::Lands((f32::from(MOST) * ((far - SHORT) / (LONG - SHORT)).clamp(0.0, 1.0)).round() as u8))
    }
}

/// The vehicle the player sits in.
struct Car {
    at: usize,
    listed: Option<Listed>,
    switches: Switches,
    parts: Vec<(u32, Part)>,
    /// Windows whose panes change position at once: which of the six these are, and whether each was down at the last
    /// look.
    panes: Option<([bool; 6], [bool; 6])>,
    /// Whether the vehicle has a folding roof.
    folds: bool,
    roof: Folds,
    blinks: Blinks,
    /// The numbers of the textures of the left and the right turn signal.
    lamps: [Option<u32>; 2],
    /// Diagnostic records left for this vehicle, and the last one: its time (s) and whether the lamps were lit.
    told: (u32, f64, bool),
}

/// Longest time after the last use of a light switch at which the arrival of a lamp cover is attributed to it (s).
const SOON: f64 = 4.0;

impl Car {
    fn new(base: usize, at: usize) -> Self {
        let (mut listed, folds) = (None, folds(at));
        lights(base, at, &mut listed);
        let parts = parts(base, at, &listed.map_or(Vec::new(), |l| covers(&l)));
        let panes = its(base, at, DOORS).and_then(|d| peek::<[u8; 32]>(d.wrapping_add(PANES_AT)));
        let panes = panes.map(|p| (PANES.map(|id| p[MOVES - id] == 0), PANES.map(|id| p[IS_DOWN - id] != 0)));
        if crate::haptics::measure::ON {
            let known: Vec<String> = listed.iter().flat_map(|l| l.of).zip(["left", "right", "hazard", "full"]).filter_map(|(l, name)| Some(format!("{name} {}", l?.1))).collect();
            let moves: Vec<String> = parts.iter().map(|(bone, p)| format!("{bone:08X} {:?}", p.sort)).collect();
            let many = its(base, at, PARTS).and_then(|p| peek::<u32>(p.wrapping_add(MANY_PARTS)));
            tell(format_args!("the player sits in one with {} lights ({}), {many:?} moving parts ({}), panes {panes:?}, a roof that folds: {folds}, its bones: {:?}",
                listed.map_or(0, |l| l.many), known.join(", "), moves.join(", "), folds.then(|| Bones::new(base, at).map(|b| (b.many, b.others.iter().filter(|o| **o).count())))));
        }
        Self { at, listed, switches: Switches::NEW, parts, panes, folds, roof: Folds::NEW, blinks: Blinks::NEW, lamps: [LEFT, RIGHT].map(|side| texture(base, NAMES[side])), told: (400, 0.0, false) }
    }

    /// Evaluates the lights for one frame. `switched`: when the player last used a light switch (s). `felt`: whether
    /// their effects are switched on. Returns the state of the turn signals (see [`SIGNALS`]).
    fn lights(&mut self, base: usize, at: f64, switched: &mut f64, felt: bool) -> u8 {
        let Some(now) = lights(base, self.at, &mut self.listed) else { return 0 };
        // The lamps as they are drawn: with the engine off, the title's flag does not change.
        let lamps = if now.blinks() != [false; 2] { self.lit(base, &now, at) } else { None };
        let now = Lights { dark: lamps.map_or(now.dark, |lit| !lit), ..now };
        let listed = self.listed;
        let who = |which: usize| listed.and_then(|l| l.who(which));
        for what in self.switches.step(now, |which| who(which).is_none_or(|who| BY_PLAYER.contains(&who))).into_iter().flatten() {
            if !matches!(what, Does::Relay(..)) {
                *switched = at;
            }
            if !matches!(what, Does::Relay(_, _, 4..)) {
                tell(format_args!("{what:?}; {now:?}, last switched by {:?}", [LEFT, RIGHT, HAZARD, FULL].map(who)));
            }
            if felt {
                feels(what);
            }
        }
        self.blinks.step(now, lamps, at).signals(crate::ride::speed().is_some_and(|v| v > RESTING))
    }

    /// Whether the lamps of the turn signals are lit, from their animated textures. None: they cannot be read.
    fn lit(&mut self, base: usize, now: &Lights, at: f64) -> Option<bool> {
        let of = typed(base, self.at, TEXTURES)?;
        let (many, list) = (peek::<u32>(of.wrapping_add(0x14))?, peek::<usize>(of.wrapping_add(0x18))?);
        let clock = peek::<u32>(base + CLOCK)? as f32 * 0.001;
        let found: Vec<(Texture, f32)> = (0..many.min(64) as usize)
            .filter_map(|i| Texture::read(list.wrapping_add(i * A_TEXTURE)))
            .filter(|t| self.lamps.iter().zip(now.blinks()).any(|(id, on)| on && *id == Some(t.id)))
            .filter_map(|t| Some((t, t.phase(clock)?)))
            .collect();
        let lit = found.iter().any(|(_, phase)| *phase < 0.5);
        // Every change, and twenty times a second beside it, as the flag may change at another time.
        if crate::haptics::measure::ON && self.told.0 > 0 && (lit != self.told.2 || at - self.told.1 >= 0.05) {
            if lit != self.told.2 && self.told.0 > 300 {
                tell(format_args!("lamps lit: {lit}, flag {}, clock {clock:.3}, {found:?}", !now.dark));
            }
            self.told = (self.told.0 - 1, at, lit);
            let flags = its(base, self.at, MARKS).and_then(|m| peek::<u32>(m.wrapping_add(LIT.0))).map_or(0, |m| m & LIT.1);
            let mut bytes: Vec<u8> = [clock.to_bits(), flags, u32::from(lit)].into_iter().flat_map(u32::to_le_bytes).collect();
            for (t, phase) in found.iter().take(2) {
                bytes.extend([t.start, t.last, t.offset, t.speed, *phase].into_iter().flat_map(f32::to_le_bytes));
                bytes.extend([t.id as u8, t.frames as u8, t.mode, t.flags]);
            }
            crate::haptics::measure::note(NOTED, &bytes);
        }
        (!found.is_empty()).then_some(lit)
    }

    /// Evaluates the windows and the lamp covers for one frame.
    fn panes(&mut self, base: usize, at: f64, [lights, windows]: [bool; 2], switched: f64) {
        // Simultaneous events of the same type are merged into one; both sides together are `Side::Both`.
        let mut sides = [[false; 2]; PANE.len()];
        let mut adds = |which: usize, side: Side| {
            let of = [side != Side::Right, side != Side::Left];
            sides[which] = [0, 1].map(|i| sides[which][i] || of[i]);
        };
        let mut hides = false;
        for (_, part) in &mut self.parts {
            let wanted = if matches!(part.sort, Sort::Cover) { lights } else { windows };
            let Some([to, _, now]) = peek::<[f32; 3]>(part.at + PART_GOES).filter(|n| wanted && n.iter().all(|x| x.is_finite())) else {
                part.goes = Goes::NEW;
                continue;
            };
            match (part.sort, part.goes.step([to, now])) {
                (Sort::Pane(side), Some(Went::Begins)) => adds(0, side),
                (Sort::Pane(side), Some(Went::Lands(down))) => adds(if down { 2 } else { 1 }, side),
                (Sort::Cover, Some(Went::Lands(_))) => hides |= at - switched < SOON,
                _ => {}
            }
        }
        if let Some((at_once, was)) = self.panes.as_mut().filter(|p| windows && p.0.contains(&true))
            && let Some(p) = its(base, self.at, DOORS).and_then(|d| peek::<[u8; 32]>(d.wrapping_add(PANES_AT)))
        {
            for (i, id) in PANES.into_iter().enumerate().filter(|(i, _)| at_once[*i]) {
                let down = p[IS_DOWN - id] != 0;
                if std::mem::replace(&mut was[i], down) != down {
                    adds(0, if i % 2 == 0 { Side::Left } else { Side::Right });
                }
            }
        }
        for ([left, right], pane) in sides.into_iter().zip(PANE).filter(|(s, _)| *s != [false; 2]) {
            says(Does::Window(Side::of(left, right), pane));
        }
        if hides {
            says(Does::Hides);
        }
    }
}
const PANE: [Pane; 3] = [Pane::Goes, Pane::Up, Pane::Down];

/// Complete state of this module.
struct Watch {
    car: Option<Car>,
    switched: f64,
    lids: Vec<Lids>,
    boxes: Boxes,
    looked: f64,
}

impl Watch {
    const NEW: Self = Self { car: None, switched: f64::MIN, lids: Vec::new(), boxes: Boxes::NEW, looked: f64::MIN };

    /// Evaluates one frame at `at` (s). The flags: whether the effects of lights, of lids, and of windows and roofs are
    /// switched on. `shown`: whether the light bar shows the turn signals. Returns their state (see [`SIGNALS`]).
    fn look(&mut self, base: usize, at: f64, [lights, lids, windows]: [bool; 3], shown: bool) -> u8 {
        let sits = rides(base).filter(|_| lights || windows || shown);
        let mut signals = 0;
        if self.car.as_ref().map(|c| c.at) != sits {
            self.car = sits.map(|vehicle| Car::new(base, vehicle));
        }
        if let Some(car) = &mut self.car {
            if lights || shown {
                signals = car.lights(base, at, &mut self.switched, lights);
            }
            car.panes(base, at, [lights, windows], self.switched);
            if windows && car.folds && let Some(is) = roof(base, car.at) {
                let was = car.roof.was;
                if let Some(what) = car.roof.step(at, is, || Bones::new(base, car.at)) {
                    says(what);
                }
                if was != Some(is) {
                    tell(format_args!("the roof is at {is} after {was:?}"));
                }
            }
        }
        if !lids {
            self.lids.clear();
            return signals;
        }
        if !(0.0..LOOKS).contains(&(at - self.looked)) {
            self.looked = at;
            let mut were = std::mem::take(&mut self.lids);
            for of in near(base, &mut self.boxes, REACH).into_iter().take(3) {
                let Some(mut now) = Lids::new(base, of) else { continue };
                if let Some(i) = were.iter().position(|w| w.of.of == of.of) {
                    now.each = were.swap_remove(i).each;
                }
                self.lids.push(now);
            }
        }
        for lids in &mut self.lids {
            let (open, near, size) = (lids.open(), lids.near(), lids.size());
            for (i, lid) in lids.each.iter_mut().enumerate() {
                let Some(open) = open[i] else {
                    *lid = Lid::NEW;
                    continue;
                };
                let was = lid.was;
                if let Some(swing) = lid.step(at, open).filter(|_| near > 0) {
                    tell(format_args!("from {was:.3} to {open:.3}, {:.1} m off, {:.2} large", lids.of.off, lids.of.large));
                    says(Does::Lid { boot: i == 1, does: swing, near, size });
                }
            }
        }
        signals
    }
}

/// Passes an event on to the sound side and to the diagnostic output.
fn says(what: Does) {
    tell(format_args!("{what:?}"));
    feels(what);
}

/// Number of events so far, without the relay's ticks.
static TIMES: AtomicU32 = AtomicU32::new(0);

fn feels(what: Does) {
    if !matches!(what, Does::Relay(..)) {
        TIMES.fetch_add(1, Relaxed);
    }
    does(what);
}

// ---- The headlights of any vehicle, for beams.rs ---------------------------

/// Numbers of the bits of the dipped lights and of the full beam, which are the same for all vehicles.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Headlights {
    dipped: u8,
    full: u8,
}

/// The lights of a vehicle in one frame: the vehicle to which they belong, the bits of those that are on, and of those that are
/// held in their state; and its light switch (see [`Lights`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Shining {
    pub whose: usize,
    pub on: u64,
    pub held: u64,
    pub knob: u8,
}

/// The component with the lights of the vehicle with this id.
pub(crate) fn lights_of(base: usize, number: u32) -> Option<usize> {
    its_by(base, number, LIGHTS)
}

/// Reads the lights of a vehicle, at one go. `lights`: the address of the component.
pub(crate) fn shining(lights: usize) -> Option<Shining> {
    let is = peek::<[u64; 12]>(lights.wrapping_add(8))?;
    Some(Shining { whose: is[0] as usize, on: is[3], held: is[4], knob: is[11] as u8 & 7 })
}

/// The title's list of the lights of a vehicle: the name of each, the number of its bit, and who switched it last.
pub(crate) fn listed(lights: usize) -> impl Iterator<Item = (u32, u8, u8)> {
    let [many, low, high] = peek::<[u32; 3]>(lights.wrapping_add(LISTED)).unwrap_or([0; 3]);
    (0..many.min(64) as usize).filter_map(move |i| {
        let is = peek::<[u32; 10]>(both(low, high).wrapping_add(i * A_LIGHT))?;
        Some((peek::<u32>(both(is[2], is[3]).wrapping_add(ITS_NAME))?, is[9] as u8, (is[9] >> 8) as u8 & 0xF)).filter(|l| l.1 < 64)
    })
}

/// Name of the dipped lights.
const DIPPED: u32 = 0xC6A2_C4F2;

/// The bits of the headlights, from the list of the lights of any vehicle that has both kinds.
pub(crate) fn headlights(lights: usize) -> Option<Headlights> {
    let [dipped, full] = [DIPPED, NAMES[FULL]].map(|name| listed(lights).find(|l| l.0 == name).map(|l| l.1));
    Some(Headlights { dipped: dipped?, full: full? })
}

impl Headlights {
    /// Who has switched lights that the title switches by itself.
    pub(crate) const BY_ITSELF: u8 = 0xA;

    /// Which headlights are on: 0 none, 1 dipped, 2 full beam. `on`: see [`Shining::on`].
    pub(crate) fn of(self, on: u64) -> u8 {
        if on >> self.full & 1 != 0 { 2 } else { (on >> self.dipped & 1) as u8 }
    }

    /// Who switched these headlights of a vehicle last ([`Headlights::of`]; 5: its driver). None: it is not known.
    pub(crate) fn by(self, lights: usize, which: u8) -> Option<u8> {
        listed(lights).find(|l| l.0 == if which == 2 { NAMES[FULL] } else { DIPPED }).map(|l| l.2)
    }
}

fn tell(what: std::fmt::Arguments) {
    static LINES: AtomicU32 = AtomicU32::new(0);
    if crate::haptics::measure::ON && LINES.fetch_add(1, Relaxed) < 400 {
        tracing::info!("TEST lights: {what}");
    }
}

/// Called once per script frame.
pub(crate) fn poll(api: &Api) {
    static WATCH: Mutex<Watch> = Mutex::new(Watch::NEW);
    static BEGAN: LazyLock<Instant> = LazyLock::new(Instant::now);
    let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    let on = crate::haptics::plays() && crate::haptics::is_new();
    let [lights, lids, windows, _] = crate::settings::haptics_fittings();
    let wanted = [lights, lids, windows].map(|s| on && s > 0.0);
    let shown = crate::settings::signal_light();
    let base = crate::title::base();
    if base == 0 || wanted == [false; 3] && !shown || crate::watch::loading(api) {
        (watch.car, watch.lids) = (None, Vec::new());
        SIGNALS.store(0, Relaxed);
        return;
    }
    let _timed = crate::cost::Timed::start(crate::cost::Site::Fittings);
    let signals = watch.look(base, BEGAN.elapsed().as_secs_f64(), wanted, shown);
    // The seat is asked for only while a signal is on. A passenger sees none.
    let drives = signals != 0 && shown && crate::top::seat(api).is_some_and(|seat| seat.drives);
    SIGNALS.store(if drives { signals } else { 0 }, Relaxed);
    crate::haptics::probe::vehicle(TIMES.load(Relaxed));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::tests::Title;
    use crate::ground::{HANGS, NUMBER, VEHICLES};
    use crate::haptics::fittings::Does::{Lamps, Relay, Stalk};

    const DAY: Lights = Lights { knob: 1, on: [false; 4], dark: false };

    fn on(which: &[usize]) -> Lights {
        let mut l = DAY;
        which.iter().for_each(|w| l.on[*w] = true);
        l
    }

    #[test]
    fn the_names_are_the_titles_own() {
        assert_eq!(["window_lf", "window_rf", "window_lr", "window_rr"].map(name), [0xFF52_3403, 0x1DBB_DCCE, 0x9D59_7007, 0x8C67_3A77]);
        assert!(WINDOWS.iter().enumerate().all(|(i, w)| WINDOWS[..i].iter().all(|o| o.0 != w.0)));
    }

    /// One event per use of the switch, none for changes made by the title itself.
    #[test]
    fn a_switch_is_reported_once_and_only_that_of_the_player() {
        let mut s = Switches::NEW;
        let mut goes = |now: Lights| s.step(now, |_| true);
        assert_eq!(goes(DAY), [None; 2], "on entering");
        assert_eq!(goes(DAY), [None; 2]);
        for (now, is) in [
            (Lights { knob: 2, ..DAY }, Some(Beam::Dipped)),
            (Lights { knob: 2, ..on(&[FULL]) }, Some(Beam::Full)),
            (Lights { knob: 2, ..DAY }, Some(Beam::Back)),
            (Lights { knob: 0, ..DAY }, Some(Beam::Auto)),
            // Several positions passed within one frame: only the last one is reported.
            (Lights { knob: 2, ..on(&[FULL]) }, Some(Beam::Full)),
            (Lights { knob: 0, ..DAY }, Some(Beam::Auto)),
            (Lights { knob: 1, ..DAY }, Some(Beam::Off)),
            // An unknown position.
            (Lights { knob: 5, ..DAY }, None),
        ] {
            assert_eq!(goes(now), [is.map(Lamps), None], "{now:?}");
            assert_eq!(goes(now), [None; 2]);
        }
        // Full beam switched by the title itself, and an alarm.
        let mut s = Switches::NEW;
        for now in [DAY, on(&[FULL]), DAY, on(&[LEFT, RIGHT]), Lights { dark: true, ..on(&[LEFT, RIGHT]) }, DAY] {
            assert_eq!(s.step(now, |_| false), [None; 2], "{now:?}");
        }
    }

    #[test]
    fn the_signals_for_the_light_bar() {
        let lit = |which: &[usize], dark| Lights { dark, ..on(which) }.signals(false);
        assert_eq!([lit(&[], false), lit(&[FULL], false), lit(&[LEFT], false), lit(&[RIGHT], false), lit(&[HAZARD], false), lit(&[HAZARD, LEFT], true)], [0, 0, 0, 0, 2, 1]);
        assert_eq!([0, 1, 2].map(|is| { SIGNALS.store(is, Relaxed); signals() }), [None, Some(false), Some(true)]);
        SIGNALS.store(0, Relaxed);
        // Nothing is shown while the vehicle moves.
        assert_eq!([&[HAZARD][..], &[LEFT, RIGHT], &[LEFT]].map(|which| Lights { dark: false, ..on(which) }.signals(true)), [0, 0, 0]);
    }

    /// With the engine off the flag stays as it is: the light bar goes on in the same rhythm. While the flag changes, it is
    /// followed.
    #[test]
    fn the_hazard_lights_blink_with_the_engine_off() {
        let lamps = |dark: bool| Lights { dark, ..on(&[HAZARD]) };
        for stuck in [true, false] {
            let mut blinks = Blinks::NEW;
            let all: Vec<bool> = (0..600).map(|n| blinks.step(lamps(stuck), None, 5.0 + f64::from(n) / 60.0).dark).collect();
            let changes = all[60..].windows(2).filter(|w| w[0] != w[1]).count();
            assert!((22..=25).contains(&changes) && all[..40].iter().all(|dark| *dark == stuck), "{changes}");
        }
        let mut blinks = Blinks::NEW;
        for n in 0..600 {
            let dark = n / 24 % 2 == 1;
            assert_eq!(blinks.step(lamps(dark), None, f64::from(n) / 60.0).dark, dark, "{n}");
        }
        assert_eq!(blinks.step(on(&[LEFT]), None, 11.0), on(&[LEFT]));
        assert!(blinks.flag.is_none());
        // The animation takes precedence over the flag.
        assert_eq!([true, false].map(|lit| blinks.step(lamps(true), Some(lit), 12.0).dark), [false, true]);
    }

    /// The animation of the lamps: the first half is lit. 23 frames at 30 per second.
    #[test]
    fn the_animation_of_the_lamps() {
        let lamp = Texture { start: 100.0, last: 0.0, offset: 0.0, id: 7, frames: 23, mode: 1, flags: 1, speed: 1.0 };
        let near = |t: Texture, now: f32, is: f32| assert!((t.phase(now).unwrap() - is).abs() < 0.002, "{t:?} at {now}: {:?}", t.phase(now));
        near(lamp, 100.0, 0.0);
        near(lamp, 100.3, 0.3913);
        near(lamp, 100.0 + 10.5 * 23.0 / 30.0, 0.5);
        near(Texture { speed: 0.5, ..lamp }, 100.3, 0.1957);
        near(Texture { speed: 0.0, ..lamp }, 100.3, 0.3913);
        // In step with the clock, with the offset of the vehicle; and with a time set from elsewhere.
        near(Texture { start: 0.0, mode: 0, offset: 0.23, ..lamp }, 2.3, 0.7);
        near(Texture { flags: 8, last: 100.3, ..lamp }, 500.0, 0.3913);
        assert_eq!([Texture { frames: 1, ..lamp }, Texture { start: f32::NAN, ..lamp }].map(|t| t.phase(100.0)), [None; 2]);
    }

    #[test]
    fn the_number_of_a_texture_by_its_hash() {
        let mut t = Title::new();
        let base = t.base();
        assert_eq!(texture(base, NAMES[LEFT]), None);
        // Two groups; the first one in the order of this hash is full, so the search goes on in the second.
        let (list, hash) = (t.lump(2 * 0x90), NAMES[LEFT]);
        let first = list + 0x90 * (hash >> 7 & 1) as usize;
        let second = list + 0x90 * (1 - (hash >> 7 & 1)) as usize;
        (t.at(IDS, 2u32), t.at(IDS + 8, list), t.put(first, [(hash & 0x7F) as u8; 16]), t.put(second, [0x80u8; 16]));
        assert_eq!(texture(base, hash), None);
        (t.put(second + 3, (hash & 0x7F) as u8), t.put(second + 0x10 + 8 * 3, [hash, 41]));
        assert_eq!(texture(base, hash), Some(41));
    }

    #[test]
    fn the_relay_goes_with_the_lamps() {
        let mut s = Switches::NEW;
        let mut goes = |now: Lights| s.step(now, |_| true)[1];
        let dark = |l: Lights| Lights { dark: true, ..l };
        goes(DAY);
        assert_eq!(goes(on(&[LEFT])), Some(Stalk(Side::Left, true)));
        for nth in 0..20u8 {
            let now = if nth % 2 == 0 { dark(on(&[LEFT])) } else { on(&[LEFT]) };
            assert_eq!(goes(now), Some(Relay(Side::Left, nth % 2 == 1, nth.min(MOST))));
            assert_eq!(goes(now), None);
        }
        // The other side, off, and the hazard lights: a light of their own or both sides at once. All lamps are dark or
        // lit at the same time.
        assert_eq!(goes(on(&[RIGHT])), Some(Stalk(Side::Right, true)));
        assert_eq!(goes(dark(on(&[RIGHT]))), Some(Relay(Side::Right, false, 0)), "from the first one on");
        assert_eq!(goes(DAY), Some(Stalk(Side::Right, false)));
        for all in [on(&[HAZARD]), on(&[LEFT, RIGHT])] {
            assert_eq!(goes(all), Some(Stalk(Side::Both, true)));
            assert_eq!(goes(dark(all)), Some(Relay(Side::Both, false, 0)));
            assert_eq!(goes(DAY), Some(Stalk(Side::Both, false)));
        }
        assert_eq!(goes(dark(DAY)), None, "nothing blinks");
        // Hazard lights on and off while one side blinks.
        goes(DAY);
        goes(on(&[LEFT]));
        assert_eq!([goes(on(&[LEFT, HAZARD])), goes(on(&[LEFT]))], [Some(Stalk(Side::Both, true)), Some(Stalk(Side::Right, false))]);
        // Already on when the vehicle is entered: weak ticks from the first one on.
        let mut s = Switches::NEW;
        s.step(on(&[LEFT, RIGHT]), |_| true);
        assert_eq!(s.step(dark(on(&[LEFT, RIGHT])), |_| true)[1], Some(Relay(Side::Both, false, MOST)));
    }

    /// One event at the start and one at the end of a movement, none in between.
    #[test]
    fn a_pane_begins_and_lands() {
        let mut g = Goes::NEW;
        let mut all = vec![];
        let mut now = 0.0f32;
        for i in 0..200 {
            let to = if (20..110).contains(&i) { 1.0 } else { 0.0 };
            now += (to - now).clamp(-0.02, 0.02);
            all.extend(g.step([to, now]).map(|w| (i, w)));
        }
        assert_eq!(all, [(20, Went::Begins), (69, Went::Lands(true)), (110, Went::Begins), (159, Went::Lands(false))]);
        // Reversed on the way: a second start. Already moving at the first look: only the end. At the target at once:
        // only the start.
        let of = |looks: &[[f32; 2]]| { let mut g = Goes::NEW; looks.iter().map(|l| g.step(*l)).collect::<Vec<_>>() };
        assert_eq!(of(&[[0.0, 0.0], [1.0, 0.1], [1.0, 0.5], [0.0, 0.5], [0.0, 0.2], [0.0, 0.0]]), [None, Some(Went::Begins), None, Some(Went::Begins), None, Some(Went::Lands(false))]);
        assert_eq!(of(&[[1.0, 0.5], [1.0, 0.8], [1.0, 1.0], [1.0, 1.0]]), [None, None, Some(Went::Lands(true)), None]);
        assert_eq!(of(&[[0.0, 0.0], [1.0, 1.0], [1.0, 1.0]]), [None, Some(Went::Begins), None]);
        // A movement shorter than `FAR`.
        assert_eq!(of(&[[0.0, 0.0], [0.03, 0.01], [0.03, 0.03]]), [None; 3]);
    }

    /// Events of a lid for opening ratios every 40 ms, each with the index at which it occurs.
    fn lid(looks: impl IntoIterator<Item = f32>) -> Vec<(usize, Swing)> {
        let mut l = Lid::NEW;
        looks.into_iter().enumerate().filter_map(|(i, r)| Some((i, l.step(5.0 + 0.04 * i as f64, r)?))).collect()
    }

    #[test]
    fn a_lid_opens_is_up_and_shuts() {
        // Opened within a second, held, and shut within half a second.
        let up = (0..=25).map(|i| (i as f32 / 25.0 * std::f32::consts::FRAC_PI_2).sin());
        let all = lid([0.0; 3].into_iter().chain(up).chain([1.0; 30]).chain((0..12).map(|i| 1.0 - i as f32 / 12.0)).chain([0.0; 10]));
        assert_eq!(all.iter().map(|a| a.1).collect::<Vec<_>>(), [Swing::Opens, Swing::Up, Swing::Shuts]);
        assert!(all[0].0 <= 5 && (24..32).contains(&all[1].0) && all[2].0 == 71, "{all:?}");
        // Open and shut at once, as by a script; a rattle in the lock; and shaking while open.
        assert_eq!(lid([0.0, 0.0, 1.0, 1.0, 1.0, 0.0, 0.0]).iter().map(|a| a.1).collect::<Vec<_>>(), [Swing::Opens, Swing::Up, Swing::Shuts]);
        assert_eq!(lid([0.0, 0.0, 0.03, 0.05, 0.02, 0.0]), [(2, Swing::Opens)]);
        assert_eq!(lid([0.8, 0.7, 0.8, 0.6, 0.75, 0.8]), []);
        // A rebound from the lock: one closing. A lid that is already open at the first look.
        assert_eq!(lid([1.0, 0.5, 0.0, 0.2, 0.0, 0.0]).iter().filter(|a| a.1 == Swing::Shuts).count(), 1);
        assert_eq!(lid([1.0, 0.6, 0.3, 0.0]), [(3, Swing::Shuts)]);
        // A long gap between two looks.
        let mut l = Lid::NEW;
        assert_eq!([l.step(1.0, 1.0), l.step(1.1, 1.0), l.step(9.0, 0.0), l.step(9.1, 0.0)], [None; 4]);
    }

    #[test]
    fn how_near_and_how_large() {
        let of = |off, large| { let l = Lids { of: Near { of: 1, off, large }, told: [[0; 2]; 2], each: [Lid::NEW; 2] }; (l.near(), l.size()) };
        assert_eq!([of(0.0, 1.0), of(0.8, 0.7), of(1.7, 1.3), of(3.2, 1.0), of(4.5, 1.9)], [(13, 1), (15, 0), (15, 2), (7, 1), (0, 3)]);
    }

    /// A transform rotated about x by `turned` (rad), at the height `high` (m).
    fn place(turned: f32, high: f32) -> Place {
        [(turned / 2.0).sin(), 0.0, 0.0, (turned / 2.0).cos(), 0.0, 0.0, high, 0.0, 1.0, 1.0, 1.0, 0.0]
    }

    /// Each part of a roof gives one impact where it comes to rest, by the distance covered; wheels give none.
    #[test]
    fn a_roof_knocks_where_its_parts_come_to_rest() {
        assert!((went(&place(0.0, 0.0), &place(1.0, 0.0)) - ARM).abs() < 0.001 && (went(&place(0.3, 1.0), &place(0.3, 1.5)) - 0.5).abs() < 0.001);
        let turned = place(0.4, 0.0);
        assert!(went(&turned, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11].map(|i| if i < 4 { -turned[i] } else { turned[i] })) < 0.001, "the same turn");
        let ease = |x: f32| { let x = x.clamp(0.0, 1.0); x * x * (3.0 - 2.0 * x) };
        let mut b = Bones { told: 0, many: 4, others: vec![false, true, false, false], was: vec![], each: vec![Move::default(); 4] };
        let mut all = vec![];
        for i in 0..200 {
            let t = i as f32 * 0.04;
            // Part 0 folds for 2 s, part 1 (a wheel) turns all the time, part 2 slides by 0.25 m from 3 to 4 s, part 3
            // trembles by 2 mm.
            let now = vec![place(2.4 * ease(t / 2.0), 0.0), place(9.0 * t, 0.0), place(0.0, 0.25 * ease(t - 3.0)), place(0.0, 0.002 * (i % 2) as f32)];
            all.extend(b.step(now, 0.04).map(|far| (t, far)));
        }
        assert_eq!(all.len(), 2, "{all:?}");
        assert!((1.75..2.08).contains(&all[0].0) && (0.95..1.15).contains(&all[0].1) && (3.7..4.08).contains(&all[1].0) && (0.2..0.26).contains(&all[1].1), "{all:?}");
    }

    #[test]
    fn a_roof_is_reported_as_it_starts_and_as_it_ends() {
        let mut f = Folds::NEW;
        let mut goes = |at: f64, is: u8| f.step(at, is, || None);
        let all: Vec<_> = [0, 0, 1, 1, 1, 2, 2, 4, 3, 3, 0, 0].into_iter().enumerate().filter_map(|(i, is)| Some((i, goes(i as f64, is)?))).collect();
        assert_eq!(all, [(2, Does::Roof(Fold::Begins)), (5, Does::Roof(Fold::Down)), (8, Does::Roof(Fold::Begins)), (10, Does::Roof(Fold::Up))]);
        // Entered while the roof goes up: only the end. A new state without a movement gives no event.
        let mut f = Folds::NEW;
        let mut goes = |at: f64, is: u8| f.step(at, is, || None);
        assert_eq!([goes(0.0, 3), goes(0.1, 3), goes(0.2, 0)], [None, None, Some(Does::Roof(Fold::Up))]);
        assert_eq!([goes(0.3, 2), goes(0.4, 0)], [None; 2]);
    }

    /// The title's memory as far as this module reads it: a car with lights, window panes, a boot and a folding roof.
    struct A {
        t: Title,
        textures: usize,
        car: usize,
        marks: usize,
        plays: usize,
        doors: usize,
        lights: usize,
        list: usize,
        panes: [usize; 3],
        boot: usize,
        task: usize,
        bones: usize,
    }
    const NUMBER_OF: u32 = 5;
    const PARTS_OF_IT: usize = 40;

    fn car() -> A {
        let mut t = Title::new();
        let sorts = [(MARKS, 0x40), (PLAYS, 0x200), (DOORS, 0x600), (LIGHTS, 0x100), (PARTS, 0x200), (TASKS, 0x100)];
        let of = t.sorts(VEHICLES, NUMBER_OF, &sorts);
        let [marks, plays, doors, lights, parts, tasks] = of[..] else { panic!() };
        let car = t.lump(0x100);
        t.put(car + NUMBER, VEHICLES.0 | NUMBER_OF);
        // Six lights; the second one (full beam) moves the lamp covers.
        let list = t.lump(6 * A_LIGHT);
        for (i, name) in [0x1234, NAMES[FULL], NAMES[RIGHT], DIPPED, NAMES[HAZARD], NAMES[LEFT]].into_iter().enumerate() {
            let said = t.lump(0x80);
            (t.put(said + ITS_NAME, name), t.put(list + A_LIGHT * i + 8, said), t.put(list + A_LIGHT * i + 0x24, [10 + i as u8, 3]));
            if i == 1 {
                let moved = t.lump(2 * ONE_OF_THEM);
                (t.put(moved, 0xAAAAu32), t.put(moved + ONE_OF_THEM, 0xC0_7E5u32), t.put(said + ITS_PARTS, 2u32), t.put(said + ITS_PARTS + 4, moved));
            }
        }
        (t.put(lights + 0x60, 1u8), t.put(lights + 0x6C, 6u32), t.put(lights + 0x70, list));
        // Moving parts: two window panes, a lamp cover, a pane with another function table, and a part on another bone.
        // The last two are ignored.
        let panes = [(0xFF52_3403u32, true), (0x8C67_3A77, true), (0xC0_7E5, true), (0x1DBB_DCCE, false), (0x5555, true)].map(|(bone, known)| {
            let at = t.lump(0x110);
            (t.put(at, t.base() + if known { A_PART } else { 0x1000 }), t.put(at + 0xC, bone));
            at
        });
        (t.put(parts + MANY_PARTS, 5u32), panes.iter().enumerate().for_each(|(i, p)| t.put(parts + EACH_PART + 8 * i, *p)));
        // Four doors and the boot, no bonnet.
        let told = t.lump(5 * A_DOOR);
        let states: Vec<usize> = (0..5).map(|i| { let s = t.lump(0x20); (t.put(told + A_DOOR * i + 8, s), t.put(told + A_DOOR * i + 0x60, if i == 4 { 5u32 } else { i as u32 })); s }).collect();
        (t.put(doors + LIST, 5u32), t.put(doors + LIST + 0xC, told));
        // The panes on the left move gradually, all others are up or down at once.
        (t.put(doors + 0x52A - 0x53, 1u8), t.put(doors + 0x52A - 0x55, 1u8), t.put(doors + 0x52A - 0x54, 0u8));
        // The task list; the task at index 1 is active.
        let (all, task) = (t.lump(0x60), t.lump(0x100));
        (t.put(tasks + TO_DO, all), t.put(all + UNDER_WAY, 1i32), t.put(all + FIRST_TASK + 8, task));
        // The model: a folding roof and the table of bone numbers. Bone n (0 to 29) is part n + 1.
        let (model, numbers, table) = (t.lump(0x300), t.lump(8), t.lump(0x400));
        (t.put(car + 0x20, model), t.put(model + 0xF8, numbers), t.put(numbers, table), t.put(model + FOLDS, 0x77u32));
        (0..400).for_each(|n| t.put(table + 2 * n, if n < 35 { n as i16 } else { -1 }));
        let (hangs, kept, further, told) = (t.sorts((VEHICLES.0, HANGS + 0x14), NUMBER_OF, &[(7, 0x20), (9, 0x20)]), t.lump(0x500), t.lump(0x200), t.lump(0x200));
        let all = t.lump(0x200);
        (t.at(HANGS + 0x61, 7u8), t.at(HANGS + TEXTURES, 9u8), t.put(hangs[0] + 0x18, all), t.put(all + 0x170, kept), t.put(kept + 0x100, further), t.put(further + 0x1A0, told));
        let bones = t.lump(2 * PARTS_OF_IT * 48 + 0x30 + 2 * 60);
        (t.put(told, bones), t.put(told + MANY_BONES, [60u32, PARTS_OF_IT as u32]));
        (0..60).for_each(|b| t.put(bones + 2 * PARTS_OF_IT * 48 + 0x30 + 2 * b, if b < 30 { b as i16 + 1 } else { -1 }));
        (0..PARTS_OF_IT).for_each(|p| t.put(bones + 48 * p, place(0.0, 0.0)));
        A { t, car, marks, plays, doors, lights, list, textures: hangs[1], panes: [panes[0], panes[1], panes[2]], boot: states[4], task, bones }
    }

    /// With the engine off: the flag stands still, the animation goes on.
    #[test]
    fn the_lamps_are_read_from_their_animation() {
        let mut a = car();
        let base = a.t.base();
        // The table of numbers: the left lamp is 41, the right one is not in it.
        let ids = a.t.lump(0x90);
        (a.t.at(IDS, 1u32), a.t.at(IDS + 8, ids), a.t.put(ids, [0x80u8; 16]));
        (a.t.put(ids, (NAMES[LEFT] & 0x7F) as u8), a.t.put(ids + 0x10, [NAMES[LEFT], 41]));
        let mut car = Car::new(base, a.car);
        let both = Lights { dark: true, ..on(&[HAZARD]) };
        assert_eq!((car.lamps, car.lit(base, &both, 1.0)), ([Some(41), None], None), "no textures");
        // A texture that does not belong to the lamps, and the lamp: half speed, 12 frames, started at 50 s.
        let (list, like) = (a.t.lump(2 * A_TEXTURE), a.t.lump(8));
        (a.t.put(a.textures + 0x14, 2u32), a.t.put(a.textures + 0x18, list), a.t.put(like, 0x3800u16));
        for (i, id) in [(0, 5u32), (1, 41)] {
            let at = list + i * A_TEXTURE;
            (a.t.put(at, like), a.t.put(at + 8, [50.0f32, 50.0, 0.0]), a.t.put(at + 0x14, id), a.t.put(at + 0x1C, 12u16), a.t.put(at + 0x26, [1u8, 1]));
        }
        for (ms, lit) in [(50_010u32, true), (50_390, true), (50_410, false), (50_790, false), (50_810, true)] {
            a.t.at(CLOCK, ms);
            assert_eq!(car.lit(base, &both, 1.0), Some(lit), "{ms}");
        }
    }

    #[test]
    fn its_lights_are_read_where_the_title_has_them() {
        let a = car();
        let (base, mut listed) = (a.t.base(), None);
        assert_eq!(lights(base, a.car, &mut listed), Some(Lights { dark: true, ..DAY }), "not lit while the signals are off");
        let l = listed.unwrap();
        assert_eq!((l.of.map(|o| o.unwrap().1), l.who(LEFT)), ([15, 12, 14, 11], Some(3)));
        assert_eq!(covers(&l), [0xAAAA, 0xC0_7E5]);
        (a.t.put(a.lights + 0x20, 1u64 << 12 | 1 << 11), a.t.put(a.lights + 0x60, 0xFAu8), a.t.put(a.marks + LIT.0, LIT.1), a.t.put(a.list + A_LIGHT * 2 + WHO, 0xFAu8));
        assert_eq!((lights(base, a.car, &mut listed), l.who(RIGHT)), (Some(Lights { knob: 2, on: [false, true, false, true], dark: false }), Some(0xA)));
        assert_eq!(lights(base, a.car, &mut listed).unwrap().signals(false), 0, "only the right one");
        // The headlights of any vehicle: dipped, then full beam as well, switched by its driver.
        let bits = headlights(a.lights).unwrap();
        (a.t.put(a.lights + 8, 0x7654_3210usize), a.t.put(a.lights + 0x20, 1u64 << 13), a.t.put(a.lights + 0x28, 5u64), a.t.put(a.list + A_LIGHT + WHO, 0xF5u8));
        let is = shining(a.lights).unwrap();
        assert_eq!((bits, is), (Headlights { dipped: 13, full: 11 }, Shining { whose: 0x7654_3210, on: 1 << 13, held: 5, knob: 2 }));
        assert_eq!(([is.on, is.on | 1 << 11, 1 << 11, 1 << 12].map(|on| bits.of(on)), bits.by(a.lights, 2), bits.by(a.lights, 1)), ([1, 2, 2, 0], Some(5), Some(3)));
        a.t.put(a.lights + 0x20, 1u64 << 12 | 1 << 11);
        // A list of another length is read again.
        a.t.put(a.lights + 0x6C, 3u32);
        assert_eq!(headlights(a.lights), None, "no dipped lights in it");
        assert_eq!(lights(base, a.car, &mut listed).unwrap().on, [false, true, false, true]);
        assert_eq!(listed.unwrap().of.map(|o| o.is_some()), [false, true, false, true]);
        assert_eq!((lights(base, 8, &mut listed), lights(0, a.car, &mut listed)), (None, None));
    }

    #[test]
    fn its_panes_and_lids_are_read_where_the_title_has_them() {
        let a = car();
        let base = a.t.base();
        let mut car = Car::new(base, a.car);
        assert_eq!(car.parts.iter().map(|p| p.1.sort).collect::<Vec<_>>(), [Sort::Pane(Side::Left), Sort::Pane(Side::Right), Sort::Cover]);
        assert_eq!(car.panes.unwrap().0, [false, true, false, true, true, true]);
        assert!(car.folds);
        crate::haptics::fittings::told();
        let mut feels = |at: f64| { car.panes(base, at, [true, true], 0.0); crate::haptics::fittings::told() };
        assert_eq!(feels(0.0), []);
        // Both panes go down and one of them arrives first; the lamp cover opens.
        a.panes.iter().for_each(|p| a.t.put(p + PART_GOES, [1.0f32, 0.0, 0.1]));
        assert_eq!(feels(0.1), [Does::Window(Side::Both, Pane::Goes)]);
        a.t.put(a.panes[0] + PART_GOES, [1.0f32, 0.0, 1.0]);
        assert_eq!(feels(0.2), [Does::Window(Side::Left, Pane::Down)]);
        a.t.put(a.panes[2] + PART_GOES, [1.0f32, 0.0, 1.0]);
        assert_eq!(feels(0.3), [Does::Hides]);
        // A pane that is down at once gives only the start event.
        a.t.put(a.doors + PANES_AT + IS_DOWN - 0x54, 1u8);
        assert_eq!(feels(0.4), [Does::Window(Side::Right, Pane::Goes)]);
        assert_eq!(feels(0.5), []);
        // The boot. There is no bonnet, and a lid that is torn off has no opening ratio.
        let of = Near { of: VEHICLES.0 | NUMBER_OF, off: 1.0, large: 1.0 };
        let lids = Lids::new(base, of).unwrap();
        a.t.put(a.boot + 8, 0.4f32);
        assert_eq!(lids.open(), [None, Some(0.4)]);
        a.t.put(a.boot + 0x18, 1u8);
        assert_eq!(lids.open(), [None; 2]);
        assert!(Lids::new(base, Near { of: 3, ..of }).is_none());
    }

    #[test]
    fn its_roof_is_read_where_the_title_has_it() {
        let a = car();
        let base = a.t.base();
        assert_eq!(roof(base, a.car), Some(0));
        a.t.put(a.plays + IS_AWAY.0, 0xFFu8);
        assert_eq!(roof(base, a.car), Some(2));
        for is in 0..=6u32 {
            a.t.put(a.task + WHAT_IT_IS, A_ROOF | is << 18 | 1 << 11 | 0x8000_0000);
            assert_eq!(roof(base, a.car), Some(is as u8));
        }
        // All transforms are read; the parts of `ALL_OTHERS` are marked.
        let bones = Bones::new(base, a.car).unwrap();
        assert_eq!((bones.many, bones.others.iter().filter(|o| **o).count(), bones.others[3], bones.others[4], bones.others[5]), (PARTS_OF_IT, 28, true, false, false));
        a.t.put(a.bones + 48 * 39, place(0.0, 3.0));
        let now = bones.look().unwrap();
        assert_eq!((now.len(), now[39][6], now[0][3]), (PARTS_OF_IT, 3.0, 1.0));
        a.t.put(a.car + NUMBER, 0u32);
        assert!(Bones::new(base, a.car).is_none() && roof(base, a.car).is_none());
        // A model without a folding roof.
        assert!(folds(a.car));
        a.t.put(peek::<usize>(a.car + 0x20).unwrap() + FOLDS, FOLDS_NOT);
        assert!(!folds(a.car) && !folds(0));
    }
}
