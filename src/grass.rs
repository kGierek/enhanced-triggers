//! Detection of the plants the player moves through: tall grass, reeds, bushes. The title determines them itself, for
//! concealment and for its rustling sound, from the same lists that it renders small plants from: position, size and
//! type of each plant. These lists are read here, some of them per frame, and the plants near the player are kept.
//! Together with the positions of the hands and feet from frame to frame, this gives how much vegetation each limb
//! passes through and how fast, which haptics/grass.rs turns into single blades: only while the player hurries through
//! plants in a crouch and they are high enough to conceal the player ([`HURRIES`]).
//!
//! Where the lists contain nothing, the title's own value for the height of the plants rustling at the player is used
//! ([`Rustle`]). Bushes with collision are not in the lists: the title looks out for them ahead of the player
//! ([`bush`]), and a ray determines whether the player is inside one.

use std::sync::Mutex;
use std::time::Instant;

use crate::ammo::PLAYER_PED_ID;
use crate::ground::{both, clock, player_component, player_ped};
use crate::haptics::grass::{Brush, LIMBS, Of};
use crate::loader::peek;
use crate::vh::Api;

/// Pointers to the title's pools: the holders, each with a list of plants, and the objects that play the footsteps of
/// each ped.
const HOLDERS: usize = 0xA9E_C950;
const STEPPERS: usize = 0x99F_AA30;
/// Bits that are all set in the flags of an occupied pool slot.
const IN_USE: u32 = 0x1_FFFF;
/// Size of a holder (bytes), and its entity type in the title.
const HOLDER: usize = 0x130;
const HOLDS_PLANTS: u32 = 13;
/// Types of plants that rustle and conceal the player, one bit each: grass, bushes, weeds, flowers and long grass.
/// Young trees are not among them.
const PLANTS: u32 = 0x11E;
const BUSH: u32 = 1 << 2;
/// Maximum number of plants in a list; the title does not process larger lists either.
const TOO_MANY: usize = 9999;

/// In an object that plays footsteps: its ped, through two pointers; half the height of the plants rustling at the ped
/// (m), followed by the time until which that value is valid (title clock, ms).
const PLAYS_FOR: [usize; 2] = [0x40, 0xB0];
const RUSTLES: usize = 0x468;
/// The component of a ped that looks out for bushes, and its result within it: a byte that is set if there is none, a
/// byte that is 1 if one is near, and its height above the ped's feet (m).
const LOOKS_OUT: usize = 0x25;
const SAW: usize = 0x1A0 + 0x38;
/// Wetness of the ground, one value for the entire map, 0 to 1.
const WETNESS: usize = 0xAB4_6220;

/// Holders checked per read; reads per frame, up to three times as many for a large pool; and the pause between two
/// passes over the pool (s).
const TOGETHER: usize = 16;
const LOOKS: usize = 20;
const PAUSE: f64 = 0.4;
/// Lists up to this distance (m) are kept, at most this many; and how far above or below a list's box the player may be
/// (m).
const NEAR: f32 = 14.0;
const LISTS: usize = 96;
const ABOVE: f32 = 3.0;
/// Reads per frame, of up to 256 plants each.
const READS: usize = 24;
/// Plants are read within this radius (m) of the position the player will have reached after this time (s), at most
/// this many. They are read again once that position has moved this far (m), or after this time (s).
const ROUND: f32 = 3.2;
const AHEAD: f32 = 0.4;
const MOST: usize = 768;
const MOVED: f32 = 0.8;
const OLD: f64 = 0.5;
/// Minimum height of a plant (m): lower ones are a lawn. And the height from which plants count as reeds, corn or cane
/// (m).
const LEAST: f32 = 0.30;
const TALL: f32 = 1.7;

/// Share of a plant's half width that counts as dense; and the reach of a hand and of a leg, added to it (m).
const THICK: f32 = 0.8;
const REACH: [f32; 2] = [0.12, 0.14];
/// How far a hand reaches below its bone; height of the knees and of the hips above the ground (m).
const FINGERS: f32 = 0.10;
const KNEE: f32 = 0.35;
const HIP: f32 = 0.95;
/// Height of an ankle and of the player's centre above the ground (m).
const ANKLE: f32 = 0.09;
const MIDDLE: f32 = 1.0;
/// Head height above the ground below which the player starts to count as sneaking, and the further drop at which this
/// is complete (m). Not applied at this speed or faster (m/s): a sprinting player leans forward.
const SNEAKS: [f32; 2] = [1.32, 0.14];
const TOO_FAST: f32 = 4.0;
/// Concealment of a sneaking player: it begins with plants that reach this far below the head, and is complete with
/// plants this much higher (m).
const HIDES: [f32; 2] = [0.45, 0.35];

/// Speed of a crouched player from which on the plants are felt, and the further increase at which they are felt completely
/// (m/s): a player who sneaks slowly is slower.
const HURRIES: [f32; 2] = [1.5, 0.6];

/// Below the first speed the player counts as standing, regardless of hand movement; from the second one on as moving
/// (m/s).
const GOES: [f32; 2] = [0.25, 0.60];
/// Speed that is not possible on foot (m/s): the player was teleported, or is carried by something.
const CARRIED: f32 = 13.0;

/// GET_ENTITY_COORDS, GET_PED_BONE_INDEX, GET_PED_BONE_COORDS, GET_FRAME_TIME (as in steps.rs).
const COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
const BONE_INDEX: u64 = 0x41A5_51CE_C0BD_72F7;
const BONE_COORDS: u64 = 0xBF17_94B1_E83F_8039;
const FRAME_TIME: u64 = 0xEB31_C3C7_A18D_FDD6;
/// Whether the normal gameplay camera is active (ride.rs), which it is not in a scene; and
/// IS_PED_SITTING_IN_ANY_VEHICLE (top.rs).
const GAME_CAM: u64 = 0xB7CB_1BED_799F_158E;
const SITS: u64 = 0x1246_0107_7D95_5A79;
/// Bones: left and right hand, left and right foot, head.
const BONES: [u64; LIMBS + 1] = [34606, 22798, 45454, 33646, 21030];
/// Interval for querying values that rarely change (s).
const SELDOM: f64 = 0.1;

type Place = [f32; 3];

fn less(a: Place, b: Place) -> Place {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn size(v: Place) -> f32 {
    v[0].hypot(v[1]).hypot(v[2])
}

/// Limits a value to 0..1; NaN results in 0.
fn part(x: f32) -> f32 {
    if x > 0.0 { x.min(1.0) } else { 0.0 }
}

/// Part of a title structure as read from memory, and its offset within that structure.
struct Piece<'a>(&'a [u32], usize);

impl Piece<'_> {
    fn int(&self, at: usize) -> u32 {
        self.0[(at - self.1) / 4]
    }
    fn float(&self, at: usize) -> f32 {
        f32::from_bits(self.int(at))
    }
    fn place(&self, at: usize) -> Place {
        [0, 4, 8].map(|i| self.float(at + i))
    }
    fn address(&self, at: usize) -> usize {
        both(self.int(at), self.int(at + 4))
    }
}

/// One of the title's pools: address of the first element, size of an element, capacity, and address of the flags that
/// mark each slot as occupied.
#[derive(Clone, Copy)]
struct Pool {
    first: usize,
    long: usize,
    many: usize,
    used: usize,
}

impl Pool {
    fn of(base: usize, at: usize) -> Option<Self> {
        let is = peek::<[u32; 12]>(peek::<usize>(base + at)?)?;
        let is = Piece(&is, 0);
        let pool = Self { first: is.address(0), long: is.int(8) as usize, many: is.int(12) as usize, used: is.address(0x28) };
        (pool.many <= 1 << 16 && (8..1 << 20).contains(&pool.long)).then_some(pool)
    }
}

/// Horizontal distance from a position to a box (m); 0 inside, above and below it.
fn off(at: Place, low: Place, high: Place) -> f32 {
    let [x, y] = [0, 1].map(|i| (low[i] - at[i]).max(at[i] - high[i]).max(0.0));
    x.hypot(y)
}

/// Plants of one type within a box, up to several thousand.
#[derive(Clone, Copy)]
struct List {
    /// Addresses of the holder, of the list itself and of its first plant; and the number of plants.
    holder: usize,
    list: usize,
    first: usize,
    many: usize,
    /// Two opposite corners of the box; the positions of the plants are relative to them.
    low: Place,
    high: Place,
    /// Scale of the smallest plant, and the difference to that of the largest.
    scale: [f32; 2],
    /// Height and half width of a plant at scale 1 (m).
    tall: f32,
    wide: f32,
    bush: bool,
}

/// One plant near the player: position, height of its base and of its top, half width (m).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Plant {
    at: [f32; 2],
    foot: f32,
    top: f32,
    wide: f32,
    of: Of,
}

impl List {
    /// The list of this holder, if it is near the player (`player`) and its plants are high enough to be felt.
    fn of(holder: usize, is: &Piece, player: Place) -> Option<Self> {
        let near = off(player, is.place(0xF0), is.place(0x100)) < NEAR;
        if !near || is.int(0x30) & 0xFF != HOLDS_PLANTS {
            return None;
        }
        let list = is.address(0x110);
        let looks = peek::<[u32; 31]>(is.address(0x20).wrapping_add(0x2C))?;
        let is = peek::<[u32; 65]>(list.wrapping_add(0x80))?;
        let (looks, is) = (Piece(&looks, 0x2C), Piece(&is, 0x80));
        // Excluded: a list of the simplified plants shown at a distance; the plants themselves are in another list.
        if looks.int(0xA4) & PLANTS == 0 || is.int(0x150) & 0xFF != 0 {
            return None;
        }
        let ([least, most], [from, to]) = ([0xA0, 0xA4].map(|at| is.float(at)), [0x30, 0x40].map(|at| looks.place(at)));
        let of = Self {
            holder, list, first: is.address(0x178), many: (is.int(0x180) & 0xFFFF) as usize, low: is.place(0x80), high: is.place(0x90),
            scale: if most > least { [least, most - least] } else { [1.0, 0.0] },
            tall: to[2], wide: 0.5 * (to[0] - from[0]).max(to[1] - from[1]), bush: looks.int(0xA4) & BUSH != 0,
        };
        let tallest = of.tall * (of.scale[0] + of.scale[1]);
        let sound = (0..3).all(|i| of.low[i].abs() < 1e5 && (0.0..1e4).contains(&(of.high[i] - of.low[i]))) && of.scale[0] >= 0.0;
        // At the player's height, not on a cliff above or below.
        let beside = (of.low[2] - ABOVE..of.high[2] + ABOVE).contains(&player[2]);
        (sound && beside && (LEAST..20.0).contains(&tallest) && (0.0..10.0).contains(&of.wide) && (1..=TOO_MANY).contains(&of.many)).then_some(of)
    }

    /// Whether the holder still has this list, with the same number of plants.
    fn stands(&self) -> bool {
        peek::<usize>(self.holder + 0x110) == Some(self.list) && peek::<u16>(self.list + 0x180).map(usize::from) == Some(self.many)
    }

    /// Adds those of `plants` that stand within `round` of a position. Format of a plant: elements 0 to 2 are its
    /// position between the two corners (0 to 65535), the upper byte of element 5 is its scale.
    fn take(&self, plants: &[[u16; 8]], [at, up]: [f32; 2], round: f32, to: &mut Vec<Plant>) {
        let step = less(self.high, self.low).map(|size| size / 65_535.0);
        for plant in plants {
            let [x, y, foot] = [0, 1, 2].map(|i| self.low[i] + step[i] * f32::from(plant[i]));
            let scale = self.scale[0] + self.scale[1] * f32::from(plant[5] >> 8) / 255.0;
            let [tall, wide] = [self.tall, self.wide].map(|size| size * scale);
            let (dx, dy, far) = (x - at, y - up, round + wide);
            if tall >= LEAST && dx * dx + dy * dy <= far * far {
                let of = if self.bush { Of::Twigs } else if tall >= TALL { Of::Stalks } else { Of::Blades };
                to.push(Plant { at: [x, y], foot, top: foot + tall, wide, of });
            }
        }
    }

    /// Reads the next plants from the title's memory, after the first `after`; returns how many were read. None: the
    /// memory is no longer valid.
    fn read(&self, after: usize, at: [f32; 2], round: f32, to: &mut Vec<Plant>) -> Option<usize> {
        let left = self.many.saturating_sub(after);
        match left {
            256.. => self.some::<256>(after, at, round, to),
            64.. => self.some::<64>(after, at, round, to),
            16.. => self.some::<16>(after, at, round, to),
            4.. => self.some::<4>(after, at, round, to),
            _ => self.some::<1>(after, at, round, to),
        }
    }

    fn some<const N: usize>(&self, after: usize, at: [f32; 2], round: f32, to: &mut Vec<Plant>) -> Option<usize> {
        let plants = peek::<[[u16; 8]; N]>(self.first.wrapping_add(16 * after))?;
        self.take(&plants, at, round, to);
        Some(N)
    }
}

/// State of reading the title's lists.
struct Lists {
    /// The next holder to check; the lists found near the player in this pass; the number of occupied slots in it.
    next: usize,
    found: Vec<List>,
    there: usize,
    /// When the last complete pass ended, and the lists it found.
    seen: f64,
    near: Vec<List>,
    /// The plants near the player; the position around which they were read, and when.
    plants: Vec<Plant>,
    known: ([f32; 2], f64),
    /// The plants of the next position, collected so far; that position and the radius around it; the list and the
    /// plant to read next.
    coming: Vec<Plant>,
    place: Option<([f32; 2], f32)>,
    at: (usize, usize),
    /// For the log: occupied slots in the last pass and capacity of the pool; plants read since the last log line.
    all: [usize; 2],
    read: usize,
}

impl Lists {
    const fn new() -> Self {
        Self {
            next: 0, found: Vec::new(), there: 0, seen: -PAUSE, near: Vec::new(), plants: Vec::new(), known: ([0.0; 2], -OLD), coming: Vec::new(),
            place: None, at: (0, 0), all: [0; 2], read: 0,
        }
    }

    /// Checks the next holders.
    fn sweep(&mut self, base: usize, player: Place, now: f64) {
        if self.next == 0 && now - self.seen < PAUSE {
            return;
        }
        let Some(pool) = Pool::of(base, HOLDERS).filter(|pool| pool.long == HOLDER) else { return };
        for _ in 0..(pool.many / 512).clamp(LOOKS, 3 * LOOKS) {
            match pool.many.saturating_sub(self.next) {
                TOGETHER.. => self.holders::<TOGETHER>(&pool, player),
                1.. => self.holders::<1>(&pool, player),
                // All plants of a position must be from one pass: `near` is not replaced while they are being read.
                0 if self.place.is_some() => return,
                0 => {
                    std::mem::swap(&mut self.near, &mut self.found);
                    self.found.clear();
                    self.all = [std::mem::take(&mut self.there), pool.many];
                    (self.next, self.seen, self.known.1) = (0, now, now - OLD);
                    return;
                }
            }
        }
    }

    fn holders<const N: usize>(&mut self, pool: &Pool, player: Place) {
        let first = self.next;
        self.next += N;
        let used = |is: &u32| is & IN_USE == IN_USE;
        let Some(there) = peek::<[u32; N]>(pool.used.wrapping_add(4 * first)).filter(|there| there.iter().any(used)) else { return };
        let at = pool.first.wrapping_add(HOLDER * first);
        let Some(holders) = peek::<[[u32; HOLDER / 4]; N]>(at) else { return };
        for (i, holder) in holders.iter().enumerate().filter(|(i, _)| used(&there[*i])) {
            self.there += 1;
            if self.found.len() < LISTS && let Some(list) = List::of(at + HOLDER * i, &Piece(holder, 0), player) {
                self.found.push(list);
            }
        }
    }

    /// Reads the next plants around `place`, the predicted position of the player, if they are due.
    fn gather(&mut self, place: [f32; 2], now: f64) {
        if self.place.is_none() {
            let (known, since) = self.known;
            if (place[0] - known[0]).hypot(place[1] - known[1]) < MOVED && now - since < OLD {
                return;
            }
            (self.place, self.at) = (Some((place, ROUND)), (0, 0));
            self.coming.clear();
        }
        let Some((place, mut round)) = self.place else { return };
        for _ in 0..READS {
            let (list, after) = self.at;
            let Some(of) = self.near.get(list) else {
                std::mem::swap(&mut self.plants, &mut self.coming);
                (self.known, self.place) = ((place, now), None);
                return;
            };
            let far = |of: &List| off([place[0], place[1], 0.0], of.low, of.high) > round + of.wide * (of.scale[0] + of.scale[1]);
            let read = if after == 0 && (far(of) || !of.stands()) { None } else { of.read(after, place, round, &mut self.coming) };
            self.read += read.unwrap_or(0);
            self.at = match read {
                Some(n) if after + n < of.many => (list, after + n),
                _ => (list + 1, 0),
            };
            // Too many plants: the radius is reduced, so that the nearest ones remain.
            while self.coming.len() > MOST {
                round *= 0.85;
                self.coming.retain(|p| (p.at[0] - place[0]).hypot(p.at[1] - place[1]) <= round + p.wide);
                if round < 0.5 {
                    self.coming.truncate(MOST);
                }
            }
            self.place = Some((place, round));
        }
    }
}

/// Height of the plants rustling at the player, as determined by the title for its own sound.
struct Rustle {
    /// Address of the object that plays the player's footsteps (0: not found yet), and the pool slot to check next.
    players: usize,
    next: usize,
}

impl Rustle {
    /// Height (m); 0: no plants. None: not known.
    fn look(&mut self, base: usize) -> Option<f32> {
        let player = player_ped(base)?;
        let plays_for_player = |at: usize| peek::<usize>(at.wrapping_add(PLAYS_FOR[0])).and_then(|of| peek::<usize>(of.wrapping_add(PLAYS_FOR[1]))) == Some(player);
        if self.players == 0 || !plays_for_player(self.players) {
            self.players = 0;
            let pool = Pool::of(base, STEPPERS)?;
            for _ in 0..32 {
                let i = self.next;
                self.next = if i + 1 < pool.many { i + 1 } else { 0 };
                let at = pool.first.wrapping_add(pool.long * i);
                if peek::<u32>(pool.used.wrapping_add(4 * i))? & IN_USE == IN_USE && plays_for_player(at) {
                    self.players = at;
                    break;
                }
            }
        }
        if self.players == 0 {
            return None;
        }
        let [half, until] = peek::<[u32; 2]>(self.players + RUSTLES)?;
        let high = 2.0 * f32::from_bits(half);
        Some(if until > clock(base)? && (0.0..20.0).contains(&high) { high } else { 0.0 })
    }
}

/// Height above the player's feet (m) of a bush with collision that the title has detected close ahead of the player.
fn bush(base: usize) -> Option<f32> {
    let [says, high] = peek::<[u32; 2]>(player_component(base, LOOKS_OUT)?.wrapping_add(SAW))?;
    let (nothing, near, high) = (says & 0xFF != 0, says >> 8 & 0xFF == 1, f32::from_bits(high));
    (!nothing && near && (LEAST..10.0).contains(&high)).then_some(high)
}

/// Movement of the player and of each hand and foot.
struct Moves {
    body: Option<Place>,
    /// Horizontal velocity: east, north (m/s).
    pace: [f32; 2],
    limbs: Option<[Place; LIMBS]>,
    fast: [f32; LIMBS],
    /// Recent maximum of how much faster than the player each limb was (m/s).
    most: [f32; LIMBS],
}

/// Speed at which a hand or a leg sweeps through the plants (m/s), as used by haptics/grass.rs. `own`: speed of the
/// player; `ahead`: how much faster than that the limb is; `most`: the recent maximum of `ahead`. A limb swinging
/// forward passes through everything in its path, most of it in the middle of the swing; one swinging back touches
/// almost nothing. The contacts therefore come in groups, alternating between left and right. A limb that does not
/// swing, such as a hand holding a rifle, meets the plants evenly.
pub(crate) fn sweep(own: f32, ahead: f32, most: f32) -> f32 {
    let swings = part(most / (0.35 * own + 0.3));
    let swing = if ahead > 0.0 { SWING * ahead * ahead / most.max(ahead) } else { 0.0 };
    0.75 * own * (1.0 - swings) + swing * swings
}
const SWING: f32 = 2.6;

impl Moves {
    const NEW: Self = Self { body: None, pace: [0.0; 2], limbs: None, fast: [0.0; LIMBS], most: [0.0; LIMBS] };

    /// Updates position and velocity of the player after `dt` more seconds. False: the player did not get there on
    /// foot, or there is no earlier position.
    fn body(&mut self, at: Place, dt: f32) -> bool {
        let by = self.body.map(|was| less(at, was).map(|x| x / dt));
        let Some(by) = by.filter(|by| size(*by) < CARRIED) else {
            *self = Self { body: Some(at).filter(|at| at.iter().all(|x| x.is_finite())), ..Self::NEW };
            return false;
        };
        let some = part(dt / 0.10);
        (self.body, self.pace) = (Some(at), [0, 1].map(|i| self.pace[i] + (by[i] - self.pace[i]) * some));
        true
    }

    /// The same for the hands and feet; None: they are not tracked at present.
    fn limbs(&mut self, at: Option<[Place; LIMBS]>, dt: f32) {
        let was = std::mem::replace(&mut self.limbs, at);
        let (Some(at), Some(was)) = (at, was) else {
            (self.fast, self.most) = ([0.0; LIMBS], [0.0; LIMBS]);
            return;
        };
        for i in 0..LIMBS {
            let fast = size(less(at[i], was[i])) / dt;
            self.fast[i] += (if fast.is_finite() { fast.min(2.0 * CARRIED) } else { 0.0 } - self.fast[i]) * part(dt / 0.04);
            self.most[i] = self.ahead(i).max(self.most[i] * (1.0 - part(dt / 2.5)));
        }
    }

    /// Horizontal speed of the player (m/s).
    fn own(&self) -> f32 {
        self.pace[0].hypot(self.pace[1])
    }

    /// How much faster than the player a limb is (m/s). Reduced for the legs: a knee moves more slowly than the foot
    /// below it.
    fn ahead(&self, i: usize) -> f32 {
        (self.fast[i] - self.own()).max(0.0) * if i < 2 { 1.0 } else { 0.65 }
    }

    /// Sweep speed of each limb (m/s); 0 while the player stands.
    fn sweeps(&self) -> [f32; LIMBS] {
        let own = self.own();
        let goes = part((own - GOES[0]) / (GOES[1] - GOES[0]));
        std::array::from_fn(|i| goes * sweep(own, self.ahead(i), self.most[i]))
    }
}

/// Position of the player's body and limbs.
#[derive(Clone, Copy)]
struct Stands {
    body: Place,
    limbs: [Place; LIMBS],
    /// Height of the ground at the player's feet and of the head; and how far the player is sneaking, 0 to 1.
    ground: f32,
    head: f32,
    sneaks: f32,
}

/// The plants at a position: their density (0 to 1), the top of the highest one, and the type of the densest one.
/// Plants no higher than `least` are ignored; those higher by `full` or more count completely. None: there are no
/// plants.
fn there(plants: &[Plant], at: Place, reach: f32, least: f32, full: f32) -> Option<(f32, f32, Of)> {
    let (mut free, mut top, mut most) = (1.0f32, least, (0.0, Of::Blades));
    for plant in plants {
        let (dx, dy, edge) = (plant.at[0] - at[0], plant.at[1] - at[1], THICK * plant.wide + reach);
        let far = dx * dx + dy * dy;
        if far >= edge * edge || plant.top <= least || plant.foot > at[2] + 0.5 {
            continue;
        }
        // The density decreases over the outer 35% of the radius.
        let is = part((edge - far.sqrt()) / (0.35 * edge)) * part((plant.top - least) / full);
        free *= 1.0 - 0.75 * is;
        top = top.max(plant.top);
        if is > most.0 {
            most = (is, plant.of);
        }
    }
    (free < 1.0).then_some((1.0 - free, top, most.1))
}

/// Source of the information on the plants around the player.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum By {
    Lists,
    /// The title's value for its own rustling sound.
    Rustle,
    /// The bush the player is in.
    Bush,
}

/// What each hand and each leg moves through at the player's position, and the source of that information. `rustle`,
/// `bush`: plant height according to these two sources, if known (m); `hands`: recent density at the hands.
fn touches(is: &Stands, sweeps: [f32; LIMBS], plants: &[Plant], rustle: Option<f32>, bush: Option<f32>, hands: f32, wet: f32) -> ([Brush; LIMBS], Option<By>) {
    // A plant of this height that surrounds the player.
    let around = |high: f32, of: Of| Plant { at: [is.body[0], is.body[1]], foot: is.ground, top: is.ground + high, wide: 2.0, of };
    let (rustle, bush) = (rustle.map(|high| [around(high, if high >= TALL { Of::Stalks } else { Of::Blades })]), bush.map(|high| [around(high, Of::Twigs)]));
    let mut by = None;
    let mut find = |at: Place, reach: f32, least: f32, full: f32| {
        let ways = [(Some(plants), By::Lists), (rustle.as_ref().map(|r| &r[..]), By::Rustle), (bush.as_ref().map(|b| &b[..]), By::Bush)];
        let mut best: Option<(f32, f32, Of)> = None;
        for (plants, way) in ways {
            // The title's value is used only if the lists contain nothing.
            if way == By::Rustle && best.is_some() {
                continue;
            }
            if let Some(found) = plants.and_then(|plants| there(plants, at, reach, least, full)) && best.is_none_or(|b| found.0 > b.0) {
                (best, by) = (Some(found), Some(way));
            }
        }
        best
    };
    // While sneaking: whether the plants reach up to the head.
    let hides = if is.sneaks > 0.0 { find(is.body, 0.35, is.ground + LEAST, 0.1).map_or(0.0, |(_, top, _)| is.sneaks * part((top - is.head + HIDES[0]) / HIDES[1])) } else { 0.0 };
    let limbs = std::array::from_fn(|i| {
        let hand = i < 2;
        let least = if hand { is.limbs[i][2] - FINGERS } else { is.ground + KNEE };
        let Some((thick, top, of)) = find(is.limbs[i], REACH[i / 2], least, 0.12) else { return Brush { wet, ..Brush::default() } };
        // While the hands pass through plants, contacts at the legs cannot be told apart from those at the hands and
        // are reduced, unless the player is concealed, with plants all around.
        let thick = if hand { thick } else { thick * (1.0 - part(1.3 * hands) * (1.0 - hides)) };
        Brush { of, thick, fast: sweeps[i], high: if hand { 1.0 } else { part((top - is.ground - KNEE) / (HIP - KNEE)) }, hides, wet }
    });
    (limbs, by)
}

/// Statistics since the last log line.
struct Told {
    since: Option<Instant>,
    /// Seconds: in motion; with plants, by source; with plants, by limb; concealed.
    went: f32,
    ways: [f32; 3],
    limbs: [f32; LIMBS],
    hid: f32,
    /// Height of the plants: integral over time (m s) and maximum (m); and the seconds for each type of plant.
    high: [f32; 2],
    of: [f32; 3],
    /// Comparison of the title's own value with the lists: number of checks, and in how many of them both, only the
    /// lists or only the title had plants; sum of the height differences and highest value of the title (m).
    looks: [u32; 4],
    apart: f32,
    titles: f32,
    /// Minimum and maximum height of the head and of the hands above the ground (m), to verify that these are the
    /// correct bones.
    up: [[f32; 2]; 2],
}

impl Told {
    const NEW: Self = Self { since: None, went: 0.0, ways: [0.0; 3], limbs: [0.0; LIMBS], hid: 0.0, high: [0.0; 2], of: [0.0; 3], looks: [0; 4], apart: 0.0, titles: 0.0, up: [[9.0, 0.0]; 2] };

    /// Adds `dt` seconds with this result of [`touches`]. `high`: height of the highest plant (m).
    fn count(&mut self, dt: f32, is: &Stands, (limbs, by): &([Brush; LIMBS], Option<By>), high: f32) {
        for (up, of) in self.up.iter_mut().zip([[is.head; 2], [is.limbs[0][2], is.limbs[1][2]]]) {
            *up = of.iter().fold(*up, |[low, high], at| [low.min(at - is.ground), high.max(at - is.ground)]);
        }
        let Some(by) = *by else { return };
        self.ways[by as usize] += dt;
        for (told, limb) in self.limbs.iter_mut().zip(limbs) {
            *told += if limb.thick > 0.05 { dt } else { 0.0 };
        }
        self.hid += if limbs[0].hides > 0.5 { dt } else { 0.0 };
        let most = limbs.iter().max_by(|a, b| a.thick.total_cmp(&b.thick)).map_or(Of::Blades, |b| b.of);
        self.of[most as usize] += dt;
        self.high = [self.high[0] + high * dt, if dt > 0.0 { self.high[1].max(high) } else { self.high[1] }];
    }

    /// The log line; None: the player moved for less than a second.
    fn line(&self, lists: &Lists, made: [u32; 2]) -> Option<String> {
        if self.went < 1.0 {
            return None;
        }
        let of = |s: f32| (100.0 * s / self.went).round();
        let ([list, rustle, bush], limbs, [blades, stalks, twigs]) = (self.ways.map(of), self.limbs.map(of), self.of.map(of));
        let through = self.ways.iter().sum::<f32>();
        let [looks, both, ours, titles] = self.looks;
        Some(format!(
            "grass: on foot for {:.0} s, {:.0}% of it through plants: by the lists {list}%, by the title's own number {rustle}%, in a bush {bush}%; hands {} {}%, legs {} {}%, hidden {}%; {:.1} m high ({:.1} at most), blades {blades}%, stalks {stalks}%, twigs {twigs}%; rustled for {} ms left, {} ms right; lists: {} of {} in use, {} near, {} plants around the player, {} read; the title's own number in {looks} looks: with the lists {both}, only they {ours}, only it {titles}, {:.2} m apart, {:.1} m at most; the head {:.2} to {:.2} m up, the hands {:.2} to {:.2}",
            self.went, of(through), limbs[0], limbs[1], limbs[2], limbs[3], of(self.hid), self.high[0] / through.max(0.01), self.high[1], made[0], made[1],
            lists.all[0], lists.all[1], lists.near.len(), lists.plants.len(), lists.read, self.apart / both.max(1) as f32, self.titles, self.up[0][0], self.up[0][1], self.up[1][0], self.up[1][1],
        ))
    }
}

/// Height of the highest plant that touches the player (m), determined as by the title: within a sphere around the body
/// centre.
fn tallest(plants: &[Plant], at: Place) -> f32 {
    let touch = |p: &&Plant| (p.at[0] - at[0]).hypot(p.at[1] - at[1]) < 0.7 + p.wide && p.top > at[2] - 0.7;
    plants.iter().filter(touch).fold(0.0, |high, p| high.max(p.top - p.foot))
}

/// State kept from frame to frame.
struct Watch {
    rests: bool,
    who: [u64; 2],
    /// Which of [`BONES`] the player's ped has.
    has: [bool; LIMBS + 1],
    now: f64,
    /// Time of the last query of rarely changing values; whether the player is neither in a scene nor in a vehicle;
    /// wetness.
    asked: f64,
    free: bool,
    wet: f32,
    lists: Lists,
    rustle: Rustle,
    /// Height of the rustling plants, and of the bush the player is in, from the last query (m).
    around: [Option<f32>; 2],
    moves: Moves,
    ground: f32,
    /// Recent density at the hands.
    hands: f32,
    /// How far the player hurries in the present frame, 0 to 1 (see [`HURRIES`]).
    hurries: f32,
    told: Told,
}

impl Watch {
    const fn new() -> Self {
        Self {
            rests: true, who: [0; 2], has: [false; LIMBS + 1], now: 0.0, asked: -1.0, free: false, wet: 0.0, lists: Lists::new(), rustle: Rustle { players: 0, next: 0 },
            around: [None; 2], moves: Moves::NEW, ground: 0.0, hands: 0.0, hurries: 0.0, told: Told::NEW,
        }
    }

    /// Stops tracking and discards the state, except for the statistics.
    fn rest(&mut self) {
        if !self.rests {
            *self = Self { told: std::mem::replace(&mut self.told, Told::NEW), ..Self::new() };
            crate::haptics::grass::tell(&[Brush::default(); LIMBS]);
        }
    }

    /// Processes one frame: what the player's hands and legs move through.
    fn look(&mut self, api: &Api, base: usize) -> [Brush; LIMBS] {
        const NOTHING: [Brush; LIMBS] = [Brush { of: Of::Blades, thick: 0.0, fast: 0.0, high: 0.0, hides: 0.0, wet: 0.0 }; LIMBS];
        self.rests = false;
        let me = api.ask(PLAYER_PED_ID, &[]);
        let [a, b] = me;
        // A vector consists of x and y in the first cell and z in the second.
        let place = |[xy, z]: [u64; 2]| [xy as u32, (xy >> 32) as u32, z as u32].map(f32::from_bits);
        if me != self.who {
            *self = Self { told: std::mem::replace(&mut self.told, Told::NEW), who: me, rests: false, ..Self::new() };
            self.has = BONES.map(|bone| me != [0; 2] && api.ask(BONE_INDEX, &[a, b, bone])[0] as i32 > 0);
        }
        if me == [0; 2] {
            return NOTHING;
        }
        let dt = if api.has(FRAME_TIME) { f32::from_bits(api.ask(FRAME_TIME, &[])[0] as u32) } else { 0.0 };
        let dt = if (0.001..0.5).contains(&dt) { dt } else { 0.025 };
        self.now += f64::from(dt);
        let body = place(api.ask(COORDS, &[a, b, 1]));
        let there = self.moves.body(body, dt);
        self.hurries = part((self.moves.own() - HURRIES[0]) / HURRIES[1]);
        let seldom = self.now - self.asked >= SELDOM;
        if seldom {
            self.asked = self.now;
            let is = |id: u64, cells: &[u64], unknown: bool| if api.has(id) { api.ask(id, cells)[0] & 0xFF != 0 } else { unknown };
            self.free = is(GAME_CAM, &[], true) && !is(SITS, &[a, b], false);
        }
        if !self.free || !there {
            self.moves.limbs(None, dt);
            self.hands = 0.0;
            return NOTHING;
        }
        let [east, north] = self.moves.pace;
        self.lists.sweep(base, body, self.now);
        self.lists.gather([body[0] + AHEAD * east, body[1] + AHEAD * north], self.now);
        if seldom {
            self.others(api, base, me, body);
        }
        let goes = if self.moves.own() > GOES[1] { dt } else { 0.0 };
        self.told.went += goes;
        if self.lists.plants.is_empty() && self.around == [None; 2] {
            self.moves.limbs(None, dt);
            self.hands = 0.0;
            return NOTHING;
        }
        let has = self.has;
        let is = self.stands(body, |i| has[i].then(|| place(api.ask(BONE_COORDS, &[a, b, BONES[i], 0, 0]))), dt);
        self.moves.limbs(Some(is.limbs), dt);
        let sweeps = self.moves.sweeps();
        let found = touches(&is, sweeps, &self.lists.plants, self.around[0], self.around[1], self.hands, self.wet);
        self.hands += (found.0[0].thick.max(found.0[1].thick) - self.hands) * part(dt / 0.6);
        self.told.count(goes, &is, &found, tallest(&self.lists.plants, body));
        found.0
    }

    /// What is felt of it: plants that conceal the crouched player, while the player hurries through them.
    fn felt(&self, limbs: [Brush; LIMBS]) -> [Brush; LIMBS] {
        limbs.map(|brush| Brush { thick: brush.thick * brush.hides * self.hurries, ..brush })
    }

    /// Position of the player from the bones; for bones that are not available, their approximate position.
    fn stands(&mut self, body: Place, bone: impl Fn(usize) -> Option<Place>, dt: f32) -> Stands {
        let near = |at: &Place| size(less(*at, body)) < 2.5;
        let own = self.moves.own().max(0.01);
        // Unit vector to the right of the direction of movement.
        let [x, y] = [self.moves.pace[1] / own, -self.moves.pace[0] / own];
        let limbs = std::array::from_fn(|i| {
            let (side, down) = (if i % 2 == 0 { -1.0 } else { 1.0 }, [0.15, MIDDLE - ANKLE][i / 2]);
            let out = side * [0.33, 0.12][i / 2];
            bone(i).filter(near).unwrap_or([body[0] + out * x, body[1] + out * y, body[2] - down])
        });
        let ground = limbs[2][2].min(limbs[3][2]) - ANKLE;
        // Follows the feet down immediately, but up only slowly, as both feet leave the ground while running.
        let was = if (self.ground - ground).abs() < 1.0 { self.ground } else { ground };
        self.ground = if ground < was { ground } else { was + (ground - was) * part(dt / 0.3) };
        let head = bone(LIMBS).filter(near).map_or(body[2] + 0.62, |head| head[2]);
        let sneaks = part((SNEAKS[0] - (head - self.ground)) / SNEAKS[1]) * part(TOO_FAST - own);
        Stands { body, limbs, ground: self.ground, head, sneaks }
    }

    /// Queries made a few times per second: the title's own value, the bush, the wetness.
    fn others(&mut self, api: &Api, base: usize, me: [u64; 2], body: Place) {
        let known = !self.lists.plants.is_empty();
        let tests = crate::haptics::measure::ON;
        let rustle = if !known || tests { self.rustle.look(base) } else { None };
        if let Some(title) = rustle.filter(|_| tests) {
            let ours = tallest(&self.lists.plants, body);
            let told = &mut self.told;
            told.looks[0] += 1;
            match (ours > 0.0, title > 0.0) {
                (true, true) => (told.looks[1], told.apart) = (told.looks[1] + 1, told.apart + (ours - title).abs()),
                (true, false) => told.looks[2] += 1,
                (false, true) => told.looks[3] += 1,
                _ => {}
            }
            told.titles = told.titles.max(title);
        }
        let ahead = self.moves.pace.map(|p| 0.6 * p / self.moves.own().max(0.01));
        // A ray from behind the player to ahead of the player, slightly above half the height of the bush.
        let bush = bush(base).filter(|high| {
            let up = body[2] - MIDDLE + (0.6 * high).clamp(0.25, 1.0);
            let [from, to] = [-1.0, 1.0].map(|way| [body[0] + way * ahead[0], body[1] + way * ahead[1], up]);
            self.moves.own() > GOES[0] && crate::cover::there(api) && crate::cover::leaves(api, from, to, me) == Some(true)
        });
        self.around = [rustle.filter(|high| !known && *high >= LEAST), bush];
        self.wet = peek::<f32>(base + WETNESS).map_or(0.0, part);
    }
}

/// Called by the script each frame. Active on foot (not under a parachute), while the haptics are playing and this
/// effect is enabled.
pub(crate) fn poll(api: &Api, driving: bool) {
    static WATCH: Mutex<Watch> = Mutex::new(Watch::new());
    let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    let on = crate::settings::haptics_grass() > 0.0 && crate::haptics::is_new() && crate::haptics::plays();
    if !on || driving || crate::chute::now().0 || ![PLAYER_PED_ID, COORDS, BONE_INDEX, BONE_COORDS].iter().all(|&id| api.has(id)) {
        return watch.rest();
    }
    let _timed = crate::cost::Timed::start(crate::cost::Site::Grass);
    let limbs = watch.look(api, crate::title::base());
    crate::haptics::grass::tell(&watch.felt(limbs));
    watch.tells();
}

impl Watch {
    /// For the log: once, that the lists can be read; with [`crate::haptics::measure::ON`] also the statistics, every
    /// 30 s.
    fn tells(&mut self) {
        static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !self.lists.plants.is_empty() && !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tracing::info!("grass: the title's lists of plants are read: {} of {} in use, {} near the player, {} plants around", self.lists.all[0], self.lists.all[1], self.lists.near.len(), self.lists.plants.len());
        }
        if !crate::haptics::measure::ON {
            return;
        }
        let since = *self.told.since.get_or_insert_with(Instant::now);
        if since.elapsed().as_secs() >= 30 {
            if let Some(line) = self.told.line(&self.lists, crate::haptics::grass::made()) {
                tracing::info!("{line}");
            }
            (self.told, self.lists.read) = (Told { since: Some(Instant::now()), ..Told::NEW }, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::tests::Title;
    use std::f32::consts::TAU;

    /// Mock title with a pool of holders, all of its slots empty.
    struct Fields {
        title: Title,
        first: usize,
        used: usize,
    }

    /// The plants of a list: their type bits, and height and width at scale 1 (m).
    type Looks = (u32, f32, f32);
    const LONG_GRASS: Looks = (1 << 8, 1.0, 0.5);
    const FLAT: f32 = 10.0;

    impl Fields {
        fn new(many: usize) -> Self {
            let mut title = Title::new();
            let [pool, first, used] = [0x40, HOLDER * many, 4 * many].map(|size| title.lump(size));
            (title.at(HOLDERS, pool), title.put(pool, first), title.put(pool + 8, [HOLDER as u32, many as u32]), title.put(pool + 0x28, used));
            Self { title, first, used }
        }

        /// Gives holder `i` a list of these plants (position, and size from 0, the smallest, to 1, the largest) in a
        /// box. Returns the address of the list.
        fn list(&mut self, i: usize, [low, high]: [Place; 2], (sorts, tall, wide): Looks, [least, most]: [f32; 2], plants: &[(Place, f32)]) -> usize {
            let t = &mut self.title;
            let (holder, list, looks, first) = (self.first + HOLDER * i, t.lump(0x190), t.lump(0xB0), t.lump(16 * plants.len()));
            (t.put(self.used + 4 * i, 0x8001_FFFFu32), t.put(holder + 0x30, 13u8), t.put(holder + 0x20, looks), t.put(holder + 0x110, list));
            (t.put(holder + 0xF0, low), t.put(holder + 0x100, high), t.put(holder + 0xE0, 0x1234_5678usize));
            (t.put(list + 0x80, low), t.put(list + 0x90, high), t.put(list + 0xA0, [least, most]));
            (t.put(list + 0x178, first), t.put(list + 0x180, plants.len() as u16));
            (t.put(looks + 0x30, [-0.5 * wide, -0.4 * wide, 0.0]), t.put(looks + 0x40, [0.5 * wide, 0.4 * wide, tall]), t.put(looks + 0xA4, sorts));
            for (n, (at, large)) in plants.iter().enumerate() {
                let to = [0, 1, 2].map(|i| ((at[i] - low[i]) / (high[i] - low[i]).max(1e-6) * 65_535.0).round() as u16);
                (t.put(first + 16 * n, to), t.put(first + 16 * n + 0xB, (large * 255.0).round() as u8));
            }
            list
        }

        /// A field of plants all around, `apart` metres from one to the next, distributed over ten lists.
        fn field(&mut self, looks: Looks, apart: f32) {
            let (mut dice, mut at) = (77u32, 0);
            let mut roll = || { dice ^= dice << 13; dice ^= dice >> 17; dice ^= dice << 5; (dice >> 8) as f32 / 16_777_216.0 };
            for side in [-20.0f32, 0.0] {
                for along in 0..5 {
                    let low = [100.0 + side, 180.0 + 20.0 * along as f32, FLAT];
                    let n = (20.0 / apart) as usize;
                    let plants: Vec<(Place, f32)> = (0..n * n).map(|i| ([low[0] + apart * ((i % n) as f32 + roll()), low[1] + apart * ((i / n) as f32 + roll()), FLAT], roll())).collect();
                    self.list(at, [low, [low[0] + 20.0, low[1] + 20.0, FLAT + 0.5]], looks, [0.9, 1.1], &plants);
                    at += 1;
                }
            }
        }

        fn base(&self) -> usize {
            self.title.base()
        }
    }

    /// What is known around a position once everything has been read.
    fn known(base: usize, player: Place) -> Lists {
        let mut lists = Lists::new();
        for n in 0..200 {
            let now = 0.02 * f64::from(n);
            lists.sweep(base, player, now);
            lists.gather([player[0], player[1]], now);
        }
        lists
    }

    #[test]
    fn the_lists_are_read_as_the_title_has_them() {
        let mut f = Fields::new(60);
        let boxed = |x: f32, y: f32| [[x, y, 9.0], [x + 20.0, y + 20.0, 11.0]];
        let one = |x: f32, y: f32| [([x, y, 10.0], 1.0)];
        f.list(3, boxed(90.0, 190.0), LONG_GRASS, [0.8, 1.2], &[([100.0, 200.0, 10.0], 0.0), ([101.0, 201.5, 9.5], 1.0), ([108.0, 208.0, 10.0], 1.0), ([100.5, 199.0, 10.0], 0.5)]);
        f.list(17, boxed(99.0, 199.0), (1 << 2, 1.5, 2.0), [1.0, 1.0], &one(102.0, 200.0));
        // Excluded: too far away, simplified plants for the distance, a lawn, rocks, another type of entity, on a
        // cliff, an empty slot.
        f.list(41, boxed(300.0, 190.0), LONG_GRASS, [1.0, 1.0], &one(301.0, 200.0));
        let far = f.list(44, boxed(90.0, 190.0), LONG_GRASS, [1.0, 1.0], &one(100.0, 200.0));
        f.title.put(far + 0x150, 1u8);
        f.list(45, boxed(90.0, 190.0), (1 << 1, 0.2, 0.5), [1.0, 1.4], &one(100.0, 200.0));
        f.list(50, boxed(90.0, 190.0), (1 << 7, 1.0, 0.5), [1.0, 1.0], &one(100.0, 200.0));
        f.list(51, boxed(90.0, 190.0), LONG_GRASS, [1.0, 1.0], &one(100.0, 200.0));
        f.title.put(f.first + HOLDER * 51 + 0x30, 5u8);
        f.list(52, [[90.0, 190.0, 40.0], [110.0, 210.0, 41.0]], LONG_GRASS, [1.0, 1.0], &one(100.0, 200.0));
        f.list(59, boxed(90.0, 190.0), LONG_GRASS, [1.0, 1.0], &one(100.0, 200.0));
        f.title.put(f.used + 4 * 59, 0x8000_0000u32);
        // 2 m high: counts as reeds. One of the last holders, which are read individually.
        f.list(58, boxed(90.0, 190.0), (1 << 3, 2.0, 0.4), [1.0, 1.0], &one(99.0, 200.5));
        let lists = known(f.base(), [100.0, 200.0, 11.0]);
        assert_eq!((lists.all, lists.near.len()), ([9, 60], 3));
        let near = |p: &Plant, at: [f32; 2], foot: f32, top: f32, wide: f32, of: Of| {
            [p.at[0] - at[0], p.at[1] - at[1], p.foot - foot, p.top - top, p.wide - wide].iter().all(|off| off.abs() < 0.002) && p.of == of
        };
        let is = &lists.plants;
        assert_eq!(is.len(), 5, "{is:?}");
        assert!(near(&is[0], [100.0, 200.0], 10.0, 10.8, 0.2, Of::Blades) && near(&is[1], [101.0, 201.5], 9.5, 10.7, 0.3, Of::Blades) && near(&is[2], [100.5, 199.0], 10.0, 11.0, 0.25, Of::Blades), "{is:?}");
        assert!(near(&is[3], [102.0, 200.0], 10.0, 11.5, 1.0, Of::Twigs) && near(&is[4], [99.0, 200.5], 10.0, 12.0, 0.2, Of::Stalks), "{is:?}");
    }

    /// Invalid pointers, sizes and coordinates, as in another build of the title, are not used.
    #[test]
    fn another_title_has_no_plants() {
        let player = [100.0, 200.0, 11.0];
        let mut f = Fields::new(40);
        let all = [([100.0, 200.0, 10.0], 1.0); 300];
        let list = f.list(20, [[90.0, 190.0, 9.0], [110.0, 210.0, 11.0]], LONG_GRASS, [1.0, 1.0], &all);
        let (base, holder) = (f.base(), f.first + HOLDER * 20);
        let some = || known(base, player).plants.len();
        assert_eq!(some(), 300);
        let pool = peek::<usize>(base + HOLDERS).unwrap();
        for at in [base + HOLDERS, pool, pool + 0x28, holder + 0x20, holder + 0x110, list + 0x178] {
            let was = peek::<usize>(at).unwrap();
            for wrong in [0, 0x10, usize::MAX - 3, 0x7FFF_FFFF_0000] {
                f.title.put(at, wrong);
                assert_eq!(some(), 0, "{:x} {wrong:x}", at - base.min(at));
            }
            f.title.put(at, was);
        }
        let (size, many) = (pool + 8, list + 0x180);
        for (at, wrong, right) in [(size, 0x140u32, HOLDER as u32), (size + 4, u32::MAX, 40), (size + 4, 0, 40), (many, 10_000, 300), (many, 0, 300)] {
            f.title.put(at, wrong);
            assert_eq!(some(), 0, "{at:x} {wrong}");
            f.title.put(at, right);
        }
        for (at, wrong) in [(holder + 0xF0, f32::NAN), (list + 0x80, f32::NAN), (list + 0x84, f32::INFINITY), (list + 0x90, -1e30), (list + 0xA0, f32::NAN), (list + 0xA4, f32::INFINITY)] {
            let was = peek::<f32>(at).unwrap();
            f.title.put(at, wrong);
            let lists = known(base, player);
            assert!(lists.plants.iter().all(|p| [p.at[0], p.at[1], p.top, p.wide].iter().all(|x| x.is_finite())), "{at:x} {wrong}");
            f.title.put(at, was);
        }
        assert_eq!(some(), 300);
        // The list is removed while its plants are read: nothing is read from it any more.
        let mut lists = known(base, player);
        f.title.put(holder + 0x110, 0usize);
        lists.gather([105.0, 200.0], 9.0);
        assert!(lists.plants.is_empty());
    }

    /// A large number of plants is read in parts, and only the nearest ones are kept.
    #[test]
    fn a_dense_meadow_is_read_piece_by_piece() {
        let mut f = Fields::new(512);
        f.field(LONG_GRASS, 0.21);
        let player = [100.0, 220.0, FLAT + 1.0];
        let mut lists = Lists::new();
        let (mut frames, mut most) = (0, 0);
        while lists.plants.is_empty() {
            let was = lists.read;
            lists.sweep(f.base(), player, 0.02 * f64::from(frames));
            lists.gather([player[0], player[1]], 0.02 * f64::from(frames));
            (frames, most) = (frames + 1, most.max(lists.read - was));
            assert!(frames < 100);
        }
        assert!(most <= 256 * READS && lists.read >= 4 * 9000, "{most} in a frame, {} in all, {frames} frames", lists.read);
        assert!((MOST / 2..=MOST).contains(&lists.plants.len()), "{}", lists.plants.len());
        let far = |p: &Plant| (p.at[0] - player[0]).hypot(p.at[1] - player[1]);
        assert!(lists.plants.iter().all(|p| far(p) < 3.0) && lists.plants.iter().any(|p| far(p) > 1.5));
    }

    /// A ped moving north: speed (m/s), steps per second, amplitude of the hand swing (m), and height of the hands and
    /// of the head above the ground (m).
    #[derive(Clone, Copy)]
    struct Way {
        pace: f32,
        steps: f32,
        swing: f32,
        hands: f32,
        head: f32,
    }
    const WALKS: Way = Way { pace: 1.4, steps: 1.8, swing: 0.25, hands: 0.85, head: 1.62 };
    const RUNS: Way = Way { pace: 3.1, steps: 2.7, swing: 0.27, hands: 1.05, head: 1.58 };
    const SPRINTS: Way = Way { pace: 6.0, steps: 3.7, swing: 0.35, hands: 1.05, head: 1.55 };
    const SNEAKS: Way = Way { pace: 1.0, steps: 1.5, swing: 0.10, hands: 0.70, head: 1.15 };
    /// Hurries in a crouch.
    const HURRIES: Way = Way { pace: 2.4, steps: 2.4, swing: 0.18, hands: 0.70, head: 1.12 };
    const STANDS: Way = Way { pace: 0.0, steps: 0.5, swing: 0.06, hands: 0.85, head: 1.62 };

    impl Way {
        /// Position of the body centre and of [`BONES`]: the left hand swings forward together with the right leg.
        fn at(&self, t: f32) -> (Place, [Place; LIMBS + 1]) {
            let (body, turns) = ([100.0, 200.0 + self.pace * t, FLAT + MIDDLE], TAU * 0.5 * self.steps);
            let stride = self.pace / turns;
            let along = |side: f32, far: f32, way: f32, up: f32| [body[0] + side, body[1] + far * way * (turns * t).sin(), FLAT + up];
            (body, [along(-0.33, self.swing, 1.0, self.hands), along(0.33, self.swing, -1.0, self.hands), along(-0.12, stride, -1.0, ANKLE), along(0.12, stride, 1.0, ANKLE), along(0.0, 0.0, 0.0, self.head)])
        }

        /// Direction of the left hand's swing at `t` seconds: positive while it swings forward, negative while it
        /// swings back (-1 to 1).
        fn forward(&self, t: f32) -> f32 {
            (TAU * 0.5 * self.steps * t).cos()
        }
    }

    /// State of the player when the mock title is queried: type of movement, time since its start (s), and whether
    /// foliage is in the way.
    static STATE: Mutex<(Way, f32, bool)> = Mutex::new((WALKS, 0.0, false));

    fn api() -> Api {
        crate::vh::fake::game(Box::new(|id, cells| {
            let (way, t, leaves) = *STATE.lock().unwrap();
            let (body, bones) = way.at(t);
            let place = |p: Place| Some([u64::from(p[0].to_bits()) | u64::from(p[1].to_bits()) << 32, p[2].to_bits().into()]);
            match id {
                PLAYER_PED_ID => Some([7, 1]),
                COORDS => place(body),
                BONE_INDEX => Some([5, 0]),
                BONE_COORDS => place(bones[BONES.iter().position(|b| *b == cells[2]).unwrap()]),
                FRAME_TIME => Some([u64::from(0.025f32.to_bits()), 0]),
                GAME_CAM => Some([1, 0]),
                SITS => Some([0; 2]),
                _ => crate::cover::tests::hedge(id, cells, leaves),
            }
        }))
    }

    /// The player moves this way for `seconds`, at 40 frames per second: what the limbs pass through in each frame,
    /// after the first second.
    fn goes(base: usize, way: Way, seconds: f32, leaves: bool) -> (Watch, Vec<(f32, [Brush; LIMBS])>) {
        let (api, mut watch, mut all) = (api(), Watch::new(), Vec::new());
        for n in 0..(seconds * 40.0) as usize {
            let t = n as f32 / 40.0;
            *STATE.lock().unwrap() = (way, t, leaves);
            let is = watch.look(&api, base);
            if t > 1.0 {
                all.push((t, is));
            }
        }
        (watch, all)
    }

    /// Averages for each limb: density, density times sweep speed, height; and the average concealment.
    fn told(all: &[(f32, [Brush; LIMBS])]) -> ([f32; LIMBS], [f32; LIMBS], [f32; LIMBS], f32) {
        let mean = |of: &dyn Fn(&[Brush; LIMBS]) -> f32| all.iter().map(|a| of(&a.1)).sum::<f32>() / all.len() as f32;
        let each = |of: fn(&Brush) -> f32| [0, 1, 2, 3].map(|i| mean(&|b| of(&b[i])));
        (each(|b| b.thick), each(|b| b.thick * b.fast), each(|b| b.high), mean(&|b| b[0].hides))
    }

    #[test]
    fn plants_are_felt_where_they_reach_the_body() {
        let of = |looks: Looks, apart: f32, way: Way| {
            let mut f = Fields::new(64);
            f.field(looks, apart);
            told(&goes(f.base(), way, 9.0, false).1)
        };
        let field = |high: f32| (1 << 8, high, 0.5);
        for (name, way) in [("walks", WALKS), ("runs", RUNS), ("sprints", SPRINTS), ("sneaks", SNEAKS)] {
            for high in [0.2, 0.5, 0.8, 1.1, 2.2] {
                let (thick, fast, up, hides) = of(field(high), 0.35, way);
                println!("{name} through {high} m: thick {thick:.2?}, m/s of it {fast:.2?}, up {up:.2?}, hides {hides:.2}");
            }
        }
        // A lawn has no effect. Knee-high plants are felt at the legs, waist-high ones at the hands, and more of them
        // at a higher speed.
        assert_eq!(of(field(0.2), 0.35, RUNS).0, [0.0; 4]);
        let (knee, waist) = (of(field(0.55), 0.35, WALKS), of(field(1.1), 0.35, WALKS));
        assert!(knee.0[..2] == [0.0; 2] && knee.0[2] > 0.3 && knee.0[3] > 0.3 && knee.2[2] < 0.45, "{knee:?}");
        assert!(waist.0[0] > 0.6 && waist.0[1] > 0.6 && waist.0[2] < 0.35 && waist.2[0] > 0.9, "{waist:?}");
        let sprints = of(field(1.25), 0.35, SPRINTS);
        assert!(sprints.1[0] > 2.5 * waist.1[0] && sprints.1[1] > 2.5 * waist.1[1], "{sprints:?}");
        // Plants that are waist-high when walking conceal a sneaking player, and are felt at all four limbs.
        let hides = of(field(1.1), 0.35, SNEAKS);
        assert!(hides.3 > 0.7 && hides.0.iter().all(|t| *t > 0.5) && waist.3 == 0.0, "{hides:?}");
        assert!(of(field(0.5), 0.35, SNEAKS).3 < 0.1);
        // Scattered tufts: less contact.
        let thin = of(field(1.1), 1.2, WALKS);
        assert!((0.04..0.6).contains(&(thin.0[0] + thin.0[1])), "{thin:?}");
        // Standing, with only slight movement of the hands: no effect.
        assert_eq!(of(field(1.1), 0.35, STANDS).1, [0.0; 4]);
    }

    /// Upright, at any speed, and while sneaking slowly nothing is felt; nor of plants that do not conceal the player.
    #[test]
    fn plants_are_felt_only_while_hurrying_in_a_crouch() {
        let of = |high: f32, way: Way| {
            let mut f = Fields::new(64);
            f.field((1 << 8, high, 0.5), 0.35);
            let (watch, all) = goes(f.base(), way, 6.0, false);
            all.iter().map(|(_, limbs)| watch.felt(*limbs).iter().map(|b| b.thick * b.fast).sum::<f32>()).fold(0.0, f32::max)
        };
        for way in [WALKS, RUNS, SPRINTS, SNEAKS, STANDS] {
            assert_eq!(of(1.1, way), 0.0, "{} m/s", way.pace);
        }
        assert!(of(1.1, HURRIES) > 2.0 && of(1.6, HURRIES) > 2.0 && of(0.45, HURRIES) == 0.0, "{} {}", of(1.1, HURRIES), of(0.45, HURRIES));
    }

    #[test]
    fn one_hand_after_the_other() {
        for way in [WALKS, SPRINTS] {
            let mut f = Fields::new(64);
            f.field((1 << 8, 1.35, 0.5), 0.35);
            let (_, all) = goes(f.base(), way, 9.0, false);
            let part = |hand: usize, forward: bool| all.iter().filter(|(t, _)| (way.forward(*t) > 0.0) == forward).map(|(_, b)| b[hand].thick * b[hand].fast).sum::<f32>();
            assert!(part(0, true) > 2.5 * part(0, false) && part(1, false) > 2.5 * part(1, true), "{}: {} {}, {} {}", way.pace, part(0, true), part(0, false), part(1, true), part(1, false));
        }
    }

    /// Reads of the title's memory per frame while sprinting through a dense meadow: average and maximum.
    #[test]
    fn it_costs_little() {
        let mut f = Fields::new(4096);
        f.field(LONG_GRASS, 0.25);
        let (api, mut watch) = (api(), Watch::new());
        let reads: Vec<u64> = (0..400).map(|n| {
            *STATE.lock().unwrap() = (SPRINTS, n as f32 / 40.0, false);
            let was = crate::cost::CHECKS.load(std::sync::atomic::Ordering::Relaxed);
            watch.look(&api, f.base());
            crate::cost::CHECKS.load(std::sync::atomic::Ordering::Relaxed) - was
        }).collect();
        let (most, mean) = (reads.iter().max().unwrap(), reads.iter().sum::<u64>() / 400);
        println!("{mean} reads in a frame, {most} at most, {} plants around the player", watch.lists.plants.len());
        assert!(*most < 100 && mean < 40, "{most} {mean}");
    }

    #[test]
    fn being_moved_by_a_scene_is_no_movement() {
        let mut f = Fields::new(64);
        f.field(LONG_GRASS, 0.35);
        let api = api();
        let mut watch = Watch::new();
        let mut look = |way: Way, t: f32| { *STATE.lock().unwrap() = (way, t, false); watch.look(&api, f.base()) };
        let some = |b: &[Brush; LIMBS]| b.iter().any(|b| b.thick > 0.0 && b.fast > 0.0);
        let on: Vec<bool> = (0..120).map(|n| some(&look(WALKS, n as f32 * 0.025))).collect();
        assert!(!on[..2].contains(&true) && on[60..].iter().filter(|b| **b).count() > 40, "{on:?}");
        // Teleported 20 m within the same field: the jump itself has no effect, and afterwards the contacts continue.
        assert!(!some(&look(WALKS, 17.3)) && !some(&look(WALKS, 17.325)));
        let on = (0..80).map(|n| look(WALKS, 17.35 + n as f32 * 0.025)).collect::<Vec<_>>();
        assert!(on.iter().all(|b| b.iter().all(|b| b.fast < 6.0)) && on.iter().filter(|b| some(b)).count() > 40);
    }

    /// Where the lists contain nothing: the title's value for its rustling sound, and a bush with collision.
    #[test]
    fn the_title_has_numbers_of_its_own() {
        let mut f = Fields::new(16);
        let base = f.base();
        // The objects that play the footsteps of each ped; the one at index 40 is the player's.
        let t = &mut f.title;
        let [pool, first, used] = [0x40, 0x500 * 50, 4 * 50].map(|size| t.lump(size));
        (t.at(STEPPERS, pool), t.put(pool, first), t.put(pool + 8, [0x500u32, 50]), t.put(pool + 0x28, used));
        for i in 0..50 {
            let of = t.lump(0xC0);
            (t.put(first + 0x500 * i + 0x40, of), t.put(of + 0xB0, if i == 40 { t.player } else { 0x99_0000 + i }), t.put(used + 4 * i, 0x1_FFFFu32));
        }
        let players = first + 0x500 * 40;
        let now = clock(base).unwrap();
        let rustles = |f: &Fields, half: f32, until: u32| (f.title.put(players + RUSTLES, half), f.title.put(players + RUSTLES + 4, until));
        rustles(&f, 0.6, now + 100);
        let mut rustle = Rustle { players: 0, next: 0 };
        assert_eq!([rustle.look(base), rustle.look(base)], [None, Some(1.2)], "some of them at a time");
        rustles(&f, 0.6, now);
        assert_eq!(rustle.look(base), Some(0.0), "that is over");
        rustles(&f, f32::NAN, now + 100);
        assert_eq!(rustle.look(base), Some(0.0));
        rustles(&f, 0.6, now + 100);
        let (watch, all) = goes(base, WALKS, 5.0, false);
        let is = told(&all);
        assert!(is.0[0] > 0.5 && is.0[1] > 0.5 && is.1[0] > 0.3 && is.3 == 0.0 && watch.told.ways[1] > 3.0, "{is:?}");
        rustles(&f, 0.0, 0);
        assert_eq!(told(&goes(base, WALKS, 3.0, true).1).0, [0.0; 4]);
        // A bush: no effect while it is only detected ahead of the player; inside it, twigs touch the player.
        let who = peek::<u32>(f.title.player + 0x9C).unwrap() & 0x1_FFFF;
        let looks = f.title.sorts((0x6_0000, 0xABB_EECC), who, &[(LOOKS_OUT, 0x400)])[0];
        (f.title.put(looks + SAW, [0u8, 1]), f.title.put(looks + SAW + 4, 1.3f32));
        assert_eq!((bush(base), told(&goes(base, WALKS, 3.0, false).1).0), (Some(1.3), [0.0; 4]));
        let (watch, all) = goes(base, WALKS, 3.0, true);
        assert!(all.iter().all(|(_, b)| b[0].thick > 0.6 && b[0].of == Of::Twigs) && watch.told.ways[2] > 1.5);
        for wrong in [[1u8, 1], [0, 0]] {
            f.title.put(looks + SAW, wrong);
            assert_eq!(bush(base), None);
        }
        assert_eq!((bush(0), Rustle { players: 0, next: 0 }.look(0)), (None, None));
    }

    #[test]
    fn the_log_line_summarizes_the_plants() {
        let mut f = Fields::new(64);
        f.field(LONG_GRASS, 0.35);
        let (mut watch, _) = goes(f.base(), WALKS, 11.0, false);
        let line = watch.told.line(&watch.lists, [31, 28]).unwrap();
        assert!(line.starts_with("grass: on foot for 1") && line.contains("rustled for 31 ms left, 28 ms right; lists: 10 of 64 in use") && line.ends_with("the head 1.62 to 1.62 m up, the hands 0.85 to 0.85"), "{line}");
        watch.rest();
        assert!(watch.rests && watch.lists.near.is_empty() && watch.told.line(&watch.lists, [0; 2]).is_some(), "what was counted is kept");
        assert_eq!(Told::NEW.line(&watch.lists, [0; 2]), None);
    }
}
