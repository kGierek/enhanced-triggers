//! Haptic events for doors of buildings: hinged and sliding doors, gates, shutters and garage doors that the player
//! moves, or that open as the player approaches. The state is read once per script frame; haptics/fittings.rs renders
//! each event as one short contact: the latch when a door opens, the lock when it closes, an impact when it reaches the
//! end of its travel, a kick that breaks a locked door open. There is no output while a door is moving.
//!
//! All data is read from the title's memory (build 1.0.2.1). The natives for doors are not called: they register the
//! door they are called for, or fail for a door that is not registered. The title keeps all loaded doors in one pool.
//! Its per-ped lists of nearby doors are not used, because they are only filled while a task of that ped requests it.
//! Each door has a record with its open ratio: 0 closed, 1 or -1 fully open to either side.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use crate::ground::{both, clock, player_ped};
use crate::haptics::fittings::{self, Does, Leaf, STEPS, Side, Stop, does_at, now};
use crate::loader::peek;
use crate::vh::Api;

/// Address of the pointer to the pool of all loaded doors, and the largest number of elements that is accepted. The
/// pool starts with the address of its first element, the element size and the number of elements (32 bits each).
/// `MARKS`: indices, in fields of 8 bytes, of the address of the marks (one per element) and of the bits that are set
/// in the mark of an element in use.
const POOL: usize = 0x99A_ADF0;
const MOST: usize = 4096;
const MARKS: (usize, usize) = (5, 6);

/// Pool element: size; address of its function table; offsets of the object (the low four bits are flags), of the
/// record, and of the travel limits to either side. The limits are 16-bit floats: an angle (rad) or a fraction of the
/// door's width.
const LONG: usize = 0xC0;
const FUNCTIONS: usize = 0x652_8800;
const OBJECT: usize = 0x08;
const RECORD: usize = 0x40;
const LIMITS: [usize; 2] = [0x7A, 0x7C];
/// Offsets in the record: type of movement; index of the object in the title's object pool (low 17 bits); flags; open
/// ratio.
const MOVES: usize = 0x20;
const ITS_OBJECT: usize = 0x2C;
const FLAGS: usize = 0x34;
const RATIO: usize = 0xE4;
/// Types of movement: on hinges (1: with a second leaf), sideways, upwards, tilting (garage door).
const HINGED: [u16; 2] = [1, 2];
const SLIDES: u16 = 3;
const RISES: u16 = 4;
const TILTS: u16 = 5;
/// The door is locked.
const LOCKED: u32 = 1;
/// The door is off its hinges if the first flag is set and the second one is not.
const BROKEN: [u32; 2] = [0x8_0000, 0x20_0000];

/// Entity types of the title.
pub(crate) const PERSON: u32 = 3;
pub(crate) const THING: u32 = 4;
/// Offset of the bounding box in a model (lowest, then highest corner). An object with moving parts has the flag
/// `HAS_PARTS` and a physics instance; from there the offsets in `SHAPE` lead to the collision shape, whose box begins
/// with the highest corner.
const BOX: usize = 0x30;
const HAS_PARTS: (usize, u8) = (0xB0, 0x10);
const PHYSICS: usize = 0x38;
const SHAPE: [usize; 3] = [0x1A8, 0x10, 0x20];
const SHAPE_BOX: usize = 0x20;

type Place = [f32; 3];

pub(crate) fn less(a: Place, b: Place) -> Place {
    std::array::from_fn(|i| a[i] - b[i])
}
pub(crate) fn dot(a: Place, b: Place) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// Reads `many` consecutive elements. A read takes about 1 us regardless of its size, so the elements are read in
/// blocks of 32 and of 8, and only the remainder one by one. The memory after the last element is never read, as it may
/// not be accessible.
fn list<T: Copy>(first: usize, many: usize) -> Option<Vec<T>> {
    let mut all = Vec::with_capacity(many);
    while all.len() < many {
        let at = first.wrapping_add(all.len() * size_of::<T>());
        match many - all.len() {
            32.. => all.extend(peek::<[T; 32]>(at)?),
            8.. => all.extend(peek::<[T; 8]>(at)?),
            _ => all.push(peek::<T>(at)?),
        }
    }
    Some(all)
}

/// Converts a 16-bit float. Infinity is returned as NaN.
pub(crate) fn half(bits: u16) -> f32 {
    let rest = f32::from(bits & 0x3FF) / 1024.0;
    let size = match i32::from(bits >> 10 & 0x1F) {
        0 => rest * 2f32.powi(-14),
        31 => f32::NAN,
        by => (1.0 + rest) * 2f32.powi(by - 15),
    };
    if bits >> 15 != 0 { -size } else { size }
}

/// Position and orientation of an entity: axes (right, forward, up) and origin (m).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Placed {
    pub number: u32,
    pub model: usize,
    pub axes: [Place; 3],
    pub at: Place,
}

/// None if this is not an entity of the given type.
pub(crate) fn placed(entity: usize, sort: u32) -> Option<Placed> {
    let is = peek::<[u32; 32]>(entity.wrapping_add(0x20))?;
    let at = |i: usize| [0, 1, 2].map(|k| f32::from_bits(is[i + k]));
    // Positions are stored relative to squares of 32 m; the last field holds the indices of the square.
    let square = |shift: u32| 32.0 * f32::from((is[23] >> shift) as u16 as i16);
    let (axes, place) = ([8, 12, 16].map(at), at(20));
    let place = [place[0] + square(0), place[1] + square(16), place[2]];
    let known = is[4] & 0xFF == sort && axes.iter().all(|a| (0.8..1.2).contains(&dot(*a, *a))) && place.iter().all(|p| p.abs() < 50_000.0);
    known.then_some(Placed { number: is[31], model: both(is[0], is[1]), axes, at: place })
}

/// Bounding box of a door along its own axes, determined as in the title: from the collision shape of an object with
/// moving parts, otherwise from the model.
pub(crate) fn corners(object: usize, model: usize) -> Option<[Place; 2]> {
    let shape = || {
        peek::<u8>(object.wrapping_add(HAS_PARTS.0)).filter(|flags| flags & HAS_PARTS.1 != 0)?;
        let physics = peek::<usize>(object.wrapping_add(PHYSICS))?;
        let shape = SHAPE.iter().try_fold(physics, |at, field| peek::<usize>(at.wrapping_add(*field)))?;
        peek::<[[f32; 4]; 2]>(shape.wrapping_add(SHAPE_BOX)).map(|[high, low]| [low, high])
    };
    let fits = |of: &[[f32; 4]; 2]| (0..3).all(|i| (0.001..30.0).contains(&(of[1][i] - of[0][i])));
    let of = shape().filter(fits).or_else(|| peek::<[[f32; 4]; 2]>(model.wrapping_add(BOX)).filter(fits))?;
    Some(of.map(|c| [c[0], c[1], c[2]]))
}

/// A door near the player: its bounding box in the closed state, and the travel of its edge for a ratio of -1 and of 1
/// (m).
#[derive(Clone, Copy, Debug)]
struct Door {
    is: Placed,
    corners: [Place; 2],
    record: usize,
    moves: u16,
    leaf: Leaf,
    travel: [f32; 2],
}

/// A leaf is classified as heavy if it slides further than the first value (m), if it is hinged and wider than the
/// second value (m), or if it is higher than `TALL` (m).
const GATE: [f32; 2] = [2.6, 1.7];
const TALL: f32 = 3.2;

impl Door {
    /// `door`: address of the pool element; `object`: address of its object. None if the type of movement is unknown,
    /// or if the record belongs to another object.
    fn new(door: usize, object: usize) -> Option<Self> {
        let is = placed(object, THING)?;
        let corners = corners(object, is.model)?;
        let record = peek::<usize>(door.wrapping_add(RECORD))?;
        let moves = peek::<u16>(record.wrapping_add(MOVES))?;
        if peek::<u32>(record.wrapping_add(ITS_OBJECT))? & 0x1_FFFF != is.number & 0x1_FFFF {
            return None;
        }
        let [wide, high] = [0, 2].map(|i| corners[1][i] - corners[0][i]);
        let travel = LIMITS.map(|at| {
            let limit = peek::<u16>(door.wrapping_add(at)).map_or(f32::NAN, half);
            let far = match moves {
                SLIDES => wide * part(limit, 1.0),
                RISES => high * part(limit, 1.0),
                TILTS => high * part(limit, std::f32::consts::FRAC_PI_2),
                _ => wide * part(limit, std::f32::consts::FRAC_PI_2),
            };
            far.clamp(0.2, 8.0)
        });
        let leaf = match moves {
            // To a side without a limit, the travel equals the whole width.
            SLIDES if high <= TALL && travel[0].min(travel[1]) <= GATE[0] => Leaf::Sliding,
            m if HINGED.contains(&m) && high <= TALL && wide <= GATE[1] => Leaf::Hinged,
            m if [SLIDES, RISES, TILTS].contains(&m) || HINGED.contains(&m) => Leaf::Heavy,
            _ => return None,
        };
        Some(Self { is, corners, record, moves, leaf, travel })
    }

    /// Open ratio and flags. None if the record no longer belongs to this door.
    fn ratio(&self) -> Option<(f32, u32)> {
        let is = peek::<[u32; (RATIO - MOVES) / 4 + 1]>(self.record.wrapping_add(MOVES))?;
        let of = |at: usize| is[(at - MOVES) / 4];
        let known = of(MOVES) as u16 == self.moves && of(ITS_OBJECT) & 0x1_FFFF == self.is.number & 0x1_FFFF;
        Some((half(of(RATIO) as u16), of(FLAGS))).filter(|(ratio, _)| known && ratio.abs() <= 1.5)
    }

    /// Distance from a point to the bounding box of the closed door (m).
    fn off(&self, from: Place) -> f32 {
        let from = less(from, self.is.at);
        let out = |i: usize| {
            let at = dot(from, self.is.axes[i]);
            at - at.clamp(self.corners[0][i], self.corners[1][i])
        };
        [0, 1, 2].map(|i| out(i) * out(i)).iter().sum::<f32>().sqrt()
    }

    /// Position of the contacts: the lock side of a hinged leaf whose origin is at its hinges, otherwise the centre of
    /// the door.
    fn contact(&self) -> Place {
        let [low, high] = self.corners;
        let mut at: Place = std::array::from_fn(|i| (low[i] + high[i]) / 2.0);
        let ends = [low[0].abs(), high[0].abs()];
        if HINGED.contains(&self.moves) && ends[0].min(ends[1]) < 0.3 * ends[0].max(ends[1]) {
            at[0] = if ends[0] > ends[1] { low[0] } else { high[0] };
        }
        std::array::from_fn(|k| self.is.at[k] + (0..3).map(|i| self.is.axes[i][k] * at[i]).sum::<f32>())
    }

    /// The hand of `player` that is closer to the contact position; both if that position is nearly straight ahead.
    fn side(&self, player: &Placed) -> Side {
        let to = less(self.contact(), player.at);
        let [right, ahead] = [0, 1].map(|i| dot(to, player.axes[i]));
        let across = right / right.hypot(ahead).max(0.1);
        Side::of(across < -ASIDE, across > ASIDE)
    }
}

/// The travel limit if one is set, otherwise the title's default (`or`).
fn part(limit: f32, or: f32) -> f32 {
    if (0.001..10.0).contains(&limit) { limit } else { or }
}
/// Lateral offset (sine of the angle to the forward axis) from which on only the hand on that side is used.
const ASIDE: f32 = 0.30;

/// An event of a leaf: type, speed of the edge (m/s), and frame number of the title's mixer.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Event {
    does: Stop,
    fast: f32,
    at: u64,
}

/// Tracks the open ratio of a leaf and detects its events.
#[derive(Clone, Copy, Debug)]
struct Motion {
    /// Previous frame: the title's time (s) and the ratio; and its frame number in the mixer.
    was: Option<(f64, f32)>,
    frame: u64,
    /// Speed of the edge in the last three intervals, newest first (m/s; negative while closing).
    fast: [f32; 3],
    /// Largest ratio since the leaf was last closed; whether the latch is released; time of the last closing (s).
    most: f32,
    open: bool,
    shut: f64,
    /// Pending closing event, and the sign of the ratio before it: the leaf has met its frame, but may still swing
    /// through.
    falls: Option<(Event, f32)>,
    /// Ratio at which the last stop was reported. None once the leaf has moved back from there.
    ended: Option<f32>,
}

/// Thresholds of the ratio: closed below `SHUT` (the value used by the title's IS_DOOR_CLOSED), latch released from
/// `OPEN` on, fully open from `FULL` on. If a leaf has not opened further than `RATTLES`, it only rattles in its frame,
/// and its closing is not reported.
const SHUT: f32 = 0.005;
const OPEN: f32 = 0.010;
const FULL: f32 = 0.985;
const RATTLES: f32 = 0.05;
/// The contact occurs between two frames and the leaf rebounds, so the limit may not be reached in any frame. A sudden
/// stop below the first or above the second ratio therefore counts as the contact with the frame or the stop.
const CLOSE: [f32; 2] = [0.04, 0.93];
/// Sudden stop: minimum speed before it (m/s), and maximum fraction of that speed that remains afterwards.
const STOPS: (f32, f32) = (0.30, 0.20);
/// A leaf that is only decelerating retains more than this fraction of its speed from one frame to the next.
const PARTLY: f32 = 0.80;
/// A sudden stop of a hinged leaf at any other position is a contact with an obstacle: minimum ratio and minimum speed
/// (m/s).
const OBSTACLE: (f32, f32) = (0.30, 1.2);
/// A leaf whose ratio changes by less than this per frame is at rest.
const STILL: f32 = 0.002;
/// Change of the ratio by which a leaf has to move back before its next stop is reported.
const BACK: f32 = 0.10;
/// Minimum time in the closed state before the latch is reported again (s), and longest interval between two frames for
/// which a speed is calculated (s).
const SETTLED: f64 = 0.25;
const GAP: f64 = 0.5;
/// Minimum speed of a contact (m/s): a hinged leaf that closes, a hinged leaf at the end of its travel, any contact of
/// another leaf.
const LEAST: [f32; 3] = [0.02, 0.60, 0.10];

impl Motion {
    fn new(at: f64, ratio: f32) -> Self {
        let open = ratio.abs() >= OPEN;
        Self { was: Some((at, ratio)), frame: 0, fast: [0.0; 3], most: ratio.abs(), open, shut: f64::MIN, falls: None, ended: (ratio.abs() >= FULL).then_some(1.0) }
    }

    /// Processes the next frame. `at`: the title's time (s); `frame`: frame number in the mixer; `metres`: travel of
    /// the edge for a ratio of 1.
    fn step(&mut self, at: f64, frame: u64, ratio: f32, metres: f32, hinged: bool) -> Option<Event> {
        let Some((then, was)) = self.was.filter(|w| (0.0..GAP).contains(&(at - w.0))) else {
            *self = Self { frame, ..Self::new(at, ratio) };
            return None;
        };
        let took = (at - then) as f32;
        if took <= 0.0 {
            // The title's clock has not advanced since the last call.
            return None;
        }
        self.was = Some((at, ratio));
        let before = std::mem::replace(&mut self.frame, frame);
        let (is, through) = (ratio.abs(), ratio * was < 0.0);
        let moved = |by: f32| by * metres / took;
        self.fast = if through { [moved(is + was.abs()), 0.0, 0.0] } else { [moved(is - was.abs()), self.fast[0], self.fast[1]] };
        // `to`: 1 for opening, -1 for closing. Returns the speed before a contact and the frame of the contact. If the
        // last interval was much slower than the one before, the contact occurred within it and only part of it was
        // covered at full speed; in this case the speed of the interval before is used.
        let met = |to: f32| {
            let [now, last, first] = self.fast.map(|fast| fast * to);
            if last < PARTLY * first { (first, before) } else { (last.max(now).max(0.0), frame) }
        };
        let stops = |to: f32, least: f32| met(to).0 >= least && self.fast[0] * to <= STOPS.1 * met(to).0;
        self.most = self.most.max(is);
        if let Some((event, side)) = self.falls {
            if ratio * side <= -SHUT {
                self.falls = None;
            } else if is >= SHUT || (ratio - was).abs() < STILL {
                (self.falls, self.most, self.open, self.shut) = (None, 0.0, false, at);
                return Some(event);
            } else {
                return None;
            }
        }
        if is < SHUT || is < CLOSE[0] && !through && stops(-1.0, STOPS.0) {
            let (fast, at_frame) = if through { (self.fast[0], frame) } else { met(-1.0) };
            let event = Event { does: Stop::Shuts, fast, at: at_frame };
            self.ended = None;
            if self.most >= RATTLES && event.fast >= LEAST[if hinged { 0 } else { 2 }] {
                if hinged {
                    self.falls = Some((event, was.signum()));
                    return None;
                }
                (self.most, self.open, self.shut) = (0.0, false, at);
                return Some(event);
            }
            if self.open {
                self.shut = at;
            }
            (self.most, self.open) = (0.0, false);
            return None;
        }
        if self.ended.is_some_and(|ended| is < ended - BACK) {
            self.ended = None;
        }
        if !self.open && is >= OPEN {
            self.open = true;
            return (hinged && at - self.shut >= SETTLED).then_some(Event { does: Stop::Opens, fast: self.fast[0], at: frame });
        }
        if self.ended.is_some() {
            return None;
        }
        let obstacle = hinged && is > OBSTACLE.0 && stops(1.0, OBSTACLE.1);
        if !(is >= FULL || is > CLOSE[1] && stops(1.0, STOPS.0) || obstacle) {
            return None;
        }
        let (fast, at_frame) = met(1.0);
        self.ended = Some(is);
        (fast >= LEAST[if hinged { 1 } else { 2 }]).then_some(Event { does: Stop::Ends, fast, at: at_frame })
    }
}

/// Speed ranges (m/s) over which the level rises: latch (of any leaf), lock and stop of a hinged leaf; lock and stop of
/// any other leaf.
const FAST: [[f32; 2]; 4] = [[1.2, 3.5], [0.5, 3.0], [0.6, 3.5], [0.3, 1.8]];

/// A door that opens at this speed (m/s), and that was locked at most this long before (s), has been broken open.
const FORCED: (f32, f64) = (3.5, 1.0);
/// After a door has been broken open, no other event is reported for this time (s): one kick is one event.
const ALONE: f64 = 1.2;
/// Distance up to which the player can kick a door (m).
const KICKS: f32 = 1.6;

/// Speed of an event in steps from 0 to [`STEPS`].
fn steps(leaf: Leaf, event: &Event) -> u8 {
    let [slow, quick] = if leaf == Leaf::Hinged || event.does == Stop::Opens { FAST[event.does as usize] } else { FAST[3] };
    (f32::from(STEPS) * ((event.fast - slow) / (quick - slow)).clamp(0.0, 1.0)).round() as u8
}

/// A door counts as operated by the player if it moves within `REACH` of the player (m). Any but an ordinary hinged one
/// also counts if it opens within `COMES` (m) while the player approaches it. This holds for `HOLDS` after the last
/// such movement (s).
const REACH: f32 = 1.1;
const COMES: f32 = 3.5;
const HOLDS: f64 = 8.0;
/// Conditions for approaching a door: minimum speed of the player (m/s), and minimum cosine of the angle between the
/// movement and the direction to the door.
const WALKS: (f32, f32) = (0.4, 0.5);
/// Distances (m) up to which events have their full level, and from which on they have none. Events below the step
/// `LOWEST` (of [`STEPS`]) are omitted: a contact would be less than 21 dB above the perception threshold, which is not
/// noticeable during play.
const FELT: [f32; 2] = [1.5, 3.5];
const LOWEST: u8 = 3;
/// Maximum distance of a tracked door (m), maximum number of tracked doors, and interval between two scans of the pool
/// (s).
const NEAR: f32 = 4.0;
const WATCHED: usize = 6;
const LOOKS: f64 = 0.25;

/// Origins of the loaded doors by pool index, each with the address of the object it belongs to. The origin of a door
/// does not change, but a pool element can be reused for another door; each origin is therefore read again after
/// `AGAIN` scans. At most `READS` origins are read per scan.
struct Loaded {
    origins: Vec<(usize, Place)>,
    looks: usize,
}
const AGAIN: usize = 16;
const READS: usize = 64;
/// Maximum distance from the player to the origin of a door for the door to be evaluated (m).
const NEARBY: f32 = 12.0;

impl Loaded {
    const NEW: Self = Self { origins: Vec::new(), looks: 0 };

    /// Addresses of the pool element and of the object of each door whose origin is within `NEARBY` of a point. None if
    /// the pool does not have the expected layout.
    fn near(&mut self, base: usize, from: Place) -> Option<Vec<(usize, usize)>> {
        let pool = peek::<[usize; 7]>(peek::<usize>(base + POOL)?)?;
        let (first, long, many, must) = (pool[0], pool[1] as u32 as usize, (pool[1] as u64 >> 32) as usize, pool[MARKS.1] as u32);
        if first == 0 || must == 0 || long != LONG || many > MOST {
            return None;
        }
        let (marks, doors) = (list::<u32>(pool[MARKS.0], many)?, list::<[usize; LONG / 8]>(first, many)?);
        self.looks += 1;
        self.origins.resize(many, (0, [f32::MAX; 3]));
        let (mut all, mut reads) = (Vec::new(), 0);
        for (i, door) in doors.iter().enumerate().filter(|(i, door)| marks[*i] & must == must && door[0] == base + FUNCTIONS) {
            let (object, kept) = (door[OBJECT / 8] & !0xF, &mut self.origins[i]);
            if (kept.0 != object || i % AGAIN == self.looks % AGAIN) && reads < READS {
                reads += 1;
                *kept = (object, placed(object, THING).map_or([f32::MAX; 3], |is| is.at));
            }
            let apart = less(kept.1, from);
            if kept.0 == object && dot(apart, apart) < NEARBY * NEARBY {
                all.push((first + i * LONG, object));
            }
        }
        Some(all)
    }
}

struct Watched {
    door: Door,
    motion: Motion,
    /// Time until which the door counts as operated by the player, and the last time at which it was locked (s).
    until: f64,
    locked: f64,
    trace: Trace,
}

/// Diagnostic output (`measure::ON`): one movement of a leaf from rest to rest.
#[derive(Clone, Copy, Default)]
struct Trace {
    since: f64,
    moved: f64,
    from: f32,
    top: f32,
}

impl Trace {
    fn step(&mut self, number: u32, at: f64, was: f32, ratio: f32, fast: f32) {
        if (ratio - was).abs() > 1e-4 {
            if self.since == 0.0 {
                *self = Self { since: at, from: was, ..Self::default() };
            }
            (self.moved, self.top) = (at, self.top.max(fast.abs()));
        } else if self.since > 0.0 && at - self.moved > 0.2 {
            tell(format_args!("{number:X} moved from {:.3} to {ratio:.3} in {:.2} s, at most {:.2} m/s", self.from, self.moved - self.since, self.top));
            *self = Self::default();
        }
    }
}

struct Watch {
    loaded: Loaded,
    doors: Vec<Watched>,
    looked: f64,
    /// When a door was last broken open (s).
    broken: f64,
    /// Previous time (s) and position of the player, and the player's smoothed velocity (m/s).
    was: Option<(f64, Place)>,
    goes: Place,
    /// Handles of the doors that the diagnostic output has already listed.
    known: Vec<u32>,
}

impl Watch {
    const NEW: Self = Self { loaded: Loaded::NEW, doors: Vec::new(), looked: f64::MIN, broken: f64::MIN, was: None, goes: [0.0; 3], known: Vec::new() };

    fn rest(&mut self) {
        self.doors.clear();
        (self.looked, self.broken, self.was) = (f64::MIN, f64::MIN, None);
    }

    /// Scans the pool for the doors near the player. Doors that are already tracked keep their motion state.
    fn find(&mut self, base: usize, player: &Placed) {
        let mut were = std::mem::take(&mut self.doors);
        let near = self.loaded.near(base, player.at).unwrap_or_default();
        let mut all: Vec<(f32, Door)> = near.into_iter().filter_map(|(door, object)| Door::new(door, object)).map(|door| (door.off(player.at), door)).filter(|d| d.0 < NEAR).collect();
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (off, door) in all.into_iter().take(WATCHED) {
            if crate::haptics::measure::ON && self.known.len() < 100 && !self.known.contains(&door.is.number) {
                self.known.push(door.is.number);
                let [low, high] = door.corners;
                tell(format_args!("{:X} is {:?}, moves {}, {:.2} x {:.2} m, travel {:.2?} m, {:?}, {off:.1} m away", door.is.number, door.leaf, door.moves, high[0] - low[0], high[2] - low[2], door.travel, door.ratio()));
            }
            let known = were.iter().position(|w| w.door.is.number == door.is.number && w.door.record == door.record).map(|i| were.swap_remove(i));
            self.doors.push(match known {
                Some(was) => Watched { door, ..was },
                None => Watched { door, motion: Motion { was: None, ..Motion::new(0.0, 0.0) }, until: f64::MIN, locked: f64::MIN, trace: Trace::default() },
            });
        }
    }

    /// Processes one frame. `at`: the title's time (s); `frame`: frame number in its mixer. Returns the events to be
    /// rendered, each with its mixer frame.
    fn look(&mut self, base: usize, at: f64, frame: u64) -> Vec<(Does, u64)> {
        let Some(player) = player_ped(base).and_then(|p| placed(p, PERSON)) else {
            self.rest();
            return Vec::new();
        };
        if let Some((then, was)) = self.was.replace((at, player.at)) && at > then {
            let took = (at - then) as f32;
            let now = less(player.at, was).map(|x| x / took);
            let by = (took / 0.15).min(1.0);
            self.goes = if took < 1.0 { std::array::from_fn(|i| self.goes[i] + (now[i] - self.goes[i]) * by) } else { [0.0; 3] };
        }
        if !(0.0..LOOKS).contains(&(at - self.looked)) {
            self.looked = at;
            self.find(base, &player);
        }
        let mut all: Vec<(Does, u64)> = Vec::new();
        for watched in &mut self.doors {
            let (door, was) = (watched.door, watched.motion.was);
            let Some((ratio, flags)) = door.ratio().filter(|(_, flags)| flags & (BROKEN[0] | BROKEN[1]) != BROKEN[0]) else {
                watched.motion.was = None;
                continue;
            };
            crate::breakin::door(door.is.number, flags, door.off(player.at));
            if flags & LOCKED != 0 {
                watched.locked = at;
                if door.off(player.at) < KICKS {
                    fittings::locked();
                }
            }
            let event = watched.motion.step(at, frame, ratio, door.travel[usize::from(ratio > 0.0)], HINGED.contains(&door.moves));
            if crate::haptics::measure::ON && let Some((_, was)) = was {
                watched.trace.step(door.is.number, at, was, ratio, watched.motion.fast[0]);
            }
            if was.is_some_and(|(_, was)| (was - ratio).abs() > 1e-4) {
                let off = door.off(player.at);
                let comes = || {
                    let to = less(door.contact(), player.at);
                    let (far, fast) = (dot(to, to).sqrt().max(0.1), dot(self.goes, self.goes).sqrt());
                    door.leaf != Leaf::Hinged && off < COMES && ratio.abs() > was.map_or(0.0, |w| w.1.abs()) && fast > WALKS.0 && dot(to, self.goes) > WALKS.1 * fast * far
                };
                if off < REACH || comes() {
                    watched.until = at + HOLDS;
                }
            }
            let Some(event) = event else { continue };
            let off = door.off(player.at);
            let near = if at < watched.until { ((FELT[1] - off) / (FELT[1] - FELT[0])).clamp(0.0, 1.0) } else { 0.0 };
            let (side, fast, near) = (door.side(&player), steps(door.leaf, &event), (f32::from(STEPS) * near).round() as u8);
            tell(format_args!("{:X} {:?} at {:.2} m/s ({:.2?}), {off:.1} m away, {side:?}, {near} of {STEPS}, ratio {ratio:.3}, flags {flags:X}", door.is.number, event.does, event.fast, watched.motion.fast));
            let breaks = event.does == Stop::Opens && event.fast >= FORCED.0 && at - watched.locked < FORCED.1;
            let does = if breaks { Stop::Breaks } else { event.does };
            if near < LOWEST || !breaks && at - self.broken < ALONE {
                continue;
            }
            if breaks {
                self.broken = at;
            }
            // Two leaves with the same event in one frame are merged into one contact, in both hands if the leaves are
            // on different sides.
            let twin = all.iter_mut().find(|(what, _)| matches!(what, Does::Door { leaf, does: is, .. } if (*leaf, *is) == (door.leaf, does)));
            match twin {
                Some((Does::Door { side: s, fast: f, near: n, .. }, _)) => (*s, *f, *n) = (if *s == side { side } else { Side::Both }, fast.max(*f), near.max(*n)),
                _ => all.push((Does::Door { leaf: door.leaf, does, side, fast, near }, event.at)),
            }
        }
        // One kick is one event, even if it opens two leaves.
        let breaks = |what: &Does| matches!(what, Does::Door { does: Stop::Breaks, .. });
        if all.iter().any(|(what, _)| breaks(what)) {
            all.retain(|(what, _)| breaks(what));
        }
        all
    }
}

fn tell(what: std::fmt::Arguments) {
    static LINES: AtomicU32 = AtomicU32::new(0);
    if crate::haptics::measure::ON && LINES.fetch_add(1, Relaxed) < 400 {
        tracing::info!("TEST doors: {what}");
    }
}

/// Called once per script frame.
pub(crate) fn poll(api: &Api) {
    static WATCH: Mutex<Watch> = Mutex::new(Watch::NEW);
    let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    let on = crate::haptics::plays() && crate::haptics::is_new() && crate::settings::haptics_shares()[crate::haptics::Kind::Doors as usize] > 0.0;
    let base = crate::title::base();
    if !on || base == 0 || crate::watch::loading(api) {
        return watch.rest();
    }
    let _timed = crate::cost::Timed::start(crate::cost::Site::Fittings);
    // Doors are out of reach while the player is in a vehicle.
    let Some(ms) = clock(base).filter(|_| crate::passing::rides(base).is_none()) else { return watch.rest() };
    for (what, at) in watch.look(base, f64::from(ms) / 1000.0, now()) {
        does_at(what, at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::NUMBER;
    use crate::ground::tests::Title;

    fn to_half(x: f32) -> u16 {
        let (sign, x) = (u16::from(x < 0.0) << 15, x.abs());
        (0..0x7C00u16).min_by(|a, b| (half(*a) - x).abs().total_cmp(&(half(*b) - x).abs())).unwrap() | sign
    }

    #[test]
    fn a_half_is_read_as_the_title_writes_it() {
        for (bits, is) in [(0x0000, 0.0), (0x3C00, 1.0), (0xBC00, -1.0), (0x3800, 0.5), (0x3E48, 1.5703), (0x1D1F, 0.005001), (0x0001, 5.9605e-8), (0x7BFF, 65504.0), (0xC500, -5.0)] {
            assert!((half(bits) - is).abs() <= is.abs() * 1e-3, "{bits:04X}: {}", half(bits));
        }
        assert!(half(0x7C00).is_nan() && half(0xFE00).is_nan());
        assert_eq!([0.25, -0.75, 1.0].map(to_half).map(half), [0.25, -0.75, 1.0]);
    }

    /// Events of a leaf whose edge travels 1.2 m for a ratio of 1, from its ratio over time (s): type, time (s) and
    /// speed (m/s). `late`: offset of the first frame, as a fraction of a frame.
    fn events(fps: f64, late: f64, hinged: bool, long: f64, ratio: impl Fn(f64) -> f32) -> Vec<(Stop, f64, f32)> {
        let mut motion = Motion { was: None, ..Motion::new(0.0, 0.0) };
        let time = |n: u64| (n as f64 + late) / fps;
        (0..(long * fps) as u64).filter_map(|n| motion.step(100.0 + time(n), n, ratio(time(n)), 1.2, hinged).map(|e| (e.does, time(e.at), e.fast))).collect()
    }

    /// Ratio over time (s): closed until 1 s, then opening at `speed` (per second) until fully open; closing at the
    /// same speed from 4 s on. At either end the leaf rebounds by `rebounds` within 0.2 s.
    fn slides(speed: f64, rebounds: f64) -> impl Fn(f64) -> f32 {
        move |t| {
            let back = |t: f64| rebounds * (1.0 - (t / 0.1 - 1.0).powi(2)).max(0.0);
            let (opens, shuts) = ((t - 1.0) * speed, 1.0 - (t - 4.0) * speed);
            (if t < 4.0 { if opens < 1.0 { opens.max(0.0) } else { 1.0 - back(t - 1.0 - 1.0 / speed) } } else if shuts > 0.0 { shuts } else { back(t - 4.0 - 1.0 / speed) }) as f32
        }
    }

    #[test]
    fn a_sliding_door_knocks_once_at_each_end_by_its_speed() {
        for fps in [22.0, 30.0, 46.0, 60.0] {
            for (speed, rebounds, late) in [0.6, 1.0, 1.7].into_iter().flat_map(|s| [0.0, 0.004, 0.02, 0.035].map(|r| (s, r))).flat_map(|(s, r)| [0.0, 0.25, 0.5, 0.8].map(|l| (s, r, l))) {
                // A hinged leaf that is thrown open and closed has the same events, preceded by that of the latch.
                for hinged in [false, true] {
                    let all = events(fps, late, hinged, 7.0, slides(speed, rebounds));
                    let about = format!("{fps} fps from {late} on, {speed}, {rebounds}, {hinged}: {all:?}");
                    assert_eq!(all.iter().map(|e| e.0).collect::<Vec<_>>()[usize::from(hinged)..], [Stop::Ends, Stop::Shuts], "{about}");
                    for ((_, at, fast), is) in all[usize::from(hinged)..].iter().zip([1.0 + 1.0 / speed, 4.0 + 1.0 / speed]) {
                        // A leaf counts as fully open from a ratio of 0.985 on, slightly before the end of its travel.
                        assert!((-0.016 / speed..1.0 / fps + 0.03).contains(&(at - is)), "{about}: at {at}, not {is}");
                        assert!((f64::from(*fast) / (1.2 * speed) - 1.0).abs() < 0.06, "{about}: not {}", 1.2 * speed);
                    }
                }
            }
            // A leaf that reaches its end at 0.06 m/s has no contact.
            assert_eq!(events(fps, 0.0, false, 60.0, |t| (t * 0.05).min(1.0) as f32), []);
        }
    }

    #[test]
    fn a_hinged_door_has_a_latch_a_lock_and_a_stop() {
        for fps in [22.0, 30.0, 46.0] {
            // Opened by hand to 0.75, where the leaf comes to rest; closing from 4 s on.
            let all = events(fps, 0.0, true, 8.0, |t| if t < 1.0 { 0.0 } else if t < 4.0 { 0.75 * (1.0 - (-(t - 1.0) * 3.0).exp()) as f32 } else { (0.75 - 0.4 * (t - 4.0)).max(0.0) as f32 });
            assert_eq!(all.iter().map(|e| e.0).collect::<Vec<_>>(), [Stop::Opens, Stop::Shuts], "{fps} fps: {all:?}");
            assert!((all[1].1 - 5.875).abs() < 1.5 / fps && (all[1].2 - 0.48).abs() < 0.05, "{all:?}");
            // Thrown open against the stop, and against a wall at 0.8, from where the leaf swings back.
            for (stop, back) in [(1.0, 0.03), (0.8, 0.25)] {
                let all = events(fps, 0.0, true, 3.0, |t| ((t - 1.0) * 2.5).clamp(0.0, stop).min(stop - back * ((t - 1.0 - stop / 2.5) * 4.0).clamp(0.0, 1.0)) as f32);
                assert_eq!(all.iter().map(|e| e.0).collect::<Vec<_>>(), [Stop::Opens, Stop::Ends], "{fps} fps, {stop}: {all:?}");
                assert!((all[1].2 - 3.0).abs() < 0.2, "{all:?}");
            }
            // A leaf that swings through the closed position is not closed, in either direction. It finally comes to
            // rest there.
            for late in [0.0, 0.3, 0.6, 0.9] {
                let all = events(fps, late, true, 9.0, |t| if t < 1.0 { 0.0 } else if t < 7.0 { (0.6 * (2.0 * (t - 1.0)).sin() * (1.0 - (t - 1.0) / 6.0)) as f32 } else { 0.0 });
                let shuts = all.iter().filter(|e| e.0 == Stop::Shuts).count();
                assert!(all[0].0 == Stop::Opens && shuts <= 1 && all.iter().filter(|e| e.0 == Stop::Opens).count() == 1, "{fps} fps: {all:?}");
            }
            // A leaf that only rattles in its frame, as a locked one does, has no events.
            assert_eq!(events(fps, 0.0, true, 5.0, |t| if (1.0..1.4).contains(&t) { 0.007 + 0.002 * (t * 40.0).sin() as f32 } else { 0.0 }), []);
        }
        // After an interruption (loading, a change of location), no event is derived from the difference between the
        // ratios.
        let mut motion = Motion::new(1.0, 0.0);
        assert_eq!(motion.step(4.0, 1, 1.0, 1.2, true), None);
        assert_eq!(motion.step(4.0, 2, 0.4, 1.2, true), None, "the same moment once more");
        assert_eq!(motion.step(4.03, 3, 1.0, 1.2, true), None);
    }

    const USED: u32 = 0x8000_0000;

    /// Memory image of the title with the player at the origin, 1 m above the ground, facing north, and with doors in
    /// every third element of their pool.
    struct House {
        title: Title,
        pool: usize,
        doors: Vec<usize>,
        records: Vec<usize>,
        watch: Watch,
        at: f64,
        frame: u64,
    }

    fn number(n: usize) -> u32 {
        THING << 17 | n as u32 | 5 << 22
    }

    /// A leaf: type of movement, width and height (m), position on the map (m), and rotation (degrees).
    #[derive(Clone, Copy)]
    struct Hangs {
        moves: u16,
        size: [f32; 2],
        at: [f32; 2],
        turned: f32,
    }

    impl House {
        fn new(doors: &[Hangs]) -> Self {
            let mut title = Title::new();
            let player = title.player;
            title.put(player + 0x30, 3u8);
            let many = 3 * doors.len() + 70;
            let (pool, first, marks) = (title.lump(0x38), title.lump(LONG * many), title.lump(4 * many));
            title.at(POOL, pool);
            title.put(pool, [first, LONG | many << 32, doors.len(), 0, 0, marks, USED as usize]);
            let mut all = Vec::new();
            let mut records = Vec::new();
            for (i, door) in doors.iter().enumerate() {
                let (n, place) = (i + 1, 3 * i + 65);
                title.put(marks + 4 * place, USED | 5 << 17);
                let (model, object, record) = (title.lump(0x60), title.lump(0x200), title.lump(0x120));
                let object = object + 15 & !15;
                let [wide, high] = door.size;
                let hinged = HINGED.contains(&door.moves);
                title.put(model + BOX, if hinged { [0.0, -0.02, 0.0, 0.0, wide, 0.02, high, 0.0f32] } else { [-wide / 2.0, -0.02, 0.0, 0.0, wide / 2.0, 0.02, high, 0.0] });
                Self::places(&title, object, model, 4, [door.at[0], door.at[1], -1.0], door.turned);
                title.put(object + NUMBER, number(n));
                let is = first + place * LONG;
                title.put(is, title.base() + FUNCTIONS);
                title.put(is + OBJECT, object | 1);
                all.push(is);
                title.put(is + RECORD, record);
                title.put(is + 0x7A, [to_half(if hinged { 1.5 } else { 0.9 }); 2]);
                title.put(record + MOVES, door.moves);
                title.put(record + ITS_OBJECT, n as u32 | 5 << 17);
                records.push(record);
            }
            let house = Self { title, pool, doors: all, records, watch: Watch::NEW, at: 50.0, frame: 9000 };
            house.stands([0.0, 0.0], 0.0);
            house
        }

        fn places(title: &Title, entity: usize, model: usize, sort: u8, at: Place, turned: f32) {
            let (sin, cos) = turned.to_radians().sin_cos();
            title.put(entity + 0x20, model);
            title.put(entity + 0x30, sort);
            title.put(entity + 0x40, [cos, sin, 0.0, 0.0, -sin, cos, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
            let square = |x: f32| (x / 32.0).round() as i16;
            title.put(entity + 0x70, [at[0] - 32.0 * f32::from(square(at[0])), at[1] - 32.0 * f32::from(square(at[1])), at[2]]);
            title.put(entity + 0x7C, [square(at[0]), square(at[1])]);
        }

        fn stands(&self, at: [f32; 2], turned: f32) {
            Self::places(&self.title, self.title.player, 0, 3, [at[0], at[1], 0.0], turned);
        }

        fn ratio(&self, n: usize, ratio: f32) {
            self.title.put(self.records[n] + RATIO, to_half(ratio));
        }

        /// Runs for `long` seconds at 30 frames per second, with the position of the player and the ratio of each door
        /// over time (s). Returns the events with their times (s).
        fn runs(&mut self, long: f64, player: impl Fn(f32) -> [f32; 2], ratio: impl Fn(usize, f64) -> f32) -> Vec<(f64, Does)> {
            let mut all = Vec::new();
            for n in 0..(long * 30.0) as u64 {
                let t = n as f64 / 30.0;
                self.stands(player(t as f32), 0.0);
                (0..self.records.len()).for_each(|i| self.ratio(i, ratio(i, t)));
                (self.at, self.frame) = (self.at + 1.0 / 30.0, self.frame + 1600);
                let felt = self.watch.look(self.title.base(), self.at, self.frame);
                all.extend(felt.into_iter().map(|(what, at)| (t - (self.frame - at) as f64 / 48_000.0, what)));
            }
            all
        }
    }

    /// The width of an object with moving parts is that of its collision shape, not of its model. A wide door slides by
    /// a fraction of its width.
    #[test]
    fn a_door_is_as_wide_as_its_shape() {
        for (limit, leaf, travel) in [(0.5, Leaf::Sliding, 1.5), (0.95, Leaf::Heavy, 2.85)] {
            let mut house = House::new(&[GLASS]);
            let door = house.doors[0];
            let object = peek::<usize>(door + OBJECT).unwrap() & !0xF;
            let all: Vec<usize> = (0..4).map(|_| house.title.lump(0x200)).collect();
            let t = &house.title;
            (t.put(object + HAS_PARTS.0, HAS_PARTS.1), t.put(object + PHYSICS, all[0]));
            all.windows(2).zip(SHAPE).for_each(|(at, field)| t.put(at[0] + field, at[1]));
            t.put(all[3] + SHAPE_BOX, [2.0, 0.05, 2.4, 0.0, -1.0, -0.05, 0.0, 0.0f32]);
            t.put(door + LIMITS[1], to_half(limit));
            let is = Door::new(door, object).unwrap();
            assert!(is.corners == [[-1.0, -0.05, 0.0], [2.0, 0.05, 2.4]] && is.leaf == leaf && (is.travel[1] - travel).abs() < 0.01, "{is:?}");
            // Without a readable collision shape, the model is used.
            t.put(all[1] + SHAPE[1], 0usize);
            assert_eq!(Door::new(door, object).unwrap().corners[1][0], 0.6);
        }
    }

    const GLASS: Hangs = Hangs { moves: SLIDES, size: [1.2, 2.3], at: [0.35, 0.6], turned: 0.0 };
    const ROOM: Hangs = Hangs { moves: 2, size: [0.9, 2.1], at: [-0.6, 0.7], turned: 0.0 };

    fn door(leaf: Leaf, does: Stop, side: Side, fast: u8, near: u8) -> Does {
        Does::Door { leaf, does, side, fast, near }
    }

    #[test]
    fn a_glass_door_slid_by_hand_is_felt_at_both_ends() {
        let mut house = House::new(&[GLASS]);
        let felt = house.runs(7.0, |_| [0.0, 0.0], |_, t| slides(1.4, 0.02)(t));
        // 1.4 per second of a travel of 1.08 m: 1.5 m/s.
        assert_eq!(felt.iter().map(|f| f.1).collect::<Vec<_>>(), [door(Leaf::Sliding, Stop::Ends, Side::Right, 6, STEPS), door(Leaf::Sliding, Stop::Shuts, Side::Right, 6, STEPS)]);
        assert!((felt[0].0 - 1.714).abs() < 0.04 && (felt[1].0 - 4.714).abs() < 0.04, "{felt:?}");
        // Far from the origin of the map, facing west, with the door on the left.
        let mut house = House::new(&[Hangs { at: [-3000.0 - 0.6, 5123.4 - 0.4], turned: 90.0, ..GLASS }]);
        let mut all = Vec::new();
        for n in 0..210 {
            house.stands([-3000.0, 5123.4], 90.0);
            house.ratio(0, slides(1.0, 0.02)(f64::from(n) / 30.0));
            all.extend(house.watch.look(house.title.base(), 20.0 + f64::from(n) / 30.0, n as u64));
        }
        assert_eq!(all.iter().map(|f| f.0).collect::<Vec<_>>(), [Stop::Ends, Stop::Shuts].map(|does| door(Leaf::Sliding, does, Side::Left, 4, STEPS)));
    }

    /// A sliding door that opens while the player approaches has an event; one that opens for another ped has none.
    #[test]
    fn only_the_doors_of_the_player_are_felt() {
        let auto = |_: usize, t: f64| (if t < 5.0 { ((t - 1.0) * 1.2).clamp(0.0, 1.0) } else { (1.0 - (t - 5.0) * 1.2).max(0.0) }) as f32;
        let door_at = |y: f32| Hangs { at: [0.0, y], ..GLASS };
        let mut house = House::new(&[door_at(4.0)]);
        // The door begins to open 2.9 m ahead of the player, is open when the player is 1.8 m in front of it, and
        // closes when the player is 3 m behind it.
        let felt = house.runs(8.0, |t| [0.0, (t * 1.3 - 0.2).min(7.2)], auto);
        assert!(matches!(felt[..], [(_, Does::Door { leaf: Leaf::Sliding, does: Stop::Ends, side: Side::Both, near: 5..=6, .. })]), "{felt:?}");
        for player in [[0.0, 1.8], [0.0, 2.2]] {
            let mut house = House::new(&[door_at(4.0)]);
            assert_eq!(house.runs(8.0, |_| player, auto), [], "standing {player:?}");
        }
        // The player walks away from a door; then, a hinged door is opened and closed by another ped at a distance of
        // more than 1.3 m.
        let mut house = House::new(&[door_at(3.0)]);
        assert_eq!(house.runs(8.0, |t| [0.0, 1.0 - t * 1.3], auto), []);
        let mut house = House::new(&[Hangs { at: [-0.4, 2.6], ..ROOM }]);
        assert_eq!(house.runs(8.0, |t| [0.0, (t * 0.5 - 0.7).min(1.25)], |_, t| auto(0, t)), []);
        // Doors outside the maximum distance are not tracked.
        let mut house = House::new(&[door_at(30.0)]);
        assert_eq!((house.runs(8.0, |_| [0.0, 0.0], auto), house.watch.doors.len()), (vec![], 0));
        let mut house = House::new(&[door_at(8.0)]);
        assert_eq!((house.runs(8.0, |_| [0.0, 0.0], auto), house.watch.doors.len()), (vec![], 0));
    }

    #[test]
    fn a_door_of_a_room_is_pushed_open_and_falls_shut_behind_the_player() {
        let mut house = House::new(&[ROOM]);
        let ratio = |t: f64| if t < 1.0 { 0.0 } else if t < 2.0 { -0.8 * (1.0 - (1.0 - (t - 1.0)).powi(3)) as f32 } else { -(0.8 - (t - 2.0) * 0.5).max(0.0) as f32 };
        let walks = |t: f32| [0.0, if t < 1.0 { 0.0 } else { ((t - 1.0) * 1.2).min(1.9) }];
        let felt = house.runs(5.0, walks, |_, t| ratio(t));
        assert_eq!(felt.len(), 2, "{felt:?}");
        // The lock is to the right of the player. When the door closes, the player is 1.2 m past it.
        assert!(matches!(felt[0].1, Does::Door { leaf: Leaf::Hinged, does: Stop::Opens, side: Side::Right, near: STEPS, .. }), "{felt:?}");
        assert!(matches!(felt[1].1, Does::Door { leaf: Leaf::Hinged, does: Stop::Shuts, fast: 0..=1, near: STEPS, .. }) && (felt[1].0 - 3.6).abs() < 0.04, "{felt:?}");
        // A door that is off its hinges has no events.
        let mut house = House::new(&[ROOM]);
        house.title.put(house.records[0] + FLAGS, BROKEN[0]);
        assert_eq!(house.runs(5.0, walks, |_, t| ratio(t)), []);
    }

    /// A locked door that is kicked opens in the frame in which its lock does: one event, whatever it hits. Any other door has an
    /// event as it opens and one at its stop, however fast it is.
    #[test]
    fn a_door_that_is_kicked_open_has_one_event() {
        let leaf = |x: f32, turned: f32| Hangs { moves: 1, size: [0.8, 2.2], at: [x, 0.7], turned };
        let opens = |leaves: &[Hangs], locked: bool, fast: f32| {
            let mut house = House::new(leaves);
            let lock = |house: &House, flags: u32| house.records.iter().for_each(|record| house.title.put(record + FLAGS, flags));
            lock(&house, if locked { LOCKED } else { 0 });
            assert_eq!(house.runs(1.0, |_| [0.0, 0.0], |_, _| 0.0), []);
            lock(&house, 0);
            // The edge covers 1.2 to 1.35 m.
            let felt = house.runs(3.0, |_| [0.0, 0.0], |i, t| (t as f32 * fast * if i == 0 { 1.0 } else { 0.6 } / 1.3).min(1.0));
            felt.into_iter().map(|f| if let Does::Door { does, fast, .. } = f.1 { (does, fast) } else { unreachable!() }).collect::<Vec<_>>()
        };
        let does = |all: &[(Stop, u8)]| all.iter().map(|e| e.0).collect::<Vec<_>>();
        for leaves in [&[ROOM][..], &[leaf(-0.8, 0.0), leaf(0.8, 180.0)]] {
            assert_eq!(does(&opens(leaves, true, 7.0)), [Stop::Breaks]);
            let thrown = opens(leaves, false, 7.0);
            assert!(does(&thrown)[..2] == [Stop::Opens, Stop::Ends] && thrown[0].1 == STEPS, "{thrown:?}");
        }
        for locked in [false, true] {
            let by_hand = opens(&[ROOM], locked, 1.4);
            assert!(does(&by_hand) == [Stop::Opens, Stop::Ends] && by_hand[0].1 <= 1, "{by_hand:?}");
        }
    }

    #[test]
    fn both_leaves_of_a_door_are_one_contact_in_both_hands() {
        let leaf = |x: f32, turned: f32| Hangs { moves: 1, size: [0.8, 2.2], at: [x, 0.7], turned };
        let mut house = House::new(&[leaf(-0.8, 0.0), leaf(0.8, 180.0)]);
        // The locks of both leaves are in the middle. The second leaf closes slightly more slowly.
        let felt = house.runs(5.0, |_| [0.0, 0.0], |i, t| (if t < 3.0 { ((t - 1.0) * 0.6).clamp(0.0, 0.7) } else { (0.7 - (t - 3.0) * if i == 0 { 1.0 } else { 0.999 }).max(0.0) }) as f32);
        assert_eq!(felt.iter().map(|f| f.1).collect::<Vec<_>>(), [Stop::Opens, Stop::Shuts].map(|does| door(Leaf::Hinged, does, Side::Both, if does == Stop::Opens { 0 } else { 2 }, STEPS)));
        // One leaf on each side: a gate with two wings that slide apart.
        let wing = |x: f32| Hangs { moves: SLIDES, size: [3.0, 2.0], at: [x, 0.8], turned: 0.0 };
        let mut house = House::new(&[wing(-1.5), wing(1.5)]);
        let felt = house.runs(5.0, |_| [0.0, 0.0], |_, t| (t - 1.0).clamp(0.0, 1.0) as f32);
        assert_eq!(felt.iter().map(|f| f.1).collect::<Vec<_>>(), [door(Leaf::Heavy, Stop::Ends, Side::Both, STEPS, STEPS)]);
    }

    /// A pool with many doors is read in few blocks, and the reuse of a pool element for another door is detected.
    #[test]
    fn the_pool_of_a_city_takes_few_reads() {
        let far = |i: usize| Hangs { at: [40.0 + 5.0 * (i % 20) as f32, 30.0 + 5.0 * (i / 20) as f32], ..GLASS };
        let all: Vec<Hangs> = (0..300).map(|i| if i == 211 { GLASS } else { far(i) }).collect();
        let house = House::new(&all);
        let (base, mut loaded) = (house.title.base(), Loaded::NEW);
        let count = || crate::cost::CHECKS.load(Relaxed);
        let mut reads = Vec::new();
        for n in 0..40 {
            let before = count();
            let near = loaded.near(base, [0.0; 3]).unwrap();
            reads.push(count() - before);
            assert!(near.len() <= 1 && (n < 5 || near == [(house.doors[211], peek::<usize>(house.doors[211] + OBJECT).unwrap() & !0xF)]), "{n}: {near:?}");
        }
        assert!(reads.iter().all(|r| *r <= 160), "{reads:?}");
        // The element of the near door is reused for a distant one, and that of a distant door for the near one.
        let object = |n: usize| peek::<usize>(house.doors[n] + OBJECT).unwrap();
        let (near, other) = (object(211), object(12));
        (house.title.put(house.doors[211] + OBJECT, other), house.title.put(house.doors[12] + OBJECT, near));
        assert_eq!(loaded.near(base, [0.0; 3]).unwrap(), [(house.doors[12], near & !0xF)]);
        // The same object at another position.
        house.title.put((near & !0xF) + 0x70, [20.0f32; 2]);
        assert!((0..AGAIN).any(|_| loaded.near(base, [0.0; 3]).unwrap().is_empty()));
    }

    #[test]
    fn what_is_no_door_is_not_watched() {
        for spoil in 0..8 {
            let mut house = House::new(&[GLASS]);
            let (t, record, door) = (&house.title, house.records[0], house.doors[0]);
            let object = peek::<usize>(door + OBJECT).unwrap() & !0xF;
            match spoil {
                0 => t.at(POOL, 0usize),
                1 => t.put(house.pool + 0xC, 5000u32),
                2 => t.put(peek::<usize>(house.pool + 0x28).unwrap() + 4 * 65, 5u32 << 17),
                3 => t.put(door, t.base() + FUNCTIONS + 8),
                4 => t.put(object + 0x30, 3u8),
                5 => t.put(record + MOVES, 0u16),
                6 => t.put(record + ITS_OBJECT, 3u32),
                _ => t.put(door + OBJECT, 1usize),
            }
            assert_eq!(house.runs(7.0, |_| [0.0, 0.0], |_, t| slides(1.4, 0.02)(t)), [], "{spoil}");
            assert!(house.watch.doors.is_empty(), "{spoil}");
        }
        // A version of the title with another memory layout.
        let mut watch = Watch::NEW;
        assert_eq!(watch.look(Title::new().base(), 1.0, 1), []);
    }
}
