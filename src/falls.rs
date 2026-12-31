//! Objects that peds near the player drop because of the player's actions: a phone knocked out of a hand, a bottle, a
//! gun. The title plays a sound for them, but no haptics.
//!
//! They are detected in the title's memory, which is only read: the list of the peds near the player (directly before
//! that of the vehicles, which passing.rs reads), and the objects attached to each of these peds. An object that is not
//! attached any more but still exists is falling. From then on it is tracked in every frame: where its descent is
//! interrupted and a ray finds a surface below it, it has landed. haptics/small.rs receives the kind of object, the
//! surface, and a level from the impact speed and the distance from the player.
//!
//! An object is attributed to the player if the player is hitting, shooting or aiming at a ped, or was shortly before,
//! or is so close to the ped that both have collided. Breaking glass is reported whoever dropped or threw it.
//!
//! What the player has eaten, drunk or smoked is thrown away without haptics, except where it lands in a bin: a container is an object
//! near the player with the dimensions of one ([`Bin`]) whose box surrounds the thrown object as it comes to rest.
//!
//! The same readings show that a ped has flicked a cigarette at the player, which the title reports as a blow: a thin
//! object has just left its hand ([`flicked`], for src/hurt.rs).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Duration;

use crate::building_doors::{Placed, THING, corners, dot, less, placed};
use crate::ground::{both, clock, hit, player_component, player_ped};
use crate::haptics::feet::Ground;
use crate::haptics::small::{Does, Falling, Onto, THINGS as SMALL_THINGS, does_since};
use crate::loader::peek;
use crate::passing::{Pool, pool};
use crate::vh::Api;

/// Component of a ped (ground.rs) with its perception of the surroundings, and the list of nearby peds in it: its
/// offset, the address of its function table in the title's image, which identifies it, and the maximum number of
/// entries. The list consists of the function table, the handles (nearest first) and their number.
const KNOWS: usize = 0x0B;
const NEAR: usize = 0x380;
const LIST: usize = 0x634_D300;
const MANY: usize = 24;
/// Entity types of the title: peds and objects.
pub(crate) const PEOPLE: u32 = 3;
pub(crate) const THINGS: u32 = 4;
/// Offsets in an entity of any type: the model, which is the first field read here, and the handle.
const FROM: usize = 0x20;
const NUMBER: usize = 0x9C;
/// Offset of the bounding box in a model: minimum and maximum corner.
const BOX: usize = 0x30;

/// Attachments are kept in a component of the entity (ground.rs): address of the component table of the first entity
/// type, size of the table of one type, and the offset of the component's index in it (one byte).
const TOLD: usize = 0xABB_F3B0;
const EACH: usize = 0x238;
const WHICH: u32 = 0x39;
/// Offsets in that component: the entity it is attached to, followed by the first entity attached to it and the next
/// one attached to the same entity; and whether it is attached (one byte).
const TO: usize = 0x10;
const TIED: usize = 0x14C;

type Place = [f32; 3];

/// Horizontal distance (m).
pub(crate) fn far(a: Place, b: Place) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// A ped or an object: handle, position and model.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct One {
    pub of: u32,
    pub place: Place,
    pub made: usize,
}

pub(crate) fn one(at: usize, sort: u32) -> Option<One> {
    let is = peek::<[u32; (NUMBER - FROM) / 4 + 1]>(at.wrapping_add(FROM))?;
    let f = |i: usize| f32::from_bits(is[i]);
    // Positions are stored relative to a grid of 32 m (passing.rs).
    let square = |shift: u32| 32.0 * f32::from((is[23] >> shift) as u16 as i16);
    let place = [f(20) + square(0), f(21) + square(16), f(22)];
    (is[4] & 0xFF == sort && place.iter().all(|x| x.abs() < 50_000.0)).then(|| One { of: is[31], place, made: both(is[0], is[1]) })
}

/// All entities of one type, and their attachments.
pub(crate) struct Sort {
    sort: u32,
    pool: Pool,
    /// Number of components per entity, index of the attachment component, and address of the table with their slots;
    /// address and size of the attachment components.
    places: (u32, u32, usize),
    ties: [usize; 2],
}

impl Sort {
    pub(crate) fn new(base: usize, sort: u32) -> Option<Self> {
        let told = peek::<[u32; 16]>(base + TOLD + EACH * sort as usize)?;
        let (long, which) = (told[5], told[WHICH as usize / 4] >> (8 * (WHICH % 4)) & 0xFF);
        if long == 0 || which == 0xFF {
            return None;
        }
        let ties = peek::<[usize; 2]>(both(told[12], told[13]).wrapping_add(16 * which as usize))?;
        Some(Self { sort, pool: pool(base, sort)?, places: (long, which, both(told[8], told[9])), ties })
    }

    /// The entity with this handle, if the handle is still valid.
    pub(crate) fn find(&self, number: u32) -> Option<One> {
        one(self.pool.find(number)?, self.sort).filter(|one| one.of == number)
    }

    /// Address of its attachment component. None: it has none.
    fn at(&self, number: u32) -> Option<usize> {
        let (long, which, places) = self.places;
        let place = (number & 0x1_FFFF).wrapping_mul(long).wrapping_add(which) as usize;
        let place = peek::<u16>(places.wrapping_add(2 * place)).filter(|p| *p != u16::MAX)?;
        Some(self.ties[0].wrapping_add(usize::from(place).wrapping_mul(self.ties[1])))
    }

    /// The entity it is attached to, the first entity attached to it, and the next one attached to the same entity; 0:
    /// none.
    fn ties(&self, number: u32) -> [usize; 3] {
        self.at(number).and_then(|at| peek(at.wrapping_add(TO))).unwrap_or_default()
    }

    /// Its address.
    pub(crate) fn address(&self, number: u32) -> Option<usize> {
        self.pool.find(number)
    }

    pub(crate) fn is_tied(&self, number: u32) -> bool {
        self.ties(number)[0] != 0 && self.at(number).and_then(|at| peek::<u8>(at.wrapping_add(TIED))).is_some_and(|is| is != 0)
    }
}

/// A ped near the player, and the objects attached to it.
#[derive(Clone, PartialEq, Debug)]
struct Near {
    who: u32,
    place: Place,
    has: Vec<u32>,
}

/// Maximum distance from the player (m), maximum number of peds, and maximum number of objects per ped.
const REACH: f32 = 6.5;
const AT_ONCE: usize = 6;
const EACH_HAS: usize = 12;
/// The player has more: weapons, a holster, a bag.
const PLAYER_HAS: usize = 28;

/// Handles of the peds near the player, including animals, nearest first. None: the list is not readable.
pub(crate) fn nearby(base: usize) -> Option<Vec<u32>> {
    let list = peek::<[u32; 2 + MANY + 1]>(player_component(base, KNOWS)?.wrapping_add(NEAR))?;
    let many = list[2 + MANY] as usize;
    // The address of its function table identifies the list.
    (both(list[0], list[1]) == base + LIST && many <= MANY).then(|| list[2..2 + many].to_vec())
}

/// The peds near the player, and those of `also` that still exist. None: the memory is not readable. `mine`: the player as
/// well, first.
fn people(base: usize, me: &One, also: &[u32], mine: bool) -> Option<Vec<Near>> {
    let list = nearby(base)?;
    let (people, things) = (Sort::new(base, PEOPLE)?, Sort::new(base, THINGS)?);
    let mut all: Vec<Near> = Vec::new();
    for &who in mine.then_some(&me.of).into_iter().chain(&list).chain(also) {
        let is_me = who == me.of;
        if all.len() == AT_ONCE + usize::from(mine) || is_me && !mine || all.iter().any(|n| n.who == who) {
            continue;
        }
        let is = if is_me { Some(*me) } else { people.find(who) };
        let Some(is) = is.filter(|is| far(is.place, me.place) < REACH) else { continue };
        let (mut has, mut next) = (Vec::new(), people.ties(who)[1]);
        for _ in 0..if is_me { PLAYER_HAS } else { EACH_HAS } {
            let Some(of) = peek::<u32>(next.wrapping_add(NUMBER)).filter(|_| next != 0) else { break };
            next = match of >> 17 & 0x1F {
                THINGS => {
                    has.push(of);
                    things.ties(of)[2]
                }
                // An attached entity of another type: only the next one matters.
                sort => Sort::new(base, sort).map_or(0, |sort| sort.ties(of)[2]),
            };
        }
        all.push(Near { who, place: is.place, has });
    }
    Some(all)
}

/// Dimensions of a model (m), the largest first. None: not plausible.
pub(crate) fn size(made: usize) -> Option<[f32; 3]> {
    let [low, high] = peek::<[[f32; 4]; 2]>(made.wrapping_add(BOX))?;
    let mut size = [0, 1, 2].map(|i| high[i] - low[i]);
    size.sort_by(|a, b| b.total_cmp(a));
    size.iter().all(|x| (0.0..20.0).contains(x)).then_some(size)
}

/// Gravitational acceleration (m/s²).
const G: f32 = 9.81;
/// An object has landed when it is slower than this share of its speed in free fall, by at least this much (m/s), after
/// it has fallen at least this fast (m/s).
const PART: f32 = 0.55;
const SLOWER: f32 = 0.15;
const FELL: f32 = 0.5;
/// Approximate share of its speed that an object keeps when it bounces.
const BOUNCES: f32 = 0.3;
/// Minimum time between two landings (s), maximum number of landings, highest level of each as a share of the previous
/// one, and maximum tracking time (s).
const APART: f64 = 0.05;
const LANDS: u32 = 3;
const WEAKER: f32 = 0.7;
const LONGEST: f64 = 4.0;
/// An object is at rest once its vertical speed has been below this value (m/s) for this long (s).
const RESTS: (f32, f32) = (0.15, 0.4);

/// Dimensions of a bin (m): the lower and upper limits of its shorter and its longer side and of its height, the largest ratio of the two
/// sides, and the minimum of the vertical part of its axis.
const BIN: [[f32; 2]; 3] = [[0.14, 0.75], [0.16, 0.95], [0.20, 1.35]];
const BIN_LONG: f32 = 2.2;
const UPRIGHT: f32 = 0.9;
/// What has landed in it is at most this far below its box (m), and lies within this share of its height or within so many metres above
/// its bottom: the seat of a chair and the top of a table are higher.
const SINKS: f32 = 0.06;
const AT_MOST: (f32, f32) = (0.42, 0.25);
/// Largest distance of a bin from the place where the object leaves the hand (m), and the maximum number of bins.
const THROWS: f32 = 5.0;
const BINS: usize = 6;
/// A bin that belongs to a building is none of the objects. What has landed at this height above the floor on which the player stands is in
/// one (m): 0.32 to 0.54 there, and up to 0.1 on the floor itself. Height of the player's centre above that floor (m).
const RAISED: std::ops::Range<f32> = 0.25..1.0;
const MIDDLE: f32 = 1.0;
/// A bottle or a can: its length as a multiple of the next dimension, and its third dimension as a share of that, at least.
const ROUND: [f32; 2] = [1.3, 0.8];

/// An object near the player into which something can be thrown.
#[derive(Clone, Copy, Debug)]
struct Bin {
    is: Placed,
    corners: [Place; 2],
}

impl Bin {
    /// None: it does not have the dimensions of one, or it does not stand upright.
    fn of(address: usize) -> Option<Self> {
        let is = placed(address, THING)?;
        let corners = corners(address, is.model)?;
        let [x, y, high] = [0, 1, 2].map(|k| corners[1][k] - corners[0][k]);
        let (short, long) = (x.min(y), x.max(y));
        let fits = [short, long, high].iter().zip(BIN).all(|(x, [least, most])| (least..most).contains(x)) && long < BIN_LONG * short;
        (fits && is.axes[2][2] > UPRIGHT).then_some(Self { is, corners })
    }

    /// Whether the object at `place` is in it.
    fn holds(&self, place: Place) -> bool {
        let to = less(place, self.is.at);
        let [x, y, z] = [0, 1, 2].map(|k| dot(to, self.is.axes[k]));
        let ([low, high], top) = (self.corners, self.corners[1][2] - self.corners[0][2]);
        (low[0]..high[0]).contains(&x) && (low[1]..high[1]).contains(&y) && (-SINKS..(AT_MOST.0 * top).max(AT_MOST.1)).contains(&(z - low[2]))
    }
}

/// The bins near this place.
fn bins(base: usize, place: Place, things: &Sort) -> Vec<Bin> {
    let near = crate::switches::objects(base).into_iter().filter_map(|of| Bin::of(things.address(of)?)).filter(|bin| far(bin.is.at, place) < THROWS);
    near.take(BINS).collect()
}

/// A falling object.
struct Fall {
    of: u32,
    size: [f32; 3],
    /// The player has consumed it, and these are the bins near it: nothing is reported but that it lands in one of them.
    used: Option<Vec<Bin>>,
    /// Not attributed to the player: only its breaking is reported.
    quiet: bool,
    /// The player had it in the hand; and it is not known yet whether it was thrown.
    own: bool,
    mine: bool,
    /// Recent top speed in any direction (m/s). An object that breaks can be stationary for one frame before it
    /// disappears (small.rs).
    fast: f32,
    /// Start of the fall, and time and position in the last frame (s, on the title's clock).
    since: f64,
    seen: f64,
    place: Place,
    /// Downward speed in the last interval (m/s), and the length of that interval (s). None: it has just landed.
    went: Option<[f32; 2]>,
    /// Highest downward speed since then, and the speed that it would have had in the last frame in free fall (m/s).
    top: f32,
    free: f32,
    /// Kind of the object, once determined.
    is: Option<Falling>,
    /// Number of landings, time and level of the last one, and for how long the object has been at rest (s).
    landed: u32,
    last: f64,
    loud: f32,
    lies: f32,
}

impl Fall {
    fn new(at: f64, one: &One, size: [f32; 3], quiet: bool) -> Self {
        Self { of: one.of, size, used: None, quiet, own: false, mine: false, fast: 0.0, since: at, seen: at, place: one.place, went: None, top: 0.0, free: 0.0, is: None, landed: 0, last: -9.0, loud: 1.0, lies: 0.0 }
    }

    /// One frame, with the object at `place`. If it has landed: the impact speed (m/s), and how long before this frame
    /// that was (s).
    fn step(&mut self, at: f64, place: Place) -> Option<(f32, f32)> {
        let took = (at - self.seen) as f32;
        // The title's clock does not advance, for example in a menu.
        if took < 0.004 {
            return None;
        }
        let down = self.place[2] - place[2];
        let is = down / took;
        self.fast = (far(place, self.place).hypot(down) / took).max(self.fast * (-took / FORGETS).exp());
        let lands = self.went.filter(|_| self.top > FELL).and_then(|[fell, before]| {
            // Speed at the last frame, and the speed that it would have now in free fall.
            let then = fell + G * before / 2.0;
            let free = then + G * took / 2.0;
            (is < PART * free - SLOWER).then(|| {
                let after = ((down / then + BOUNCES * took) / (1.0 + BOUNCES)).clamp(0.0, took);
                // Too slow at the last frame already: the landing was one frame ago.
                if then < 0.92 * self.free { (self.top, took) } else { (then + G * after, 0.0) }
            })
        });
        self.went = (lands.is_none_or(|(_, ago)| ago > 0.0)).then_some([is, took]);
        let now = is + G * took / 2.0;
        (self.free, self.top) = if lands.is_some() { (0.0, 0.0) } else { ((self.top + G * took).max(now), self.top.max(now)) };
        self.lies = if is.abs() < RESTS.0 { self.lies + took } else { 0.0 };
        (self.seen, self.place) = (at, place);
        lands
    }

    fn over(&self) -> bool {
        self.landed >= LANDS || self.seen - self.since > LONGEST || self.lies > RESTS.1
    }
}

/// Impact speed from which on the level is highest (m/s), reached by a fall from the height of a hand, and the exponent
/// for lower speeds.
const HARD: f32 = 4.5;
const POWER: f32 = 0.4;
/// Distance from the player up to which the level is highest, and from which on it is 0 (m).
const CLOSE: f32 = 1.5;
const NOTHING: f32 = 5.0;
/// Factor for these distances if the player dropped or threw the object, as the player expects its landing.
const EXPECTED: f32 = 2.0;

/// Level of an impact at this speed and distance (0 to 1). `own`: of an object that the player had.
fn strong(hard: f32, away: f32, own: bool) -> f32 {
    let away = if own { away / EXPECTED } else { away };
    (hard / HARD).clamp(0.0, 1.0).powf(POWER) * ((NOTHING - away) / (NOTHING - CLOSE)).clamp(0.0, 1.0)
}

/// Time for which an action of the player still counts (s), and the distance below which the player has collided with a
/// ped (m).
const LATELY: f64 = 2.5;
const TOUCHES: f32 = 0.9;
/// Interval at which the attached objects are read (s): normally, and while the player acts against a ped.
const EVERY: [f64; 2] = [0.12, 0.03];
/// Maximum number of falling objects.
const MOST: usize = 4;
/// Glass has broken if it disappears at more than this recent top speed (m/s), and the time constant with which that
/// speed decays (s).
const BREAKS: f32 = 2.5;
const FORGETS: f32 = 0.15;
/// What leaves the player's hand faster than this (m/s) within so long (s) is thrown away: what is let go has 1.5 m/s by then.
const THROWN: f32 = 2.2;
const LEAVES_IN: f64 = 0.15;
/// The player's own things count so long after a weapon was in the hand (s). Weapons, and what is thrown as one, belong to small.rs.
const UNARMED: f64 = 1.0;

/// Whether the player's own things count in a frame, and whether an interaction with one runs, so that it is looked at often.
#[derive(Clone, Copy, Default)]
struct Own {
    counts: bool,
    used: bool,
}

/// Largest dimensions of an object that can be flicked at the player, a cigarette (m).
const FLICKED: [f32; 3] = [0.10, 0.02, 0.02];
/// Time after an object was last seen in the hand within which it can hit the player (s): 0.4 s of flight, and the
/// interval between two readings.
const FLIES: f64 = 0.52;
/// Largest distance of a ped from the player if it is not known who caused the damage; and between the attacker and the
/// ped that had the object, whose positions are read in different ways (m).
const FROM_NEAR: f32 = 2.5;
const SAME: f32 = 0.6;
/// Interval between two readings if they are needed for such objects only, and no ped has one (s).
const RARELY: f64 = 0.5;

/// A thin object that a ped near the player has, or had until shortly: the ped, and when it was last seen to have it (s).
#[derive(Clone, Copy)]
struct Thin {
    of: u32,
    who: u32,
    had: f64,
}

struct Falls {
    near: Vec<Near>,
    falls: Vec<Fall>,
    thin: Vec<Thin>,
    /// When the player last had a weapon in the hand (s).
    armed: f64,
    /// Time of the next reading, and time of the player's last action (s).
    due: f64,
    acted: f64,
    /// Number of failed readings. None: one has succeeded and has been reported.
    tries: Option<u32>,
}

impl Falls {
    const NEW: Self = Self { near: Vec::new(), falls: Vec::new(), thin: Vec::new(), armed: -9.0, due: 0.0, acted: -9.0, tries: Some(0) };

    fn rest(&mut self) {
        (self.near, self.falls, self.thin) = (Vec::new(), Vec::new(), Vec::new());
    }

    /// Before [`Falls::lost`]: records which peds have a thin object at the time `at` (s). `size`: the dimensions of an
    /// object, read once for each.
    fn thins(&mut self, at: f64, me: u32, now: &[Near], size: impl Fn(u32) -> Option<[f32; 3]>) {
        for (who, of) in now.iter().filter(|n| n.who != me).flat_map(|n| n.has.iter().map(|of| (n.who, *of))) {
            if let Some(thin) = self.thin.iter_mut().find(|thin| thin.of == of) {
                (thin.who, thin.had) = (who, at);
            } else if !self.near.iter().any(|n| n.has.contains(&of)) && size(of).is_some_and(|size| size.iter().zip(FLICKED).all(|(is, most)| *is <= most)) {
                self.thin.push(Thin { of, who, had: at });
            }
        }
        self.thin.retain(|thin| (0.0..FLIES).contains(&(at - thin.had)));
    }

    /// Whether a thin object has just left the hand of the ped that is at `from`, or, if that is not known, of any ped
    /// close to the player. What the peds have is checked now, whenever it was last read. Each object counts once.
    fn flicked(&mut self, base: usize, at: f64, me: &One, from: Option<Place>) -> bool {
        let (Some(people), Some(things)) = (Sort::new(base, PEOPLE), Sort::new(base, THINGS)) else { return false };
        let near = |who: u32| people.find(who).is_some_and(|is| from.map_or(far(is.place, me.place) < FROM_NEAR, |from| far(is.place, from) < SAME));
        let has = |of: u32| things.find(of).is_some() && things.is_tied(of);
        let Some(n) = self.thin.iter().position(|thin| (0.0..FLIES).contains(&(at - thin.had)) && near(thin.who) && !has(thin.of)) else {
            if crate::haptics::measure::ON && !self.thin.is_empty() {
                let all: Vec<_> = self.thin.iter().map(|thin| (at - thin.had, people.find(thin.who).map(|is| far(is.place, from.unwrap_or(me.place))), has(thin.of))).collect();
                crate::small::tell(format_args!("a blow, although thin objects are near: last in the hand (s ago), ped from the attacker (m), still in the hand: {all:.2?}"));
            }
            return false;
        };
        let thin = self.thin.swap_remove(n);
        let away = things.find(thin.of).map(|one| far(one.place, me.place));
        crate::small::tell(format_args!("a thin object was flicked at the player, last in the hand {:.2} s ago, now {away:.1?} m away", at - thin.had));
        true
    }

    /// Stores the peds near the player and their objects, and returns the objects that a ped has lost since the last
    /// reading, each with the distance between that ped and the player.
    fn lost(&mut self, me: Place, now: Vec<Near>) -> Vec<(u32, f32)> {
        let mut lost = Vec::new();
        for (was, is) in self.near.iter().filter_map(|was| Some((was, now.iter().find(|is| is.who == was.who)?))) {
            lost.extend(was.has.iter().filter(|of| !is.has.contains(of)).map(|of| (*of, far(is.place, me))));
        }
        self.near = now;
        lost
    }

    /// Diagnostic builds: reports the objects that no ped nearby had before.
    fn shows(&self, base: usize, now: &[Near], me: Place, things: Option<&Sort>) {
        static LINES: AtomicU32 = AtomicU32::new(0);
        let had = |of: &u32| self.near.iter().any(|n| n.has.contains(of));
        for (n, of) in now.iter().flat_map(|n| n.has.iter().map(move |of| (n, *of))).filter(|(_, of)| !had(of)) {
            if let Some(one) = things.and_then(|t| t.find(of))
                && LINES.fetch_add(1, Relaxed) < 80
            {
                tracing::info!("falls: one {:.1} m from the player has {:.2?} m, model {:#x}", far(n.place, me), size(one.made).unwrap_or_default(), named(base, one.made).unwrap_or(0));
            }
        }
    }

    /// One frame of all falling objects. `find`: the current state of an object. Returns the events, and how long ago
    /// each of them happened (s).
    fn follow(&mut self, at: f64, me: Place, find: impl Fn(u32) -> Option<One>, rays: &impl Rays) -> Vec<(Does, f32)> {
        let mut told = Vec::new();
        self.falls.retain_mut(|f| {
            if let Some(bins) = f.used.take() {
                // What the title removes as it lands has been there in the last frame.
                let one = find(f.of);
                let (place, was) = (one.map_or(f.place, |one| one.place), (f.since, f.fast));
                let lands = one.and_then(|one| f.step(at, one.place));
                let comes = lands.is_some() || one.is_none() || f.lies > 0.0;
                let bin = bins.iter().position(|bin| bin.holds(place)).filter(|_| comes);
                if crate::haptics::measure::ON && (comes && one.is_some() || bin.is_some()) {
                    crate::small::tell(format_args!("thrown away {:.2} s ago, now at {place:.2?}, {:.1} m/s before, {lands:.2?}: in the bin {bin:?} of {:.2?}", at - was.0, was.1, bins.iter().map(|b| (b.is.at, b.corners)).collect::<Vec<_>>()));
                }
                let binned = bin.is_some() || lands.is_some() && RAISED.contains(&(place[2] - me[2] + MIDDLE));
                if binned {
                    let hard = f.size[0] >= ROUND[0] * f.size[1] && f.size[2] >= ROUND[1] * f.size[1];
                    told.push((Does::Binned(hard), lands.map_or(0.0, |lands| lands.1)));
                }
                // Flicked away: something thin, as a cigarette.
                if f.mine && f.fast > THROWN && f.size.iter().zip(FLICKED).all(|(is, most)| *is <= most) {
                    (f.mine, f.quiet) = (false, true);
                    told.push((Does::Throws((SMALL_THINGS - 1) as u8), (at - f.since) as f32));
                }
                f.mine &= at - f.since < LEAVES_IN;
                f.used = Some(bins);
                return one.is_some() && !binned && !f.over();
            }
            let Some(one) = find(f.of) else {
                if f.is == Some(Falling::Glass) && f.fast > BREAKS {
                    told.extend(crate::flies::breaks(far(f.place, me).hypot(f.place[2] - me[2])).map(|does| (does, 0.0)));
                }
                return false;
            };
            let lands = f.step(at, one.place);
            if f.mine && f.fast > THROWN {
                told.push((Does::Throws((SMALL_THINGS - 1) as u8), (at - f.since) as f32));
            }
            f.mine &= f.fast <= THROWN && at - f.since < LEAVES_IN;
            if f.is.is_none() && (lands.is_some() || f.went.is_some_and(|went| went[0] > 2.0 * FELL)) {
                f.is = rays.what(one.place, f.size);
                if f.is.is_none() {
                    return false;
                }
            }
            if let Some(((hard, ago), what)) = lands.zip(f.is).filter(|_| !f.quiet && at - f.last > APART) {
                let on = match rays.floor(one.place, f.size) {
                    Floor::Is(on) => on,
                    // It has touched a leg or another obstacle in the air.
                    Floor::Nothing => return !f.over(),
                    Floor::Swallows => return false,
                };
                let away = far(one.place, me);
                let loud = strong(hard, away, f.own).min(if f.landed > 0 { WEAKER * f.loud } else { 1.0 });
                (f.landed, f.last, f.loud) = (f.landed + 1, at, loud);
                crate::small::tell(format_args!("it lands: {what:?} on {on:?}, {hard:.1} m/s, {:.2} s after, {away:.1} m from the player, {loud:.2}, {:.0} ms ago", at - f.since, 1000.0 * ago));
                let strong = (15.0 * loud).round() as u8;
                if strong > 0 {
                    told.push((if f.own { Does::Drops(what, on, strong) } else { Does::Falls(what, on, strong) }, ago));
                }
            }
            !f.over()
        });
        told
    }

    /// One frame, at `at` (s, on the title's clock). `own`: None if falling objects are not needed, only the thin ones;
    /// `acts`: whether the player acts against a ped now. Returns the events, and how long ago each of them happened (s).
    fn frame(&mut self, base: usize, at: f64, me: &One, own: Option<Own>, acts: impl FnOnce() -> bool, rays: &impl Rays) -> Vec<(Does, f32)> {
        let (all, own) = (own.is_some(), own.unwrap_or_default());
        // The title's clock restarts with a new game.
        if at >= self.due || at < self.due - 1.0 {
            if all && acts() {
                self.acted = at;
            }
            let lately = (0.0..LATELY).contains(&(at - self.acted));
            self.due = at + EVERY[usize::from(lately || own.used)];
            let also: Vec<u32> = self.near.iter().map(|n| n.who).collect();
            let Some(now) = people(base, me, &also, own.counts) else {
                self.rest();
                if let Some(tries) = &mut self.tries {
                    *tries += 1;
                    if *tries == 100 {
                        tracing::info!("falls: the peds near the player are not read here");
                    }
                }
                return Vec::new();
            };
            if self.tries.take().is_some() {
                tracing::info!("falls: the peds near the player are read");
            }
            let things = Sort::new(base, THINGS);
            if crate::haptics::measure::ON {
                // Not what the player has: that is first in the list.
                self.shows(base, &now[usize::from(own.counts).min(now.len())..], me.place, things.as_ref());
            }
            self.thins(at, me.of, &now, |of| size(things.as_ref()?.find(of)?.made));
            if !all && self.thin.is_empty() {
                self.due = at + RARELY;
            }
            let had: Vec<u32> = self.near.iter().find(|n| n.who == me.of).map_or(Vec::new(), |n| n.has.clone());
            let lost = self.lost(me.place, now);
            if !all {
                self.falls = Vec::new();
                return Vec::new();
            }
            for (of, away) in lost {
                let mine = had.contains(&of);
                let is = things.as_ref().and_then(|t| Some((t.find(of)?, t.is_tied(of))));
                let size = is.and_then(|(one, _)| size(one.made));
                let by_player = lately || away < TOUCHES;
                if crate::haptics::measure::ON {
                    let how = is.map_or("it is gone", |(_, tied)| if tied { "another ped has it" } else { "it falls" });
                    let model = is.map_or(0, |(one, _)| named(base, one.made).unwrap_or(0));
                    crate::small::tell(format_args!("a ped {away:.1} m from the player has lost something: {:.2?} m, model {model:#x}; {how}{}", size.unwrap_or_default(), if by_player { "" } else { ", not by the player" }));
                }
                if let Some((one, false)) = is
                    && let Some(size) = size
                    && self.falls.len() < if by_player { MOST } else { MOST / 2 }
                {
                    let used = things.as_ref().filter(|_| mine && own.used).map(|things| bins(base, one.place, things));
                    self.falls.push(Fall { own: mine, mine, used, ..Fall::new(at, &one, size, !by_player) });
                }
            }
        }
        if self.falls.is_empty() {
            return Vec::new();
        }
        let things = Sort::new(base, THINGS);
        self.follow(at, me.place, |of| things.as_ref()?.find(of), rays)
    }
}

/// Whether the player is hitting, shooting or aiming at a ped now.
fn acts(api: &Api, ped: [u64; 2]) -> bool {
    use crate::fists::{ANY, STRIKES};
    let shoots = || crate::shot::last_round().is_some_and(|round| round.0 < Duration::from_millis(500));
    api.has(STRIKES) && api.ask(STRIKES, &[ped[0], ped[1], ANY, 0])[0] & 0xFF != 0 || crate::title::gun().1 && (shoots() || crate::hits::aims(api))
}

/// Objects without an audible impact: thinner than the first value in two dimensions, for example a cigarette, or of
/// unknown material and thicker than the second value in all three, for example a hat or a bag (m).
const THIN: f32 = 0.02;
const THICK: f32 = 0.115;
/// Length from which on an object counts as heavy (m): in general, and if it is made of metal.
const LONG: [f32; 2] = [0.45, 0.15];

/// Kind of an object by its dimensions and its material (name and ground class). None: its impact is not audible.
fn sort_of([long, wide, thin]: [f32; 3], stuff: Option<(&str, Ground)>) -> Option<Falling> {
    let (name, feels) = stuff.unwrap_or(("", Ground::Wood));
    if wide < THIN || stuff.is_none() && thin > THICK || !matches!(feels, Ground::Stone | Ground::Ice | Ground::Metal | Ground::Wood) {
        return None;
    }
    Some(if name.contains("glass") && !name.contains("fibreglass") {
        Falling::Glass
    } else if long >= LONG[0] || long >= LONG[1] && name.starts_with("metal") {
        Falling::Heavy
    } else {
        Falling::Light
    })
}

/// What is below a falling object.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Floor {
    /// No surface: the object is still in the air.
    Nothing,
    /// Sand or carpet: the impact is not audible.
    Swallows,
    Is(Onto),
}

fn floor_of(feels: Ground, snow: bool) -> Floor {
    Floor::Is(match feels {
        Ground::Sand | Ground::Mud | Ground::Cloth => return Floor::Swallows,
        _ if snow => Onto::Soft,
        Ground::Stone | Ground::Ice | Ground::Metal => Onto::Hard,
        Ground::Wood => Onto::Hollow,
        Ground::Earth | Ground::Gravel | Ground::Grass => Onto::Soft,
    })
}

/// Identifies an object and the surface below it.
trait Rays {
    /// None: an object without haptics.
    fn what(&self, place: Place, size: [f32; 3]) -> Option<Falling>;
    fn floor(&self, place: Place, size: [f32; 3]) -> Floor;
}

/// Uses the title's ray casts, which ignore the player.
struct Down<'a> {
    api: &'a Api,
    base: usize,
    ped: [u64; 2],
    /// Whether there is snow on the ground.
    snow: bool,
}

/// Depth from which on an object lands in the snow (share of the maximum depth, as for the player's feet).
const SNOW: f32 = 0.15;
/// Maximum distance between the centre of an object and the surface it lands on, in addition to half of its length (m).
const UNDER: f32 = 0.25;

impl Rays for Down<'_> {
    fn what(&self, [x, y, z]: Place, size: [f32; 3]) -> Option<Falling> {
        let stuff = crate::cover::thing(self.api, [x, y, z + 0.4], z - 0.05, self.ped).filter(|(high, _)| *high < z + size[0]).and_then(|(_, number)| hit(self.base, number, 0).0);
        let is = sort_of(size, stuff);
        crate::small::tell(format_args!("it falls: {size:.2?} m of {} is {is:?}, {:.1?}", stuff.map_or("?", |s| s.0), [x, y, z]));
        is
    }

    fn floor(&self, [x, y, z]: Place, [long, wide, _]: [f32; 3]) -> Floor {
        let to = z - long / 2.0 - UNDER;
        // The ground, otherwise an object below it. That ray starts below the falling object itself.
        let found = crate::cover::floor(self.api, [x, y, z + 0.3], to, self.ped).or_else(|| crate::cover::thing(self.api, [x, y, z - wide / 2.0 - 0.02], to, self.ped));
        let Some((_, number)) = found else { return Floor::Nothing };
        floor_of(hit(self.base, number, 0).0.map_or(Ground::default(), |known| known.1), self.snow)
    }
}

/// Diagnostic builds: hash of a model's name.
pub(crate) fn named(base: usize, made: usize) -> Option<u64> {
    const MODELS: usize = 0x76D_5C98;
    let which = peek::<u32>(made.wrapping_add(0x5C))? & 0x3F_FFFF;
    let [first, long] = peek::<[usize; 2]>(base + MODELS)?;
    peek::<u64>(peek::<usize>(first.wrapping_add(which as usize * (long & 0xFFFF_FFFF)))?.wrapping_add(0x60))
}

static FALLS: Mutex<Falls> = Mutex::new(Falls::NEW);

/// The title's clock (s) and the player. None: not readable, or the player is in a vehicle.
fn there(base: usize) -> Option<(f64, One)> {
    if base == 0 || crate::title::driving() { None } else { Some((f64::from(clock(base)?) / 1000.0, one(player_ped(base)?, PEOPLE)?)) }
}

/// Called by src/hurt.rs in the frame in which a light blow has hit the player: whether it was a thin object, such as a
/// cigarette, that has just left the hand of the attacker, who is at `from` (None: not known).
pub(crate) fn flicked(from: Option<Place>) -> bool {
    let base = crate::title::base();
    there(base).is_some_and(|(at, me)| FALLS.lock().unwrap_or_else(|e| e.into_inner()).flicked(base, at, &me, from))
}

/// Called by the script once per frame. `all`: falling objects are needed, not only the thin ones that a ped can flick
/// at the player.
pub(crate) fn poll(api: &Api, ped: [u64; 2], all: bool) {
    let mut falls = FALLS.lock().unwrap_or_else(|e| e.into_inner());
    let base = crate::title::base();
    match there(base) {
        Some((at, me)) => {
            let rays = Down { api, base, ped, snow: crate::snow::here().is_some_and(|snow| snow.deep > SNOW) };
            if crate::title::gun().0 != 0 || at < falls.armed {
                falls.armed = at;
            }
            let own = Own { counts: crate::settings::haptics_things() > 0.0 && at - falls.armed > UNARMED, used: crate::items::runs() };
            let told = falls.frame(base, at, &me, all.then_some(own), || acts(api, ped), &rays);
            let breaks = if all { crate::flies::poll(base, at, &me) } else { Vec::new() };
            told.into_iter().chain(breaks.into_iter().map(|does| (does, 0.0))).for_each(|(does, ago)| does_since(does, ago));
        }
        None => falls.rest(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ground::tests::{Title, WHO};
    use Falling::*;
    use Onto::*;

    /// Height of an object at time `t`, released at height `from` with the upward speed `up`, that keeps the share
    /// `keeps` of its speed when it bounces on a floor at height 0; and the time and the speed of each impact.
    fn bounces(from: f32, up: f32, keeps: f32, t: f32) -> (f32, Vec<(f32, f32)>) {
        let (mut then, mut high, mut up, mut downs) = (0.0, from, up, Vec::new());
        loop {
            let hard = (up * up + 2.0 * G * high).sqrt();
            let lands = then + (up + hard) / G;
            if lands > t {
                let on = t - then;
                return (high + up * on - G * on * on / 2.0, downs);
            }
            downs.push((lands, hard));
            (then, high, up) = (lands, 0.0, keeps * hard);
            if up < 0.05 {
                return (0.0, downs);
            }
        }
    }

    /// The landings detected at `fps` frames per second: time (s) and impact speed (m/s). The title's clock has a
    /// resolution of 1 ms.
    fn landings(fps: f32, from: f32, up: f32, keeps: f32) -> (Vec<(f32, f32)>, Fall) {
        let clock = |n: i32| f64::from((1000.0 * n as f32 / fps) as i32) / 1000.0;
        let one = |n: i32| One { of: 1, place: [3000.0, -900.0, 12.0 + bounces(from, up, keeps, n as f32 / fps).0], made: 0 };
        let mut fall = Fall::new(clock(0), &one(0), [0.16, 0.08, 0.01], false);
        let told = (1..).map(|n| (clock(n), one(n).place)).take_while(|(at, _)| *at < 2.0).filter_map(|(at, place)| fall.step(at, place).map(|(hard, ago)| (at as f32 - ago, hard))).collect();
        (told, fall)
    }

    #[test]
    fn the_time_and_the_speed_of_a_landing_are_accurate() {
        for (fps, from, up) in [24.0, 27.0, 41.0, 60.0, 97.0, 144.0].into_iter().flat_map(|fps| [(fps, 1.2, 0.0), (fps, 1.1, 1.5), (fps, 0.8, -2.0), (fps, 1.37, 0.4)]) {
            for keeps in [0.0, 0.15, 0.3, 0.45] {
                let (told, fall) = landings(fps, from, up, keeps);
                let meant = bounces(from, up, keeps, 2.0).1;
                let what = format!("{fps} a second, from {from} m, {up} m/s up, keeps {keeps}: {told:.3?}, meant {meant:.3?}");
                // Detected in the frame of the landing, or in the previous one at high frame rates.
                assert!((-0.008..1.05 / fps).contains(&(told[0].0 - meant[0].0)) && (told[0].1 / meant[0].1 - 1.0).abs() < 0.16, "{what}");
                // A bounce that takes several frames is a further landing; an object at rest does not land.
                let more = 2.0 * keeps * meant[0].1 / G;
                assert!(if more > 5.0 / fps { told.len() > 1 && (told[1].0 - meant[1].0).abs() < 1.6 / fps } else { true }, "{what}");
                assert!(told.len() <= meant.len() && (keeps > 0.0 || told.len() == 1) && fall.lies > RESTS.1, "{what}");
            }
        }
    }

    /// No landing on the way up, or while the clock does not advance.
    #[test]
    fn what_flies_does_not_land() {
        let mut fall = Fall::new(5.0, &One { of: 1, place: [0.0, 0.0, 1.0], made: 0 }, [0.1; 3], false);
        for n in 1..=20 {
            let t = n as f32 / 30.0;
            assert_eq!(fall.step(5.0 + f64::from(t), [t, 0.0, 1.0 + 3.0 * t - G * t * t / 2.0]), None);
        }
        assert_eq!((fall.step(5.0 + 20.0 / 30.0, [9.0, 0.0, 0.0]), fall.over()), (None, false));
        // The tracking time is limited.
        fall.step(5.1 + LONGEST, [0.0; 3]);
        assert!(fall.over());
    }

    #[test]
    fn the_nearer_and_the_harder_the_stronger() {
        assert_eq!([(4.8, 0.0), (4.8, 1.5), (4.8, 5.0), (9.0, 9.0)].map(|(hard, away)| strong(hard, away, false)), [1.0, 1.0, 0.0, 0.0]);
        assert!((0.45..0.55).contains(&strong(4.8, 3.2, false)) && (0.58..0.68).contains(&strong(1.4, 1.0, false)) && strong(0.4, 1.0, false) < 0.42);
        // An object of the player keeps its level up to 3 m.
        assert_eq!([strong(4.8, 3.0, true), strong(4.8, 10.0, true)], [1.0, 0.0]);
    }

    #[test]
    fn a_phone_ticks_a_bottle_clinks_a_gun_knocks_and_a_cigarette_does_nothing() {
        let phone = [0.16, 0.08, 0.01];
        let plastic = Some(("plastic_solid_small", Ground::Wood));
        let all = [
            (phone, plastic, Some(Light)), (phone, None, Some(Light)), ([0.28, 0.08, 0.08], Some(("glass", Ground::Metal)), Some(Glass)), ([0.12, 0.07, 0.07], Some(("metal_canister", Ground::Metal)), Some(Light)),
            ([0.21, 0.14, 0.04], Some(("metal_solid_small", Ground::Metal)), Some(Heavy)), ([0.9, 0.25, 0.06], None, Some(Heavy)), ([1.0, 0.3, 0.2], Some(("fibreglass", Ground::Wood)), Some(Heavy)),
            ([0.09, 0.008, 0.008], None, None), ([0.3, 0.25, 0.15], Some(("cloth", Ground::Cloth)), None), ([0.3, 0.2, 0.01], Some(("paper", Ground::Cloth)), None),
            ([0.3, 0.25, 0.15], None, None), ([0.13, 0.10, 0.10], None, Some(Light)), ([0.3, 0.25, 0.15], Some(("wood", Ground::Wood)), Some(Light)),
        ];
        for (size, stuff, meant) in all {
            assert_eq!(sort_of(size, stuff), meant, "{size:?} {stuff:?}");
        }
        use {Floor::*, Ground::*};
        assert_eq!([Stone, Ice, Metal, Wood, Earth, Gravel, Grass, Sand, Mud, Cloth].map(|g| floor_of(g, false)), [Is(Hard), Is(Hard), Is(Hard), Is(Hollow), Is(Soft), Is(Soft), Is(Soft), Swallows, Swallows, Swallows]);
        assert_eq!([Stone, Sand].map(|g| floor_of(g, true)), [Is(Soft), Swallows]);
    }

    /// Simulated memory of the title with the player, peds, and objects attached to them.
    pub(crate) struct Street {
        pub title: Title,
        knows: usize,
        /// For each entity type: address of the entities, of their attachment components, and of the marks of the slots
        /// in use.
        are: [usize; 2],
        ties: [usize; 2],
        marks: [usize; 2],
    }
    const LONG: usize = 0x180;
    const SO_MANY: usize = 32;

    /// Handle of the `n`th ped or object, with the generation number 5.
    pub(crate) fn number(sort: u32, n: u32) -> u32 {
        n | sort << 17 | 5 << 22
    }

    impl Street {
        pub(crate) fn new() -> Self {
            let mut title = Title::new();
            let components = title.sorts((0x6_0000, 0xABB_EECC), WHO, &[(KNOWS, 0x500)]);
            title.put(components[0] + NEAR, title.base() + LIST);
            let model = title.lump(0x60);
            title.put(model + BOX, [[-0.04f32, -0.08, -0.005, 0.0], [0.04, 0.08, 0.005, 0.0]]);
            let mut all = [[0; 3]; 2];
            for (sort, all) in [PEOPLE, THINGS].into_iter().zip(&mut all) {
                // Three components per entity, the second of which holds the attachments.
                let (pool, are, marks, places, lists, ties) = (title.lump(0x40), title.lump(LONG * SO_MANY), title.lump(4 * SO_MANY), title.lump(6 * SO_MANY), title.lump(0x30), title.lump(LONG * SO_MANY));
                title.at(crate::passing::POOLS + 8 * sort as usize, pool);
                title.put(pool, [are, LONG, 0, 0, 0, marks, 1]);
                let told = title.base() + TOLD + EACH * sort as usize;
                (title.put(told + 0x14, 3u32), title.put(told + 0x20, places), title.put(told + 0x30, lists), title.put(told + WHICH as usize, 1u8), title.put(lists + 0x10, [ties, LONG]));
                for n in 0..SO_MANY {
                    (title.put(marks + 4 * n, 5 << 17 | 1u32), title.put(places + 2 * (3 * n + 1), (SO_MANY - 1 - n) as u16));
                    (title.put(are + LONG * n + 0x20, model), title.put(are + LONG * n + 0x30, sort as u8), title.put(are + LONG * n + NUMBER, number(sort, n as u32)));
                }
                *all = [are, ties, marks];
            }
            let player = title.player;
            (title.put(player + 0x30, 3u8), title.put(player + NUMBER, 0x6_0000 | WHO));
            let street = Self { title, knows: components[0], are: all.map(|a| a[0]), ties: all.map(|a| a[1]), marks: all.map(|a| a[2]) };
            street.stands(player, [0.0, 0.0, 1.0]);
            street
        }

        pub(crate) fn at(&self, sort: u32, n: u32) -> usize {
            self.are[(sort - PEOPLE) as usize] + LONG * n as usize
        }

        /// Sets the position of an entity, relative to (3000, -900, 12).
        pub(crate) fn stands(&self, at: usize, [x, y, z]: Place) {
            let [x, y] = [3000.0 + x, -900.0 + y];
            let [a, b] = [(x / 32.0).round(), (y / 32.0).round()];
            self.title.put(at + 0x70, [x - 32.0 * a, y - 32.0 * b, 12.0 + z, f32::from_bits(u32::from(a as i16 as u16) | u32::from(b as i16 as u16) << 16)]);
        }

        /// Sets the list of the peds near the player.
        fn near(&self, near: &[u32]) {
            self.title.put(self.knows + NEAR + 0x68, near.len() as u32);
            near.iter().enumerate().for_each(|(i, &n)| self.title.put(self.knows + NEAR + 8 + 4 * i, number(PEOPLE, n)));
        }

        /// Sets the attachments of an entity: the ped it is attached to, the first entity attached to it, and the next
        /// one attached to the same ped.
        pub(crate) fn tie(&self, (sort, n): (u32, u32), to: Option<u32>, first: Option<(u32, u32)>, next: Option<(u32, u32)>) {
            let at = self.ties[(sort - PEOPLE) as usize] + LONG * (SO_MANY - 1 - n as usize);
            let place = |of: Option<(u32, u32)>| of.map_or(0, |(sort, n)| self.at(sort, n));
            self.title.put(at + TO, [to.map_or(0, |n| self.at(PEOPLE, n)), place(first), place(next)]);
            self.title.put(at + TIED, u8::from(to.is_some()));
        }

        /// Attaches these objects to a ped.
        fn has(&self, who: u32, things: &[u32]) {
            self.tie((PEOPLE, who), None, things.first().map(|n| (THINGS, *n)), None);
            things.iter().enumerate().for_each(|(i, &n)| self.tie((THINGS, n), Some(who), None, things.get(i + 1).map(|n| (THINGS, *n))));
        }

        fn me(&self) -> One {
            one(player_ped(self.title.base()).unwrap(), PEOPLE).unwrap()
        }

        fn people(&self) -> Option<Vec<(u32, Vec<u32>)>> {
            let all = people(self.title.base(), &self.me(), &[number(PEOPLE, 9)], false)?;
            Some(all.into_iter().map(|n| (n.who & 0x1_FFFF, n.has.iter().map(|of| of & 0x1_FFFF).collect())).collect())
        }
    }

    #[test]
    fn peds_near_the_player_and_their_items() {
        let street = Street::new();
        let base = street.title.base();
        street.near(&[3, 5, 6]);
        street.stands(street.at(PEOPLE, 3), [1.2, 0.0, 1.0]);
        street.stands(street.at(PEOPLE, 5), [0.0, -4.0, 1.0]);
        street.stands(street.at(PEOPLE, 6), [40.0, 0.0, 1.0]);
        // A ped that is not in the title's list any more, but still exists.
        street.stands(street.at(PEOPLE, 9), [2.0, 2.0, 0.2]);
        (street.has(3, &[4, 7, 11]), street.has(9, &[2]));
        assert_eq!(street.people(), Some(vec![(3, vec![4, 7, 11]), (5, vec![]), (9, vec![2])]));
        // A ped carried by another one is not an object, and the entities after it are still found.
        street.tie((THINGS, 7), Some(3), None, Some((PEOPLE, 12)));
        street.tie((PEOPLE, 12), Some(3), None, Some((THINGS, 11)));
        assert_eq!(street.people().unwrap()[0], (3, vec![4, 7, 11]));
        // Reading ends with a circular list, and at an invalid address.
        street.tie((THINGS, 11), Some(3), None, Some((THINGS, 4)));
        assert_eq!(street.people().unwrap()[0].1.len(), EACH_HAS * 3 / 4);
        street.title.put(street.ties[1] + LONG * (SO_MANY - 1 - 4) + TO + 0x10, 0x7FFF_FFFF_0000usize);
        assert_eq!(street.people().unwrap()[0], (3, vec![4]));
        let things = Sort::new(base, THINGS).unwrap();
        assert_eq!([4, 20].map(|n| things.is_tied(number(THINGS, n))), [true, false]);
        assert_eq!((things.find(number(THINGS, 4)).unwrap().of, things.find(number(PEOPLE, 4)), size(things.find(number(THINGS, 4)).unwrap().made).unwrap().map(|x| (100.0 * x).round())), (number(THINGS, 4), None, [16.0, 8.0, 1.0]));
        // The slot has been reused.
        street.title.put(street.marks[1] + 4 * 4, 6 << 17 | 1u32);
        assert_eq!(things.find(number(THINGS, 4)), None);
        // Too many entries, another function table, and no attachment components.
        street.title.put(street.knows + NEAR + 0x68, 25u32);
        assert_eq!(street.people(), None);
        street.near(&[3]);
        street.title.put(street.knows + NEAR, base + LIST + 8);
        assert_eq!(street.people(), None);
        street.title.put(street.knows + NEAR, base + LIST);
        assert!(street.people().is_some());
        street.title.put(base + TOLD + EACH * THINGS as usize + 0x30, 0x7FFF_FFFF_0000usize);
        assert!(street.people().is_none() && Sort::new(0, THINGS).is_none());
    }

    /// Limits the memory reads per call, as the function runs about 30 times per second during a fight, at about 1 µs
    /// per read.
    #[test]
    fn a_crowd_takes_few_reads() {
        let street = Street::new();
        street.near(&[1, 2, 3, 4, 5, 6, 8, 9]);
        for n in 1..10 {
            street.stands(street.at(PEOPLE, n), [1.0, 0.4 * n as f32, 1.0]);
            street.has(n, &[2 * n, 2 * n + 1]);
        }
        let before = crate::cost::CHECKS.load(Relaxed);
        assert_eq!(street.people().unwrap().len(), AT_ONCE);
        let reads = crate::cost::CHECKS.load(Relaxed) - before;
        assert!(reads < 90, "{reads}");
    }

    /// Simulated ray casts: material of the object, and of the surface at a height of 12 m, as indices of the materials
    /// of [`Title`] (0: the ray hits nothing).
    fn game(thing: u32, ground: u32) -> Api {
        static FROM: Mutex<[u32; 3]> = Mutex::new([0; 3]);
        crate::vh::fake::game(Box::new(move |id, cells| match id {
            0x5CE1_AA79_C886_F927 => {
                assert_eq!((cells[0], &cells[5..7]), (cells[2], &[7, 1][..]));
                *FROM.lock().unwrap() = [cells[4] as u32, cells[1] as u32, cells[3] as u32];
                Some([9, 0])
            }
            0xCB8B_C037_6085_ADD5 => {
                let [stops, from, to] = *FROM.lock().unwrap();
                let meets = f32::from_bits(from) >= 12.0 && f32::from_bits(to) <= 12.0;
                let number = if stops & 16 != 0 { thing } else if meets { ground } else { 0 };
                // SAFETY: writes to the same addresses as the title.
                unsafe { ((cells[1] as *mut u32).write(u32::from(number != 0)), (cells[2] as *mut [f32; 4]).write([0.0, 0.0, 12.0, 0.0]), (cells[3] as *mut [u32; 4]).write([0, 0, 0, number])) };
                Some([2, 0])
            }
            _ => Some([0; 2]),
        }))
    }

    /// A ped `away` m from the player has a hat, a phone and a gun, and drops the second object after half a second.
    /// Returns all events with the time since the drop (ms).
    fn falls(acts: bool, api: &Api, snow: bool, away: f32, breaks: bool) -> Vec<(Does, i32)> {
        let street = Street::new();
        let (base, mut falls) = (street.title.base(), Falls::NEW);
        street.near(&[3]);
        street.stands(street.at(PEOPLE, 3), [away, 0.0, 1.0]);
        street.has(3, &[4, 7, 11]);
        let mut told = Vec::new();
        for n in 0..60 {
            let (t, ms) = (n as f32 / 27.0 - 0.5, 1000 * n / 27);
            if t > 0.0 {
                (street.has(3, &[4, 11]), street.tie((THINGS, 7), None, None, None));
            }
            let (high, downs) = bounces(1.2, 0.0, 0.3, t.max(0.0));
            street.stands(street.at(THINGS, 7), [away, 0.3, high]);
            if breaks && !downs.is_empty() {
                street.title.put(street.marks[1] + 4 * 7, 6 << 17 | 1u32);
            }
            let rays = Down { api, base, ped: [7, 1], snow };
            told.extend(falls.frame(base, 100.0 + f64::from(ms) / 1000.0, &street.me(), Some(Own::default()), || acts, &rays).into_iter().map(|(does, ago)| (does, (1000.0 * (t - ago)) as i32)));
        }
        assert!(falls.falls.is_empty() && falls.near[0].has.len() == 2);
        told
    }

    /// The first impact is reported in the frame of the landing, about 495 ms after the drop, and each further one is
    /// weaker.
    #[test]
    fn a_phone_knocked_out_of_a_hand_is_felt_on_landing() {
        let told = falls(true, &game(0, 1), false, 1.2, false);
        let &[(Does::Falls(Light, Hard, 15), first), (Does::Falls(Light, Hard, less), then), ref more @ ..] = &told[..] else { panic!("{told:?}") };
        assert!((490..540).contains(&first) && (250..360).contains(&(then - first)) && (6..10).contains(&less) && more.len() < 2, "{told:?}");
        assert!(more.iter().all(|m| matches!(m.0, Does::Falls(Light, Hard, much) if much < less)), "{told:?}");
        // At a greater distance, on grass and in snow; an object of metal; and out of range.
        for (thing, ground, snow) in [(0, 2, false), (0, 1, true)] {
            assert!(matches!(falls(true, &game(thing, ground), snow, 3.0, false)[..], [(Does::Falls(Light, Soft, 8..=9), _), ..]));
        }
        assert!(matches!(falls(true, &game(3, 1), false, 1.2, false)[..], [(Does::Falls(Heavy, Hard, 15), _), ..]));
        assert_eq!(falls(true, &game(0, 1), false, 5.6, false), []);
    }

    #[test]
    fn items_dropped_by_others_do_not_count() {
        assert_eq!(falls(false, &game(0, 1), false, 1.2, false), []);
        assert!(!falls(false, &game(0, 1), false, 0.7, false).is_empty(), "the player ran into that person");
        // The object disappears on impact or is put away: this is an event for glass only.
        assert_eq!(falls(true, &game(0, 1), false, 1.2, true), []);
    }

    /// A fixed kind of object, and a surface that is found below this height (m).
    struct Room(Falling, Floor, f32);
    impl Rays for Room {
        fn what(&self, _: Place, _: [f32; 3]) -> Option<Falling> {
            Some(self.0)
        }
        fn floor(&self, [_, _, z]: Place, _: [f32; 3]) -> Floor {
            if z < self.2 { self.1 } else { Floor::Nothing }
        }
    }

    /// Contact with a leg at a height of half a metre is not a landing, and does not reduce the level of the next one.
    #[test]
    fn what_it_meets_in_the_air_is_no_landing() {
        let leg = (2.0 * 0.7 / G).sqrt();
        let high = |t: f32| if t < leg { 1.2 - G * t * t / 2.0 } else { bounces(0.5, 0.0, 0.0, t - leg).0 };
        let all = |floor| {
            let mut falls = Falls::NEW;
            falls.falls.push(Fall::new(0.0, &One { of: 7, place: [1.0, 0.0, 1.2], made: 0 }, [0.16, 0.08, 0.01], false));
            let told: Vec<_> = (1..90).flat_map(|n| falls.follow(f64::from(n) / 60.0, [0.0; 3], |_| Some(One { of: 7, place: [1.0, 0.0, high(n as f32 / 60.0)], made: 0 }), &Room(Light, floor, 0.3)).into_iter().map(move |t| (n, t.0))).collect();
            assert!(falls.falls.is_empty());
            told
        };
        // A fall from half a metre ends at 3.1 m/s.
        assert!(matches!(all(Floor::Is(Hollow))[..], [(42..=43, Does::Falls(Light, Hollow, 13))]), "{:?}", all(Floor::Is(Hollow)));
        assert_eq!(all(Floor::Swallows), []);
    }

    /// A ped `away` m from the player has a cigarette and a phone, and flicks the cigarette away after a second. Returns the
    /// state `after` (s) that; `gone`: the object no longer exists; `all`: falling objects are read as well.
    fn smoker(away: f32, after: f64, gone: bool, all: bool) -> (Street, Falls) {
        let mut street = Street::new();
        let (base, api, mut falls) = (street.title.base(), game(0, 1), Falls::NEW);
        let model = street.title.lump(0x60);
        street.title.put(model + BOX, [[-0.035f32, -0.005, -0.005, 0.0], [0.035, 0.005, 0.005, 0.0]]);
        street.title.put(street.at(THINGS, 4) + FROM, model);
        street.near(&[3, 5]);
        (street.stands(street.at(PEOPLE, 3), [away, 0.0, 1.0]), street.stands(street.at(PEOPLE, 5), [-1.0, 0.0, 1.0]));
        (street.has(3, &[4, 7]), street.has(5, &[11]));
        let rays = Down { api: &api, base, ped: [7, 1], snow: false };
        let flicks = || {
            (street.has(3, &[7]), street.tie((THINGS, 4), None, None, None));
            if gone {
                street.title.put(street.marks[1] + 4 * 4, 6 << 17 | 1u32);
            }
        };
        for ms in (0..1000 + (1000.0 * after) as i32).step_by(33) {
            if ms >= 1000 {
                flicks();
            }
            falls.frame(base, 50.0 + f64::from(ms) / 1000.0, &street.me(), all.then(Own::default), || false, &rays);
        }
        // Without a further reading, if this is the frame of the hit.
        flicks();
        (street, falls)
    }

    /// The object is missed in the hand of the attacker in the frame of the hit, whenever it was last read, and once.
    #[test]
    fn a_cigarette_that_has_just_left_the_hand_is_what_hit_the_player() {
        let at = |x: f32| Some([3000.0 + x, -900.0, 13.0]);
        for all in [false, true] {
            for after in [0.0, 0.034, 0.07, 0.13, 0.25, 0.39] {
                for gone in [false, true] {
                    let (street, mut falls) = smoker(1.1, after, gone, all);
                    let mut hit = |from| falls.flicked(street.title.base(), 51.0 + after, &street.me(), from);
                    assert!(!hit(at(-1.0)), "{after}: another ped has hit the player");
                    assert_eq!([hit(at(1.1)), hit(at(1.1))], [true, false], "{after} s, gone {gone}, all {all}");
                }
            }
            // Too long ago: the ped has dropped it before its blow.
            let (street, mut falls) = smoker(1.1, 0.66, false, all);
            assert!(!falls.flicked(street.title.base(), 51.66, &street.me(), at(1.1)));
            // Without a known attacker, a ped close to the player.
            for (away, is) in [(2.4, true), (3.4, false)] {
                let (street, mut falls) = smoker(away, 0.1, false, all);
                assert_eq!(falls.flicked(street.title.base(), 51.1, &street.me(), None), is, "{away} m");
            }
        }
        // Still in the hand; and an object that is not thin.
        let (street, mut falls) = smoker(1.1, 0.0, false, false);
        street.has(3, &[4, 7]);
        assert!(!falls.flicked(street.title.base(), 51.0, &street.me(), at(1.1)));
        (street.has(3, &[]), street.tie((THINGS, 7), None, None, None), street.has(5, &[4]));
        assert!(!falls.flicked(street.title.base(), 51.0, &street.me(), at(1.1)), "the phone has fallen, and another ped has the cigarette");
        assert!(!falls.flicked(0, 51.0, &street.me(), at(1.1)));
    }

    /// If only thin objects are needed, the peds are read twice a second until one of them has such an object.
    #[test]
    fn the_readings_for_thin_objects_alone_are_rare() {
        let reads = |things: &[u32], all: bool| {
            let (street, mut falls) = smoker(1.1, 0.0, false, all);
            street.has(3, things);
            let (base, rays) = (street.title.base(), Room(Light, Floor::Nothing, 0.0));
            let mut times = 0;
            for ms in (2000..5000).step_by(25) {
                let due = falls.due;
                falls.frame(base, 50.0 + f64::from(ms) / 1000.0, &street.me(), all.then(Own::default), || false, &rays);
                times += u32::from(falls.due != due);
            }
            times
        };
        assert_eq!([reads(&[7], false), reads(&[4, 7], false), reads(&[7], true)], [6, 24, 24]);
    }

    /// Breaking glass is always reported, its landing only if attributed to the player.
    #[test]
    fn a_bottle_that_is_gone_as_it_lands_has_broken() {
        let one = |high: f32| One { of: 7, place: [1.0, 0.0, high], made: 0 };
        let all = |quiet, what| {
            let mut falls = Falls::NEW;
            falls.falls.push(Fall::new(0.0, &one(1.2), [0.28, 0.08, 0.08], quiet));
            let mut told = Vec::new();
            for n in 1..60 {
                let t = n as f32 / 60.0;
                told.extend(falls.follow(f64::from(t), [0.0; 3], |_| (t < 0.53).then(|| one(bounces(1.2, 0.0, 0.0, t).0)), &Room(what, Floor::Is(Hard), 9.0)).into_iter().map(|t| t.0));
            }
            told
        };
        assert_eq!(all(false, Glass), [Does::Falls(Glass, Hard, 15), Does::Breaks(30)]);
        assert_eq!((all(true, Glass), all(true, Light)), (vec![Does::Breaks(30)], vec![]));
    }

    /// The player lets go of a can, or throws it away at this speed (m/s): what is told, with the time since then (ms). It is one of 20 things
    /// that the player has. `counts`: no weapon was in the hand lately.
    fn lets_go(fast: f32, counts: bool) -> Vec<(Does, i32)> {
        throws(fast, Own { counts, used: false }, None, [0.08, 0.16, 0.01], false)
    }

    /// The same for an object with these dimensions, with something else that stands near the player: its distance, and its width and height
    /// (m). `gone`: the title removes the object as it lands.
    fn throws(fast: f32, own: Own, near: Option<(f32, [f32; 2])>, size: Place, gone: bool) -> Vec<(Does, i32)> {
        throws_onto(0.0, fast, own, near, size, gone)
    }

    /// The same. What it lands on belongs to the building, and is `on` m high.
    fn throws_onto(on: f32, fast: f32, own: Own, near: Option<(f32, [f32; 2])>, size: Place, gone: bool) -> Vec<(Does, i32)> {
        let api = game(0, 1);
        let mut street = Street::new();
        let base = street.title.base();
        let components = street.title.sorts((0x6_0000, 0xABB_EECC), WHO, &[(KNOWS, 0x500), (crate::switches::KNOWS, 0x200)]);
        street.knows = components[0];
        street.title.put(components[0] + NEAR, base + LIST);
        street.title.put(components[1] + crate::switches::LIST.0, base + crate::switches::LIST.1);
        street.title.put(components[1] + crate::switches::LIST.0 + 8, number(THINGS, 25));
        street.title.put(components[1] + crate::switches::LIST.0 + 8 + 4 * 24, u32::from(near.is_some()));
        let upright = [[1.0f32, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
        if let Some((far, [wide, high])) = near {
            let model = street.title.lump(0x60);
            street.title.put(model + BOX, [[-wide / 2.0, -wide / 2.0, 0.0, 0.0], [wide / 2.0, wide / 2.0, high, 0.0]]);
            street.title.put(street.at(THINGS, 25) + 0x20, model);
            street.title.put(street.at(THINGS, 25) + 0x40, upright);
            street.stands(street.at(THINGS, 25), [far, 0.2, 0.0]);
        }
        let model = street.title.lump(0x60);
        street.title.put(model + BOX, [size.map(|x| -x / 2.0), size.map(|x| x / 2.0)].map(|c| [c[0], c[1], c[2], 0.0]));
        street.title.put(street.at(THINGS, 19) + 0x20, model);
        let mut falls = Falls::NEW;
        street.near(&[]);
        let all: Vec<u32> = (0..20).collect();
        street.has(WHO, &all);
        let mut told = Vec::new();
        for n in 0..60 {
            let (t, ms) = (n as f32 / 27.0 - 0.5, 1000 * n / 27);
            if t > 0.0 {
                (street.has(WHO, &all[..19]), street.tie((THINGS, 19), None, None, None));
            }
            // It lies where it has landed.
            let (high, lands) = bounces(1.1 - on, 0.0, 0.3, t.max(0.0));
            street.stands(street.at(THINGS, 19), [0.4 + fast * t.clamp(0.0, 0.474), 0.2, on + high]);
            if gone && !lands.is_empty() {
                street.title.put(street.marks[1] + 4 * 19, 6 << 17 | 1u32);
            }
            let rays = Down { api: &api, base, ped: [7, 1], snow: false };
            told.extend(falls.frame(base, 100.0 + f64::from(ms) / 1000.0, &street.me(), Some(own), || !own.used, &rays).into_iter().map(|(does, ago)| (does, (1000.0 * (t - ago)) as i32)));
        }
        told
    }

    #[test]
    fn what_the_player_lets_go_lands_and_what_is_thrown_leaves_the_hand() {
        let told = lets_go(0.0, true);
        assert!(matches!(told[..], [(Does::Drops(Light, Hard, 15), first), (Does::Drops(Light, Hard, _), _), ..] if (460..520).contains(&first)), "{told:?}");
        let told = lets_go(3.5, true);
        assert!(matches!(told[..], [(Does::Throws(31), at), (Does::Drops(Light, Hard, 15), first), ..] if (-10..80).contains(&at) && (460..520).contains(&first)), "{told:?}");
        // With a weapon in the hand it is not looked at.
        assert_eq!(lets_go(3.5, false), []);
    }

    /// What has been eaten or drunk: nothing as it is thrown away, unless it lands in a bin.
    #[test]
    fn what_has_been_consumed_is_felt_only_in_a_bin() {
        const USED: Own = Own { counts: true, used: true };
        const CAN: Place = [0.08, 0.14, 0.08];
        let is = |near: Option<(f32, [f32; 2])>, gone: bool| throws(3.4, USED, near, CAN, gone);
        // It lands 2.0 m away.
        for (near, gone) in [((2.0, [0.4, 0.6]), false), ((2.1, [0.35, 0.9]), false), ((2.0, [0.4, 0.6]), true)] {
            let told = is(Some(near), gone);
            assert!(matches!(told[..], [(Does::Binned(true), at)] if (450..530).contains(&at)), "{near:?}, gone {gone}: {told:?}");
        }
        // Beside it, into something as large as a room or as small as a cup, and without a bin.
        for near in [Some((2.6, [0.4, 0.6])), Some((2.0, [1.6, 0.8])), Some((2.0, [0.1, 0.12])), None] {
            assert_eq!(is(near, false), [], "{near:?}");
            assert_eq!(is(near, true), [], "{near:?}");
        }
        assert_eq!(throws(0.0, USED, None, CAN, false), []);
        // A bin that belongs to the building. A step and the floor are too low for one.
        let onto = |on: f32, size: Place| throws_onto(on, 3.4, USED, None, size, false);
        for (size, hard) in [(CAN, true), ([0.09, 0.25, 0.09], true), ([0.20, 0.06, 0.11], false), ([0.18, 0.06, 0.01], false), ([0.08, 0.09, 0.08], false)] {
            let told = onto(0.45, size);
            assert!(matches!(told[..], [(Does::Binned(is), at)] if is == hard && (330..430).contains(&at)), "{size:?}: {told:?}");
        }
        assert_eq!((onto(0.1, CAN), onto(0.0, CAN)), (vec![], vec![]));
        // A cigarette leaves the fingers.
        assert!(matches!(throws(3.4, USED, None, [0.01, 0.08, 0.01], false)[..], [(Does::Throws(31), _)]));
    }

    #[test]
    fn objects_that_are_no_longer_held_are_reported_with_their_distance() {
        let near = |who, has: &[u32]| Near { who, place: [1.0, 0.0, 0.0], has: has.to_vec() };
        let mut falls = Falls::NEW;
        assert_eq!(falls.lost([0.0; 3], vec![near(1, &[4, 5, 6]), near(2, &[8])]), []);
        assert_eq!(falls.lost([0.0; 3], vec![near(2, &[8]), near(1, &[5])]), [(4, 1.0), (6, 1.0)]);
        // A ped that disappears together with its objects does not drop them.
        assert_eq!(falls.lost([0.0; 3], vec![near(1, &[5])]), []);
        assert_eq!(falls.lost([0.0; 3], vec![near(1, &[]), near(2, &[])]), [(5, 1.0)]);
    }
}
