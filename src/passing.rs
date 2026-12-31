//! Detection of passing vehicles: those that pass the player on foot or in a stationary vehicle, and those that the
//! player drives past closely, or overtakes very closely. The title keeps a list of the vehicles near each ped, and the
//! position, dimensions and heading of each vehicle. This data is only read, ten to twenty times per second; the
//! velocities are derived from the change of the positions between two checks. They are used to predict when the front of
//! a vehicle will be beside the player, at what distance and on which side, because the air that it displaces is felt
//! before it arrives. The haptic effect itself is in haptics/passing.rs.
//!
//! Each vehicle is a single swish: the level rises and falls once, followed by silence before the next one. Without this
//! separation, the vehicles on a busy road merge into a continuous hiss. As the vehicles are known in advance, the ones
//! to be felt are selected beforehand: if two are too close to each other, only the stronger one is felt, and in a long
//! row of vehicles some are left out.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::ammo::PLAYER_PED_ID;
use crate::ground::{both, clock, player_component, player_ped};
use crate::haptics::passing::{Air, LATER, MOST, NEAR as KNOWN, Told as Tells, tell};
use crate::loader::peek;
use crate::vh::Api;

/// Component of a ped (ground.rs) that contains what the ped knows of its surroundings, and the offset of the list of
/// nearby vehicles in it. The list consists of its function table (offset in the title's image), by which it is
/// identified, of up to this many vehicle ids, the nearest first, and of their number.
const KNOWS: usize = 0x0B;
const NEAR: usize = 0x410;
const LIST: usize = 0x634_D350;
const MANY: usize = 24;
/// Component of a ped for the vehicle it is in: the flag that it is in one (offset, bit), and the pointer to the
/// vehicle.
const RIDES: usize = 0x47;
const IN_ONE: (usize, u8) = (0x10, 0x20);
const THAT: usize = 0x898;
/// The title's table of entity pools, one for each type of entity; and the types of vehicles and peds.
pub(crate) const POOLS: usize = 0xABB_E7C0;
const VEHICLES: u32 = 2;
const PEOPLE: u32 = 3;

/// Whether the normal gameplay camera is active (ride.rs), which it is not in a cutscene; GET_INTERIOR_FROM_ENTITY
/// (snow.rs).
const GAME_CAM: u64 = 0xB7CB_1BED_799F_158E;
const INTERIOR: u64 = 0xA89B_909E_4BE8_9767;

mod nearby;

type Flat = [f32; 2];

fn less(a: Flat, b: Flat) -> Flat {
    [a[0] - b[0], a[1] - b[1]]
}
fn dot(a: Flat, b: Flat) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}
fn size(a: Flat) -> f32 {
    a[0].hypot(a[1])
}
fn times(a: Flat, by: f32) -> Flat {
    [a[0] * by, a[1] * by]
}
fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// A vehicle or the player at the time of one check: a box on the map.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Body {
    /// The title's id of the entity.
    of: u32,
    /// Centre on the map (m); height of the lowest and of the highest point (m); heading, a unit vector; half the width
    /// and half the length (m).
    at: Flat,
    high: [f32; 2],
    ahead: Flat,
    half: Flat,
    flies: bool,
    bicycle: bool,
}

impl Body {
    /// Unit vector to the right.
    fn right(&self) -> Flat {
        [self.ahead[1], -self.ahead[0]]
    }

    /// Extent from the centre in the direction `way` (m).
    fn reach(&self, way: Flat) -> f32 {
        self.half[0] * dot(self.right(), way).abs() + self.half[1] * dot(self.ahead, way).abs()
    }

    /// Size relative to a car (1), with regard to the displaced air: the square root of the ratio of the frontal areas.
    fn large(&self) -> f32 {
        (2.0 * self.half[0] * (self.high[1] - self.high[0]) / 2.9).sqrt().clamp(0.45, 2.2)
    }

    /// Whether it is a heavy vehicle, by its size or its length: 0 a car, a van or a motorcycle, 1 a lorry, a bus or a
    /// semi-trailer.
    fn heavy(&self) -> f32 {
        let part = |x: f32, [from, to]: [f32; 2]| ((x - from) / (to - from)).clamp(0.0, 1.0);
        part(self.large(), BULKY).max(part(2.0 * self.half[1], LENGTHY))
    }

    /// Two distances, given for a car and for a heavy vehicle.
    fn reaches(&self, [car, lorry]: [(f32, f32); 2]) -> (f32, f32) {
        let heavy = self.heavy();
        (car.0 + (lorry.0 - car.0) * heavy, car.1 + (lorry.1 - car.1) * heavy)
    }
}

/// How a vehicle will pass the player if both keep their velocity.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Goes {
    /// Time until its front and until its rear are beside the player (s); negative: already past.
    nose: f32,
    tail: f32,
    /// Distance to its side at that moment (m).
    off: f32,
    /// Speed relative to the player, its own speed, and the component of its own speed against the direction in which
    /// the player moves (m/s): positive for an oncoming vehicle.
    fast: f32,
    own: f32,
    comes: f32,
    /// Direction from the player to the vehicle at that moment, and direction of its movement relative to the player;
    /// unit vectors.
    side: Flat,
    way: Flat,
    /// Horizontal share of its direction: 1 beside the player, 0 for an aircraft directly above.
    aside: f32,
    /// It moves in the same direction as the player, who is faster and overtakes it.
    overtaken: bool,
}

/// Minimum relative speed for a vehicle to count as passing (m/s); and how far the two boxes may overlap (m), as the
/// actual shapes are smaller than their boxes.
const STANDS: f32 = 3.5;
const OVERLAPS: f32 = 0.25;
/// Vertical gap (m) above which either the player or the vehicle is on a bridge. Does not apply to aircraft.
const FLOOR: f32 = 1.0;
/// Two directions count as the same from this cosine of the angle between them on (37 degrees).
const ALIKE: f32 = 0.8;

/// Predicts how `one` will pass `me`, from their velocities `its` and `mine`. None: it does not pass, or it would hit
/// the player.
fn foreseen(me: &Body, mine: Flat, one: &Body, its: Flat) -> Option<Goes> {
    let by = less(its, mine);
    let fast = size(by);
    if !(fast >= STANDS) {
        return None;
    }
    let (way, from) = (times(by, 1.0 / fast), less(one.at, me.at));
    let along = dot(from, way);
    let across = less(from, times(way, along));
    let apart = size(across);
    if !(apart > 0.01) {
        return None;
    }
    let side = times(across, 1.0 / apart);
    let gap = (me.high[0] - one.high[1]).max(one.high[0] - me.high[1]).max(0.0);
    let off = apart - one.reach(side) - me.reach(side);
    if off < -OVERLAPS || gap > FLOOR && !one.flies {
        return None;
    }
    let (long, pace) = (one.reach(way), size(mine));
    let (comes, own) = (if pace > 0.5 { -dot(its, mine) / pace } else { 0.0 }, size(its));
    let overtaken = own >= PARKED && -comes > ALIKE * own && dot(way, mine) < 0.0;
    Some(Goes { nose: (-along - long) / fast, tail: (-along + long) / fast, off: off.max(0.0).hypot(gap), fast, own, comes, side, way, aside: apart / apart.hypot(gap), overtaken })
}

/// State of the player while a vehicle passes: on foot, in a stationary vehicle, or driving. `open`: the player's
/// vehicle has no roof.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum How {
    OnFoot,
    Sits { open: bool },
    Drives { open: bool },
}

/// Haptic parameters of a passing vehicle; most of them are passed on in [`Air`].
#[derive(Clone, Copy, PartialEq, Debug)]
struct Felt {
    loud: f32,
    near: f32,
    hz: [f32; 2],
    push: f32,
    /// Time from the moment at which the front of the vehicle is beside the player until the peak of the swish (s).
    top: f32,
    /// Time from the start of the swish until the front of the vehicle is beside the player, and from then until its
    /// end (s): first the usual value, then the minimum if there is not enough room. A negative minimum rise: the swish
    /// may start after the front has passed.
    rises: [f32; 2],
    ends: [f32; 2],
    /// Minimum silence before it (s).
    gap: f32,
}

/// Duration of the swish (s): the first value for a vehicle that passes within the second one, longer by the third value
/// for each further second, up to the maximum while driving, and for a stationary player.
const LASTS: [f32; 3] = [0.18, 0.10, 0.55];
const LONGEST: [f32; 2] = [0.30, 0.50];
/// Rise of the swish: this share of its duration, up to the second value (s); and the minimum rise and decay (s).
const RISES: [f32; 2] = [0.42, 0.11];
const SHORTEST: [f32; 2] = [0.05, 0.07];
/// The peak follows the front of the vehicle after half the time in which it passes, at most after this time (s).
const TOP: f32 = 0.06;
/// Centre frequency for a car (Hz), the geometric mean of the values before and after it passes; the power of the size
/// by which it is lower for a larger vehicle; and its maximum.
const HIGH: (f32, f32, f32) = (210.0, 0.25, 235.0);
/// Ratio of the frequencies before and after a vehicle passes: at a relative speed up to the first one (m/s), and from
/// the second one on.
const GLIDES: [f32; 2] = [1.25, 1.53];
const GLIDE_SPEEDS: [f32; 2] = [10.0, 40.0];
/// Large vehicles: sizes between which the following two values increase from zero. Push of air under the swish: its
/// level relative to the swish. It is then felt 6 dB more weakly than the swish, as the actuators respond more strongly
/// at its frequency. Reduction of the level: with its lower frequency, its duration and the push of air, a lorry would
/// otherwise be felt 3 dB more strongly than a car at the same level; 1.5 dB remain.
const HEAVY: [f32; 2] = [1.35, 1.75];
const PUSH: f32 = 0.28;
const REDUCED: f32 = 0.15;

/// On foot, and in a stationary vehicle. Reference for the level: that of a car at 50 km/h (second value, m/s) at a
/// distance of 1 m, 29 dB above the perception threshold. The level of any other vehicle depends on the ratio of the
/// displaced air, raised to this power, up to this maximum. The power is low, because levels below 21 dB are not
/// noticed during play.
const A_CAR: (f32, f32) = (0.25, 13.9);
const POWER: f32 = 0.4;
const STRONGEST: f32 = 0.34;
/// Vehicles that displace less air than this, relative to that car, are ignored: they are not perceptible.
const FAINT: f32 = 0.08;
/// On foot: distance from the side of a vehicle up to which it is felt, and the last part of it, over which the level
/// fades out (m): for a car or a motorcycle, for a heavy vehicle, which displaces more air, and for an aircraft. Traffic is
/// felt by a player who stands on the road beside the lane, not by one on the pavement.
const FAR: [(f32, f32); 3] = [(1.4, 0.5), (1.9, 0.6), (12.0, 2.5)];
/// Sizes relative to a car, and lengths (m), between which a vehicle becomes a heavy one ([`Body::heavy`]).
const BULKY: [f32; 2] = [1.6, 2.0];
const LENGTHY: [f32; 2] = [7.5, 9.5];
/// In a stationary vehicle, only close and fast vehicles are felt. Distance up to which they are felt, and the last
/// part of it, over which the level fades out (m), for a car and for a heavy vehicle; speeds between which the level rises from zero to its full value
/// (m/s); factor for the level in an open vehicle; and in a closed one the factors for level and frequency, because its
/// body absorbs a part.
const BESIDE: [(f32, f32); 2] = [(1.5, 0.9), (2.6, 1.4)];
const FAST: (f32, f32) = (8.0, 12.0);
const OPEN: f32 = 1.1;
const INSIDE: (f32, f32) = (0.9, 0.9);

/// While driving, the engine and the road mask weak effects: a vehicle is noticed from about 30 dB above the perception
/// threshold on. Level for an oncoming car at a distance of 0 m: 34 dB.
const DRIVING: f32 = 0.47;
/// Factor for the level in an open vehicle and on a motorcycle.
const DRIVING_OPEN: f32 = 1.15;
/// Minimum relative speed for a moving vehicle, and for a parked one (m/s); the relative speed from which the level is
/// full, and the power by which it depends on the speed below that.
const PASSES: [f32; 2] = [14.0, 18.0];
const SWIFT: (f32, f32) = (30.0, 0.7);
/// The wind of a vehicle, by the distance between the sides of both (m): up to where it is felt, and the last part of that, over which the level
/// falls evenly. For a car or a motorcycle: the usual distance to one in the next lane is about 1.6 m, and most of them are not felt. For a
/// heavy vehicle, which displaces more air ([`Body::heavy`]).
const CLOSE: [(f32, f32); 2] = [(0.9, 0.4), (2.0, 1.0)];
/// A vehicle that comes closer than this (m), a car or a heavy one, is always felt: from this relative speed on (m/s), with this level at least, 30 dB
/// above the perception threshold, and after this silence (s), however many others were felt before it. Where it was not known in time that it
/// comes so close, the swish begins later.
const TOUCHING: [(f32, f32); 2] = [(0.45, 0.0), (0.8, 0.0)];
const TOUCHING_FROM: f32 = 7.0;
const TOUCHING_LEAST: f32 = 0.30;
const TOUCHING_GAP: f32 = 0.10;
/// Minimum silence before the swish of an oncoming vehicle (s): in dense traffic only single ones are felt.
const ONCOMING_GAP: f32 = 1.2;
/// Level for a vehicle that is parked or overtakes the player, relative to an oncoming one; and the speed against the
/// player's direction from which a vehicle counts as oncoming (m/s).
const SAME_WAY: f32 = 0.50;
const COMES: f32 = 6.0;
/// The same for a vehicle that the player overtakes; the relative speed from which on it is felt, which excludes a queue and driving side by side,
/// and the one at which the level is full (m/s); and that level, 33 dB above the perception threshold. It decreases with the square root of the
/// speed.
const TIGHT: [(f32, f32); 2] = [(0.7, 0.4), (1.4, 0.8)];
const OVERTAKES: [f32; 2] = [5.0, 20.0];
const OVERTAKEN: f32 = 0.42;
/// Its swish peaks when both vehicles are side by side, at most this long after its rear was beside the player (s): it is
/// then certain that it is overtaken. Minimum silence before it (s).
const ALONGSIDE: f32 = 0.50;
const OVERTAKEN_GAP: f32 = 1.0;
/// Weaker swishes are omitted: they are not noticed while driving.
const FAINTEST: f32 = 0.107;
/// Minimum silence before the swish of a parked vehicle (s), so that a row of them remains a few separate swishes.
const PARKED_GAP: f32 = 0.90;
/// While driving, of several swishes within `DENSE` (ms) each is weaker than the one before it by this factor, up to
/// three times: 2 dB in all.
const DENSE: u32 = 2_500;
const WEAKER: f32 = 0.93;

impl Goes {
    /// The haptic parameters of this vehicle (`one`), depending on the state of the player. None: it is not felt, as any
    /// bicycle.
    fn felt(&self, one: &Body, how: How) -> Option<Felt> {
        if one.bicycle {
            return None;
        }
        let (loud, lower, longest, gap) = match how {
            How::Drives { open } => self.driving(one, open)?,
            How::OnFoot => self.stationary(one, None)?,
            How::Sits { open } => self.stationary(one, Some(open))?,
        };
        let (large, long) = (one.large(), self.tail - self.nose);
        let lasts = (LASTS[0] + LASTS[2] * (long - LASTS[1])).clamp(LASTS[0], longest);
        let latest = if self.overtaken && matches!(how, How::Drives { .. }) { ALONGSIDE } else { TOP };
        let (rise, top) = ((RISES[0] * lasts).min(RISES[1]), (0.5 * long).min(latest));
        let mid = (HIGH.0 / large.powf(HIGH.1)).min(HIGH.2) * lower;
        let ratio = GLIDES[0] + (GLIDES[1] - GLIDES[0]) * ((self.fast - GLIDE_SPEEDS[0]) / (GLIDE_SPEEDS[1] - GLIDE_SPEEDS[0])).clamp(0.0, 1.0);
        let heavy = ((large - HEAVY[0]) / (HEAVY[1] - HEAVY[0])).clamp(0.0, 1.0);
        let push = if one.flies { 0.0 } else { PUSH * heavy };
        Some(Felt {
            loud: loud * (1.0 - REDUCED * heavy),
            near: ((self.off + 1.2) / self.fast).clamp(0.05, 0.20),
            hz: [mid * ratio.sqrt(), mid / ratio.sqrt()],
            push,
            top,
            rises: [rise - top, SHORTEST[0] - top],
            ends: [top + lasts - rise + LATER, top + SHORTEST[1] + LATER],
            gap,
        })
    }

    /// Level, factor for the frequency, maximum duration (s) and minimum silence (s) for a vehicle that passes while the
    /// player drives.
    fn driving(&self, one: &Body, open: bool) -> Option<(f32, f32, f32, f32)> {
        if self.overtaken {
            return self.overtaking(one, open);
        }
        let parked = self.own < PARKED;
        let (far, fades) = one.reaches(CLOSE);
        let touching = self.touches(one);
        if self.off >= far || self.fast < if touching { TOUCHING_FROM } else { PASSES[usize::from(parked)] } {
            return None;
        }
        let close = ((far - self.off) / fades).min(1.0);
        let swift = (self.fast / SWIFT.0).min(1.0).powf(SWIFT.1);
        let towards = SAME_WAY + (1.0 - SAME_WAY) * ease(self.comes / COMES);
        let loud = DRIVING * close * swift * towards * one.large().min(1.0).sqrt() * if open { DRIVING_OPEN } else { 1.0 };
        if touching {
            return Some((loud.max(TOUCHING_LEAST), 1.0, LONGEST[0], TOUCHING_GAP));
        }
        (loud >= FAINTEST).then_some((loud, 1.0, LONGEST[0], if parked { PARKED_GAP } else { ONCOMING_GAP }))
    }

    /// Whether this vehicle comes so close to the player's that it is always felt.
    fn touches(&self, one: &Body) -> bool {
        self.off < one.reaches(TOUCHING).0
    }

    /// The same for a vehicle that the player overtakes.
    fn overtaking(&self, one: &Body, open: bool) -> Option<(f32, f32, f32, f32)> {
        let ((far, fades), [least, full]) = (one.reaches(TIGHT), OVERTAKES);
        if self.off >= far || self.fast < least {
            return None;
        }
        let loud = OVERTAKEN * ease((far - self.off) / fades) * (self.fast / full).min(1.0).sqrt() * one.large().min(1.0).sqrt() * if open { DRIVING_OPEN } else { 1.0 };
        if self.touches(one) && self.fast >= TOUCHING_FROM {
            return Some((loud.max(TOUCHING_LEAST), 1.0, LONGEST[0], TOUCHING_GAP));
        }
        (loud >= FAINTEST).then_some((loud, 1.0, LONGEST[0], OVERTAKEN_GAP))
    }

    /// The same for a player on foot, or in a stationary vehicle (`sits`: whether it is open). The air that a vehicle
    /// displaces depends on its own speed, not on the movement of the player. A parked vehicle displaces none.
    fn stationary(&self, one: &Body, sits: Option<bool>) -> Option<(f32, f32, f32, f32)> {
        let large = one.large();
        let air = large * (self.own / A_CAR.1).powi(2) * (2.0 / (self.off + 1.0)).powf(1.5) * ease((self.own - 5.5) / 3.5);
        let (near, less, lower) = match sits {
            None => {
                let (far, fades) = if one.flies { FAR[2] } else { one.reaches([FAR[0], FAR[1]]) };
                (ease((far - self.off) / fades), 1.0, 1.0)
            }
            Some(open) => {
                let (less, lower) = if open { (OPEN, 1.0) } else { INSIDE };
                let (far, fades) = one.reaches(BESIDE);
                (ease((far - self.off) / fades) * ease((self.own - FAST.0) / (FAST.1 - FAST.0)), less, lower)
            }
        };
        let air = air * near;
        (air >= FAINT).then(|| ((A_CAR.0 * air.powf(POWER)).min(STRONGEST) * less, lower, LONGEST[1], GAP[0]))
    }
}

/// Input of one check.
struct Look {
    /// The title's clock (ms).
    at: u32,
    me: Body,
    how: How,
    /// Strength as configured, 1 by default.
    strength: f32,
    /// Unit vector to the right, as seen through the camera.
    right: Flat,
    near: Vec<Body>,
}

/// A vehicle, or the player, as last seen: its velocity, and for how many checks this has been known.
#[derive(Clone, Copy)]
struct Seen {
    body: Body,
    pace: Flat,
    looks: u32,
}

/// A vehicle that has been reported to the audio thread: its id and level; start and end of the swish (title clock,
/// ms); the end relative to its front, if it has been shortened in favour of another vehicle (s); and its entry for the
/// log, until the swish has begun.
#[derive(Clone, Copy)]
struct Told {
    of: u32,
    loud: f32,
    from: u32,
    to: u32,
    ends: Option<f32>,
    went: Option<Went>,
}

/// Silence between two swishes (s): the usual value, and the maximum, used if one of the two is much stronger.
const GAP: [f32; 2] = [0.28, 0.50];
/// Thinning out a row of vehicles. Up to this many of them within `WITHIN` (ms) are all felt; the silence before each
/// further one increases by the second value, up to the third one (s). A row of parked vehicles is thinned out more. Of
/// those that the player overtakes, only one is felt every six seconds in dense traffic; only they count for this.
/// Only those vehicles count that have at least the share `ABOUT` of the level of the current one: a lorry behind a row
/// of cars is therefore not affected.
const ROW: (usize, f32, f32) = (5, 0.30, 1.50);
const PARKED_ROW: (usize, f32, f32) = (3, 0.80, 3.00);
const OVERTAKEN_ROW: (usize, f32, f32) = (1, 4.50, 6.00);
const WITHIN: u32 = 10_000;
const ABOUT: f32 = 0.8;
/// A swish may start this much later than its minimum rise requires (s), as predictions vary slightly.
const LATE: f32 = 0.020;
/// A vehicle that is being felt, or has just been, is only displaced by one that is stronger by this factor. It then
/// fades out within this time (s).
const STAYS: f32 = 1.25;
const YIELDS: f32 = 0.10;
/// How long before its start a swish is reported (s): longer than the interval between two checks.
const AHEAD: f32 = 0.25;
/// Speeds above this one are the result of a teleport (m/s). Checks further apart than this do not give a velocity (s).
const TAKEN: f32 = 130.0;
const APART: f32 = 0.6;
/// Share of the latest measurement in the smoothed velocity.
const NEWEST: f32 = 0.65;
/// Distance up to which the title may play its hiss for a vehicle (m).
const BEYOND: f32 = 8.0;
/// Vehicles slower than this count as parked (m/s).
const PARKED: f32 = 2.0;
/// Maximum gap between a trailer and the vehicle that pulls it (m); their minimum speed (m/s), as vehicles in a traffic
/// jam or a car park are just as close to each other; and the maximum length of both (m).
const PULLED: f32 = 1.6;
const PULLED_AT: f32 = 5.0;
const PULLED_LONG: f32 = 26.0;

/// A vehicle that may be felt: its prediction, its haptic parameters and its box.
type One = (Goes, Felt, Body);

/// The same with the start and the end of its swish (s from now).
type Swish = (One, [f32; 2]);

/// The vehicle that is being felt now, or was felt last.
#[derive(Clone, Copy)]
struct Last {
    of: u32,
    loud: f32,
    /// Start and end of its swish (s from now); and the end relative to its front, if it has been shortened (s).
    from: f32,
    to: f32,
    ends: Option<f32>,
}

/// Selects the vehicles of `all` (in the order of their arrival) that are felt, and determines the start and the end of
/// each swish. `many`: how many recent vehicles count towards the row before this one ([`ROW`]).
fn plan(all: &[One], last: Option<Last>, many: impl Fn(&One) -> usize) -> Vec<Swish> {
    let is_on = |a: &One| last.filter(|last| last.of == a.2.of && last.to > 0.0);
    // Duration of the silence between a vehicle of this level and the next one.
    let gap = |loud: f32, b: &One| {
        if b.1.gap == TOUCHING_GAP {
            return TOUCHING_GAP;
        }
        let (row, longer, longest) = if b.0.overtaken { OVERTAKEN_ROW } else if b.0.own < PARKED { PARKED_ROW } else { ROW };
        let (weaker, thinner) = (loud.min(b.1.loud) / loud.max(b.1.loud), longer * (many(b) + 1).saturating_sub(row) as f32);
        (b.1.gap + thinner.min(longest)).max(GAP[1] + (GAP[0] - GAP[1]) * ease((weaker - 0.4) / 0.4))
    };
    // Latest possible start.
    let latest = |b: &One| b.0.nose - b.1.rises[1] + LATE;
    let fits = |a: &One, b: &One| b.0.nose - b.1.rises[1] - (a.0.nose + a.1.ends[1]) >= gap(a.1.loud, b);
    // Earliest start after the previous vehicle. A much stronger one does not have to wait for the full silence. If the
    // previous one is still being felt, it is contained in `all` and is shortened as far as possible.
    let still = all.iter().any(|a| is_on(a).is_some());
    let after = |b: &One| last.map_or(0.0, |last| {
        let soon = last.to + gap(last.loud, b);
        if still { last.to.min(YIELDS) } else if b.1.loud > STAYS * last.loud { soon.min(last.to.max(b.0.nose - b.1.rises[1])) } else { soon }
    }).max(0.0);
    // In descending order of level: each further vehicle is only kept if there is enough room for it.
    let mut strongest: Vec<&One> = all.iter().collect();
    let strong = |a: &One| a.1.loud * if is_on(a).is_some() { STAYS } else { 1.0 };
    strongest.sort_by(|a, b| strong(b).total_cmp(&strong(a)));
    let mut kept: Vec<&One> = Vec::new();
    for one in strongest {
        let at = kept.partition_point(|k| k.0.nose < one.0.nose);
        let before = if at > 0 { fits(kept[at - 1], one) } else { latest(one) >= after(one) };
        if is_on(one).is_some() || before && kept.get(at).is_none_or(|next| fits(one, next)) {
            kept.insert(at, one);
        }
    }
    let mut swishes: Vec<Swish> = kept.into_iter().map(|one| match is_on(one) {
        // One that has begun later than usual keeps its end.
        Some(on) if one.1.gap == TOUCHING_GAP && on.ends.is_none() => (*one, [on.from, (one.0.nose + one.1.ends[0]).max(on.to)]),
        Some(on) => (*one, [on.from, one.0.nose + on.ends.unwrap_or(one.1.ends[0])]),
        None => (*one, [(one.0.nose - one.1.rises[0]).max(after(one)), one.0.nose + one.1.ends[0]]),
    }).collect();
    // Both neighbours are shortened, each by the same share of what it can spare, until the silence between them is
    // long enough.
    for n in 1..swishes.len() {
        let (first, rest) = swishes.split_at_mut(n);
        let (a, b) = (&mut first[n - 1], &mut rest[0]);
        let lacks = a.1[1] + gap(a.0.1.loud, &b.0) - b.1[0];
        let least = (a.0.0.nose + a.0.1.ends[1]).max(YIELDS);
        let gives = [a.1[1] - least, b.0.0.nose - b.0.1.rises[1] - b.1[0]].map(|g| g.max(0.0));
        if lacks > 0.0 && gives[0] + gives[1] > 0.0 {
            let part = (lacks / (gives[0] + gives[1])).min(1.0);
            (a.1[1], b.1[0]) = (a.1[1] - part * gives[0], b.1[0] + part * gives[1]);
        }
        // There is not enough room beside a vehicle that is already being felt: it ends at once, and the other one
        // follows.
        if a.1[1] > b.1[0] - GAP[0] + 0.001 && is_on(&a.0).is_some() {
            a.1[1] = a.1[1].min((b.1[0] - GAP[0]).max(YIELDS));
            b.1[0] = b.1[0].max(a.1[1]).min(latest(&b.0));
        }
    }
    swishes
}

/// The passing vehicles, tracked from check to check. Independent of the game.
struct Passes {
    last: Option<u32>,
    me: Option<Seen>,
    seen: Vec<Seen>,
    told: [Option<Told>; MOST],
    /// The vehicle that is being felt now, or was felt last.
    last_felt: Option<Told>,
    /// When the swishes of the last vehicles began (title clock, ms), their levels, and whether the player overtook them.
    row: [Option<(u32, f32, bool)>; 16],
    next: usize,
    /// Whether a vehicle is approaching, which requires more frequent checks.
    comes: bool,
    /// Diagnostic builds: the last vehicles beside the player.
    beside: [u32; 8],
}

/// A vehicle whose swish begins, for the log.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Went {
    goes: Goes,
    body: Body,
    side: f32,
    loud: f32,
    /// Duration of the swish (s).
    lasts: f32,
}

impl Passes {
    const fn new() -> Self {
        Self { last: None, me: None, seen: Vec::new(), told: [None; MOST], last_felt: None, row: [None; 16], next: 0, comes: false, beside: [0; 8] }
    }

    /// Takes over the data of the next check and updates the velocities of the player and of all vehicles.
    fn see(&mut self, look: &Look) {
        let dt = self.last.replace(look.at).map(|l| look.at.wrapping_sub(l) as f32 / 1000.0).filter(|dt| (0.01..APART).contains(dt));
        let goes_on = |body: &Body, was: Option<&Seen>| {
            let new = Seen { body: *body, pace: [0.0; 2], looks: 0 };
            let (Some(dt), Some(was)) = (dt, was) else { return new };
            let pace = times(less(body.at, was.body.at), 1.0 / dt);
            if !(size(pace) < TAKEN) {
                return new;
            }
            let of = |i: usize| if was.looks == 0 { pace[i] } else { was.pace[i] + (pace[i] - was.pace[i]) * NEWEST };
            Seen { pace: [of(0), of(1)], looks: was.looks + 1, ..new }
        };
        self.me = Some(goes_on(&look.me, self.me.as_ref().filter(|m| m.body.of == look.me.of)));
        self.seen = look.near.iter().map(|b| goes_on(b, self.seen.iter().find(|s| s.body.of == b.of))).collect();
    }

    /// All vehicles that will pass the player or have done so, in the order of their arrival.
    fn passing(&self) -> Vec<(Goes, Body)> {
        let Some(me) = self.me.filter(|m| m.looks > 0) else { return Vec::new() };
        let others = self.seen.iter().filter(|s| s.looks > 0 && s.body.of != me.body.of);
        let mut all: Vec<(Goes, Body)> = others.filter_map(|s| Some((foreseen(&me.body, me.pace, &s.body, s.pace)?, s.body))).collect();
        all.sort_by(|a, b| a.0.nose.total_cmp(&b.0.nose));
        // A trailer and the vehicle that pulls it are treated as one, even if there are other vehicles beside them. The
        // duration of the swish then depends on the time in which both pass, up to the same maximum.
        let pulls = |(a, _): &(Goes, Body), (b, _): &(Goes, Body)| {
            let behind = (b.nose - a.tail) * a.fast;
            let moves = a.own.min(b.own) > PULLED_AT && (b.tail - a.nose) * a.fast < PULLED_LONG;
            moves && (-PULLED..PULLED).contains(&behind) && (a.off - b.off).abs() < 1.2 && (a.fast - b.fast).abs() < 1.5 && dot(a.way, b.way) > 0.97 && dot(a.side, b.side) > 0.5
        };
        let mut each: Vec<(Goes, Body)> = Vec::new();
        for b in all {
            let Some(a) = each.iter_mut().find(|a| pulls(a, &b)) else { each.push(b); continue };
            let larger = if b.1.large() > a.1.large() { b.1 } else { a.1 };
            *a = (Goes { tail: a.0.tail.max(b.0.tail), off: a.0.off.min(b.0.off), ..a.0 }, Body { of: a.1.of, ..larger });
        }
        each
    }

    /// Diagnostic builds: the vehicles beside the player, up to 8 m away, that had no effect, once each, and the
    /// reason.
    fn unfelt(&mut self, how: How) -> Vec<(Goes, Body, &'static str)> {
        let Some(me) = self.me.filter(|m| m.looks > 0) else { return Vec::new() };
        let mut all = Vec::new();
        for s in self.seen.iter().filter(|s| s.looks > 0 && s.body.of != me.body.of) {
            let Some(goes) = foreseen(&me.body, me.pace, &s.body, s.pace).filter(|g| g.nose < 0.05 && g.tail > -0.15 && g.off < 8.0) else { continue };
            if self.beside.contains(&s.body.of) {
                continue;
            }
            self.beside.rotate_right(1);
            self.beside[0] = s.body.of;
            if self.told.iter().flatten().chain(&self.last_felt).all(|t| t.of != s.body.of) {
                all.push((goes, s.body, if goes.felt(&s.body, how).is_some() { "left out or detected late" } else { "too far or too slow" }));
            }
        }
        all
    }

    /// Processes a check at the time `now`. `rate`: game seconds per real second. Returns the report for the audio
    /// thread, and the vehicle whose swish has just begun.
    fn look(&mut self, look: &Look, now: Instant, rate: f32) -> (Tells, Option<Went>) {
        self.see(look);
        let passing = self.passing();
        let mut all: Vec<One> = passing.iter().filter_map(|&(goes, body)| Some((goes, goes.felt(&body, look.how)?, body))).collect();
        self.comes = all.iter().any(|a| a.0.nose < 1.5 && a.0.tail > -0.3);
        let from_now = |ms: u32| ms.wrapping_sub(look.at) as i32 as f32 / 1000.0;
        let then = |s: f32| look.at.wrapping_add((1000.0 * s).round() as i32 as u32);
        let when = |s: f32| {
            let s = s / rate;
            if s >= 0.0 { now + Duration::from_secs_f32(s) } else { now.checked_sub(Duration::from_secs_f32(-s)).unwrap_or(now) }
        };
        // All vehicles that pass at about this time, including those that have no effect.
        let mut known = [None; KNOWN];
        let beside = passing.iter().filter(|(goes, _)| goes.nose < 0.7 && goes.tail > -0.45 && goes.off < BEYOND);
        known.iter_mut().zip(beside).for_each(|(to, (goes, _))| *to = Some([goes.nose, goes.tail].map(when)));
        // The vehicle that is being felt now, or was felt last. If it is gone, its swish ends shortly.
        let begun = self.told.iter().flatten().filter(|t| from_now(t.from) <= 0.0).last().copied();
        let went = begun.and_then(|t| t.went);
        if let Some(begun) = begun {
            let gone = !all.iter().any(|a| a.2.of == begun.of);
            self.last_felt = Some(Told { to: if gone && from_now(begun.to) > YIELDS { then(YIELDS) } else { begun.to }, went: None, ..begun });
        }
        if let Some(went) = went {
            self.row[self.next] = Some((look.at, went.loud, went.goes.overtaken));
            self.next = (self.next + 1) % self.row.len();
        }
        let last = self.last_felt.filter(|t| from_now(t.to) > -10.0).map(|t| Last { of: t.of, loud: t.loud, from: from_now(t.from), to: from_now(t.to), ends: t.ends });
        // One that comes very close is felt as long as it is beside the player.
        for (goes, felt, body) in &mut all {
            let new = last.is_none_or(|last| last.of != body.of);
            if felt.gap == TOUCHING_GAP && new && goes.nose <= felt.rises[1] && goes.tail > 0.0 {
                goes.nose = felt.rises[1] + 0.005;
                goes.tail = goes.tail.max(goes.nose);
            }
        }
        // Excluded: a vehicle that is too close for a swish to begin, or has passed; and the last one, which is
        // not felt twice.
        all.retain(|a| match last {
            Some(last) if last.of == a.2.of => last.to > 0.0,
            _ => a.0.nose > a.1.rises[1],
        });
        let many = |a: &One| self.row.iter().flatten().filter(|(at, loud, overtaken)| look.at.wrapping_sub(*at) < WITHIN && *loud >= ABOUT * a.1.loud && (*overtaken || !a.0.overtaken)).count();
        let swishes = plan(&all, last, many);
        let dense = self.row.iter().flatten().filter(|(at, ..)| look.at.wrapping_sub(*at) < DENSE).count().min(3) as i32;
        let (mut airs, mut told) = ([None; MOST], [None; MOST]);
        for (i, ((goes, felt, body), [from, to])) in swishes.into_iter().filter(|s| s.1[0] < AHEAD).take(MOST).enumerate() {
            // On foot and in a stationary open vehicle, as seen through the camera; else relative to the player's vehicle.
            let (side, way) = match look.how {
                How::Drives { .. } | How::Sits { open: false } => (dot(goes.side, look.me.right()).signum(), 0.0),
                _ => (dot(goes.side, look.right), dot(goes.way, look.right)),
            };
            let (side, weaker) = (side * goes.aside, if matches!(look.how, How::Drives { .. }) && felt.gap != TOUCHING_GAP { WEAKER.powi(dense) } else { 1.0 });
            airs[i] = Some(Air {
                of: body.of, from: when(from), peak: when(goes.nose + felt.top), to: when(to), nose: when(goes.nose), tail: when(goes.tail), near: felt.near / rate,
                loud: felt.loud * look.strength * weaker, hz: felt.hz, push: felt.push, side, goes: way,
            });
            let ends = Some(to - goes.nose).filter(|ends| *ends < felt.ends[0] - 0.001);
            let begun = last.is_some_and(|last| last.of == body.of);
            told[i] = Some(Told { of: body.of, loud: felt.loud, from: then(from), to: then(to), ends, went: (!begun).then_some(Went { goes, body, side, loud: felt.loud, lasts: to - from }) });
        }
        self.told = told;
        (Tells { airs, known, others: if let How::Drives { .. } = look.how { look.strength } else { 0.0 } }, went)
    }
}

/// Pool of all entities of one type: address of the first one, size of one, and the flags of each slot, with the bits
/// that are set in an occupied one.
pub(crate) struct Pool {
    sort: u32,
    first: usize,
    long: usize,
    many: usize,
    marks: usize,
    must: u32,
}

pub(crate) fn pool(base: usize, sort: u32) -> Option<Pool> {
    let [first, long, _, _, _, marks, must] = peek::<[usize; 7]>(peek::<usize>(base + POOLS + 8 * sort as usize)?)?;
    (first != 0).then_some(Pool { sort, first, long: long as u32 as usize, many: long >> 32, marks, must: must as u32 })
}

impl Pool {
    /// Address of the entity with this id. The id consists of the slot, the type of entity, and a counter of how often
    /// the slot has been assigned.
    pub(crate) fn find(&self, number: u32) -> Option<usize> {
        let place = (number & 0x1_FFFF) as usize;
        let mark = peek::<u32>(self.marks.wrapping_add(4 * place))?;
        (number >> 17 & 0x1F == self.sort && mark >> 17 & 0x3FF == number >> 22 && mark & self.must == self.must).then(|| self.first.wrapping_add(place * self.long))
    }

    /// Number of blocks of 64 slots.
    pub(crate) fn blocks(&self) -> usize {
        self.many.min(4096).div_ceil(64)
    }

    /// Addresses of the entries in use in one block. Costs one read.
    pub(crate) fn some(&self, block: usize) -> Vec<usize> {
        let marks = peek::<[u32; 64]>(self.marks.wrapping_add(4 * 64 * block)).into_iter().flat_map(|marks| (64 * block..).zip(marks));
        marks.filter(|&(n, mark)| n < self.many && mark & self.must == self.must).map(|(n, _)| self.first.wrapping_add(n * self.long)).collect()
    }

    /// Addresses of all entries in use.
    pub(crate) fn all(&self) -> Vec<usize> {
        (0..self.blocks()).flat_map(|block| self.some(block)).collect()
    }
}

/// Id of a vehicle, and the minimum and maximum corner of its model, relative to its origin (m).
type Made = (u32, [[f32; 4]; 2]);

/// Data of a vehicle or a ped (`sort`) in the title, as far as it is needed here. It is read at once, from the pointer
/// to the model on. The model itself is only read for vehicles that are not in `boxes` yet.
fn body(at: usize, sort: u32, boxes: &mut Vec<Made>) -> Option<Body> {
    let is = peek::<[u32; 56]>(at.wrapping_add(0x20))?;
    let f = |i: usize| f32::from_bits(is[i]);
    if is[4] & 0xFF != sort {
        return None;
    }
    // Positions are relative to grid cells of 32 m, which preserves their precision; the last value contains the cell.
    let square = |shift: u32| 32.0 * f32::from((is[23] >> shift) as u16 as i16);
    let (place, ahead) = ([f(20) + square(0), f(21) + square(16), f(22)], [f(12), f(13)]);
    let long = size(ahead);
    if !place.iter().all(|p| p.abs() < 50_000.0) || !(0.2..1.1).contains(&long) {
        return None;
    }
    let (ahead, of) = (times(ahead, 1.0 / long), is[31]);
    let player = Body { of, at: [place[0], place[1]], high: [place[2] - 1.0, place[2] + 0.9], ahead, half: [0.25; 2], flies: false, bicycle: false };
    if sort != VEHICLES {
        // A ped: its centre is 1 m above the ground.
        return Some(player);
    }
    let [low, high] = match boxes.iter().find(|b| b.0 == of) {
        Some(known) => known.1,
        None => peek::<[[f32; 4]; 2]>(both(is[0], is[1]).wrapping_add(0x30))?,
    };
    let (half, mid) = ([0, 1].map(|i| (high[i] - low[i]) / 2.0), [0, 1].map(|i| (high[i] + low[i]) / 2.0));
    if !(0.15..25.0).contains(&half[0]) || !(0.3..60.0).contains(&half[1]) || !(0.3..40.0).contains(&(high[2] - low[2])) || !mid.iter().all(|m| m.abs() < 30.0) {
        return None;
    }
    if boxes.iter().all(|b| b.0 != of) {
        boxes.push((of, [low, high]));
    }
    let right = player.right();
    let at = [0, 1].map(|i| place[i] + right[i] * mid[0] + ahead[i] * mid[1]);
    // The title's classes: 1 planes, 5 helicopters, 8 bicycles (title.rs).
    let class = is[54] >> 16 & 0xFF;
    Some(Body { at, high: [place[2] + low[2], place[2] + high[2]], half, flies: matches!(class, 1 | 5), bicycle: class == 8, ..player })
}

/// The player, or the vehicle the player is in; and whether it is the vehicle.
fn myself(base: usize, boxes: &mut Vec<Made>) -> Option<(Body, bool)> {
    let rides = player_component(base, RIDES)?;
    let sits = peek::<u8>(rides.wrapping_add(IN_ONE.0))? & IN_ONE.1 != 0;
    match sits.then(|| peek::<usize>(rides.wrapping_add(THAT)).and_then(|v| body(v, VEHICLES, boxes))).flatten() {
        Some(vehicle) => Some((vehicle, true)),
        None => Some((body(player_ped(base)?, PEOPLE, boxes)?, false)),
    }
}

/// Maximum distance at which a vehicle is considered (m); and the half length from which it may be a carriage (m).
const REACH: f32 = 75.0;
const CARRIAGE: f32 = 4.0;

/// The vehicles near the player. None: they cannot be read.
fn around(base: usize, me: &Body, boxes: &mut Vec<Made>) -> Option<Vec<Body>> {
    let list = peek::<[u32; 2 + MANY + 1]>(player_component(base, KNOWS)?.wrapping_add(NEAR))?;
    let many = list[2 + MANY] as usize;
    // The function table must be that of the known class, otherwise this is not the expected list.
    if both(list[0], list[1]) != base + LIST || many > MANY {
        return None;
    }
    let (pool, list) = (pool(base, VEHICLES)?, &list[2..2 + many]);
    boxes.retain(|b| b.0 == me.of || list.contains(&b.0));
    // The carriages of a train are felt by their axles and by one gust (nearby.rs).
    let swishes = |at: usize, b: &Body| b.half[1] < CARRIAGE || !nearby::rails(at);
    let one = |&n: &u32| pool.find(n).and_then(|at| body(at, VEHICLES, boxes).filter(|b| swishes(at, b)));
    Some(list.iter().filter_map(one).filter(|b| size(less(b.at, me.at)) < REACH).collect())
}

/// The vehicle the player is in: its address in the title.
pub(crate) fn rides(base: usize) -> Option<usize> {
    let rides = player_component(base, RIDES)?;
    let sits = peek::<u8>(rides.wrapping_add(IN_ONE.0))? & IN_ONE.1 != 0;
    sits.then(|| peek::<usize>(rides.wrapping_add(THAT))).flatten().filter(|v| *v != 0)
}

/// A vehicle whose bonnet or boot may be in reach of the player (fittings.rs): its id; the distance to the nearer one
/// of its two ends (m; 0: the player is in it); and its size relative to a car.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Near {
    pub of: u32,
    pub off: f32,
    pub large: f32,
}

/// Model dimensions of the vehicles near the player, as far as they have been read.
pub(crate) struct Boxes(Vec<Made>);

impl Boxes {
    pub(crate) const NEW: Self = Self(Vec::new());
}

/// The vehicles up to this distance from the player (m), the nearest first; or only the vehicle the player is in.
pub(crate) fn near(base: usize, boxes: &mut Boxes, within: f32) -> Vec<Near> {
    let Some((me, sits)) = myself(base, &mut boxes.0) else { return Vec::new() };
    if sits {
        return vec![Near { of: me.of, off: 0.0, large: me.large() }];
    }
    let ends = |b: &Body| [1.0, -1.0].map(|end| size(less(less(b.at, me.at), times(b.ahead, end * b.half[1])))).into_iter().fold(f32::MAX, f32::min);
    let all = around(base, &me, &mut boxes.0).unwrap_or_default();
    let mut all: Vec<Near> = all.iter().map(|b| Near { of: b.of, off: ends(b), large: b.large() }).filter(|n| n.off < within).collect();
    all.sort_by(|a, b| a.off.total_cmp(&b.off));
    all
}

/// Cosines: how far a vehicle may be to the side of the player's own direction, to be ahead of it (53 degrees), and how far off
/// its own direction the player's vehicle may be, to be met by its headlights (40 degrees).
const IS_AHEAD: f32 = 0.60;
const LOOKS_AT: f32 = 0.766;

/// Maximum distance of a vehicle that faces the player on foot (m).
const ON_FOOT: f32 = 40.0;

/// Whether `one` comes towards `me`, or stands with its front to it. `sits`: `me` is a vehicle, and `one` has to be ahead of it. On foot it
/// can be anywhere around the player, whose heading says little about where the player looks.
fn faces(me: &Body, one: &Body, sits: bool) -> bool {
    let to = less(one.at, me.at);
    let far = size(to);
    far > 0.5 && -dot(to, one.ahead) >= LOOKS_AT * far && if sits { dot(to, me.ahead) >= IS_AHEAD * far } else { far < ON_FOOT }
}

/// The ids of the vehicles that come towards the vehicle of the player, or that face the player on foot, and their distances (m), the nearest
/// first. For beams.rs.
pub(crate) fn facing(base: usize, boxes: &mut Boxes) -> Option<Vec<(u32, f32)>> {
    let (me, sits) = myself(base, &mut boxes.0)?;
    let all = around(base, &me, &mut boxes.0)?;
    let mut all: Vec<(u32, f32)> = all.iter().filter(|b| b.of != me.of && !b.flies && !b.bicycle && faces(&me, b, sits)).map(|b| (b.of, size(less(b.at, me.at)))).collect();
    all.sort_by(|a, b| a.1.total_cmp(&b.1));
    Some(all)
}

/// Interval between two checks: normally, and while a vehicle is approaching.
const EVERY: [Duration; 2] = [Duration::from_millis(100), Duration::from_millis(48)];
/// Minimum time between two checks on the title's clock (ms), which runs more slowly while the player selects a weapon.
const LEAST: u32 = 20;
/// Speed from which the player counts as driving, and below which the vehicle counts as stationary again (m/s).
const DRIVES: [f32; 2] = [3.5, 2.0];

/// Result of a native. None: the game does not have it.
fn asked(api: &Api, id: u64, cells: &[u64]) -> Option<[u64; 2]> {
    api.has(id).then(|| api.ask(id, cells))
}

/// Complete state of this module.
struct Watch {
    passes: Passes,
    close: nearby::Nearby,
    boxes: Vec<Made>,
    /// When the next check is due; when the last one was made, by the system's clock and by the title's; and game
    /// seconds per real second.
    due: Option<Instant>,
    looked: Option<(Instant, u32)>,
    rate: f32,
    /// Whether the vehicle the player is in is moving.
    goes: bool,
    /// Last check for a roof: id of the vehicle, time, and whether it has none.
    open: Option<(u32, Instant, bool)>,
    lines: u32,
    /// Number of failed attempts to read the vehicles. None: they have been read, and this has been logged.
    tries: Option<u32>,
    /// Whether nothing is reported at present.
    rests: bool,
}

impl Watch {
    const fn new() -> Self {
        Self { passes: Passes::new(), close: nearby::Nearby::NEW, boxes: Vec::new(), due: None, looked: None, rate: 1.0, goes: false, open: None, lines: 0, tries: Some(0), rests: false }
    }

    /// Stops the detection. `others`: strength of the swishes for other objects ([`Tells::others`]).
    fn rest(&mut self, others: f32) {
        self.looked = None;
        self.close = nearby::Nearby::NEW;
        self.passes = Passes { row: self.passes.row, next: self.passes.next, ..Passes::new() };
        self.rests = others == 0.0;
        tell(Tells { others, ..Tells::NOTHING });
    }

    /// The vehicles cannot be read. If this persists, for example with another version of the game, it is logged once.
    fn unknown(&mut self, drives: f32) {
        self.rest(if crate::title::driving() { drives } else { 0.0 });
        if let Some(tries) = &mut self.tries {
            *tries += 1;
            if *tries == 300 {
                tracing::info!("passing: the vehicles near the player are not read here");
            }
        }
    }

    /// `strong`: the strength as configured.
    fn look(&mut self, api: &Api, base: usize, strong: f32, now: Instant) {
        if self.due.is_some_and(|due| now < due) {
            return;
        }
        self.due = Some(now + EVERY[0]);
        let Some(((me, rides), at)) = myself(base, &mut self.boxes).zip(clock(base)) else { return self.unknown(strong) };
        if self.looked.is_some_and(|l| at.wrapping_sub(l.1) < LEAST) {
            return;
        }
        let pace = self.passes.me.filter(|m| m.body.of == me.of).map_or(0.0, |m| size(m.pace));
        self.goes = rides && pace > DRIVES[usize::from(self.goes)];
        // Not in a cutscene; and not indoors, where vehicles only pass behind a wall.
        let room = || asked(api, PLAYER_PED_ID, &[]).filter(|ped| *ped != [0; 2]).and_then(|ped| asked(api, INTERIOR, &ped)).is_some_and(|i| i[0] as u32 != 0);
        if asked(api, GAME_CAM, &[]).is_some_and(|c| c[0] & 0xFF == 0) || !rides && room() {
            return self.rest(0.0);
        }
        let Some(near) = around(base, &me, &mut self.boxes) else { return self.unknown(strong) };
        if self.tries.take().is_some() {
            tracing::info!("passing: the vehicles near the player are read");
        }
        if let Some((then, was)) = self.looked.replace((now, at)) {
            let (ours, its) = ((now - then).as_secs_f32(), at.wrapping_sub(was) as f32 / 1000.0);
            if ours < 2.0 && its < 2.0 {
                self.rate += ((its / ours).clamp(0.1, 1.5) - self.rate) * 0.5;
            }
        }
        let open = rides && self.open(api, me.of, now);
        let how = if !rides { How::OnFoot } else if self.goes { How::Drives { open } } else { How::Sits { open } };
        let turned = Some(()).filter(|_| !near.is_empty() || self.close.trains()).and_then(|_| crate::camera::turned(api));
        let right = turned.map_or(me.right(), |[_, heading]| [heading.to_radians().cos(), heading.to_radians().sin()]);
        // In a vehicle, the sides are those of the vehicle.
        let gust = self.close.look(&nearby::Look { base, now, at, rate: self.rate, me, rides, right: if rides { me.right() } else { right }, strong });
        let (mut tells, went) = self.passes.look(&Look { at, me, how, strength: strong, right, near }, now, self.rate);
        self.rests = false;
        self.due = Some(now + EVERY[usize::from(self.passes.comes || gust.is_some())]);
        if let Some(gust) = gust {
            // Beside a train, the second of two other vehicles is left out.
            let slot = tells.airs.iter().position(|a| a.is_none()).unwrap_or(MOST - 1);
            tells.airs[slot] = Some(gust);
            if let Some(known) = tells.known.iter_mut().find(|k| k.is_none()) {
                *known = Some([gust.nose, gust.tail]);
            }
        }
        tell(tells);
        if let Some(w) = went.filter(|_| crate::haptics::measure::ON && self.lines < 200) {
            self.lines += 1;
            let [wide, long, high] = [2.0 * w.body.half[0], 2.0 * w.body.half[1], w.body.high[1] - w.body.high[0]];
            tracing::info!(
                "passing: {how:?}: {:.1} m/s relative, {:.1} own, {:+.1} oncoming, {:.1} m away, {wide:.1} x {high:.1} x {long:.1} m, side {:+.1}, level {:.3}, passes in {:.2} s, effect {:.2} s",
                w.goes.fast, w.goes.own, w.goes.comes, w.goes.off, w.side, w.loud * strong, w.goes.tail - w.goes.nose, w.lasts
            );
        }
        if let How::Drives { .. } = how && crate::haptics::measure::ON && self.lines < 200 {
            for (goes, of, why) in self.passes.unfelt(how) {
                self.lines += 1;
                tracing::info!("passing: {how:?}: no effect ({why}): {:.1} m/s relative, {:.1} own, {:+.1} oncoming, {:.1} m away, size {:.1}", goes.fast, goes.own, goes.comes, goes.off, of.large());
            }
        }
    }

    /// Whether the player's vehicle has no roof. Checked every two seconds, as a convertible's roof can fold down.
    fn open(&mut self, api: &Api, of: u32, now: Instant) -> bool {
        match self.open {
            Some((was, then, open)) if was == of && now - then < Duration::from_secs(2) => open,
            _ => {
                let open = crate::top::seat(api).is_some_and(|seat| crate::top::bare(api, &seat));
                self.open = Some((of, now, open));
                open
            }
        }
    }
}

/// Called by the script each frame.
pub(crate) fn poll(api: &Api) {
    static WATCH: Mutex<Watch> = Mutex::new(Watch::new());
    let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    let (base, strong) = (crate::title::base(), crate::settings::haptics_passing());
    if base == 0 || !crate::haptics::plays() || !crate::haptics::is_new() || strong == 0.0 {
        if !watch.rests {
            watch.rest(0.0);
        }
        return;
    }
    let _timed = crate::cost::Timed::start(crate::cost::Site::Passing);
    watch.look(api, base, strong, Instant::now());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::tests::{Title, WHO};

    const CAR: [f32; 3] = [1.9, 1.5, 4.8];
    const LORRY: [f32; 3] = [2.6, 3.8, 12.0];
    const NORTH: Flat = [0.0, 1.0];
    const SOUTH: Flat = [0.0, -1.0];

    /// The player at the origin, facing north.
    fn pedestrian() -> Body {
        Body { of: 1, at: [0.0; 2], high: [-1.0, 0.9], ahead: NORTH, half: [0.25; 2], flies: false, bicycle: false }
    }

    /// A vehicle of this width, height and length (m), on the same ground as the player.
    fn one(of: u32, [wide, high, long]: [f32; 3], at: Flat, ahead: Flat) -> Body {
        Body { of, at, high: [-1.0, high - 1.0], ahead, half: [wide / 2.0, long / 2.0], flies: false, bicycle: false }
    }

    /// Only vehicles ahead of the player's own whose front points at it: oncoming ones, on either side of the road and in a bend. On foot
    /// all those nearby whose front points at the player.
    #[test]
    fn only_oncoming_headlights_meet_the_player() {
        let sees = |at: Flat, degrees: f32, sits: bool| {
            // The heading, clockwise from south: 0 comes straight towards the player.
            let a = degrees.to_radians();
            faces(&pedestrian(), &one(2, [1.9, 1.5, 4.6], at, [-a.sin(), -a.cos()]), sits)
        };
        let (is, on_foot) = (|at: Flat, degrees: f32| sees(at, degrees, true), |at: Flat, degrees: f32| sees(at, degrees, false));
        assert!(on_foot([0.0, 30.0], 0.0) && on_foot([0.0, -30.0], 180.0) && on_foot([-10.0, 0.0], -90.0));
        assert!(!on_foot([0.0, 60.0], 0.0) && !on_foot([0.0, 30.0], 180.0) && !on_foot([0.0, -30.0], 0.0) && !on_foot([-10.0, 0.0], 0.0), "too far away, or it faces another way");
        assert!(is([0.0, 60.0], 0.0) && is([-3.5, 40.0], 0.0) && is([3.5, 40.0], 0.0) && is([-4.0, 8.0], 0.0) && is([-20.0, 45.0], 0.0) && is([-20.0, 45.0], -35.0));
        assert!(!is([-3.5, 40.0], 180.0) && !is([-3.5, 40.0], 90.0) && !is([0.0, 60.0], 45.0), "it goes the same way, crosses, or turns off");
        assert!(!is([-3.5, -10.0], 0.0) && !is([-10.0, 5.0], 0.0) && !is([-10.0, 5.0], -60.0) && !is([0.0, 0.0], 0.0), "it is past the player, or beside");
    }

    /// Lateral distance between the player and the centre of a vehicle of width `wide` whose side is `by` metres away.
    fn off(wide: f32, by: f32) -> f32 {
        0.25 + by + wide / 2.0
    }

    fn near(a: f32, b: f32, by: f32) -> bool {
        (a - b).abs() < by
    }

    #[test]
    fn the_time_of_passing_is_predicted() {
        let x = off(1.9, 1.0);
        // From the front, on the player's right; from behind, on the left; and with the player walking towards it.
        let front = foreseen(&pedestrian(), [0.0; 2], &one(2, CAR, [x, 30.0], SOUTH), [0.0, -13.9]).unwrap();
        assert!(near(front.nose, 27.6 / 13.9, 1e-3) && near(front.tail, 32.4 / 13.9, 1e-3) && near(front.off, 1.0, 1e-4) && front.side == [1.0, 0.0] && front.way == SOUTH, "{front:?}");
        let behind = foreseen(&pedestrian(), [0.0; 2], &one(2, CAR, [-x, -30.0], NORTH), [0.0, 13.9]).unwrap();
        assert!(near(behind.nose, front.nose, 1e-4) && behind.side == [-1.0, 0.0] && behind.way == NORTH, "{behind:?}");
        let walks = foreseen(&pedestrian(), [0.0, 1.5], &one(2, CAR, [x, 30.0], SOUTH), [0.0, -13.9]).unwrap();
        assert!(near(walks.nose, 27.6 / 15.4, 1e-3) && near(walks.fast, 15.4, 1e-3) && near(walks.own, 13.9, 1e-3), "{walks:?}");
        // Of a vehicle at an angle, a corner is nearer than its side.
        let turned = foreseen(&pedestrian(), [0.0; 2], &one(2, CAR, [off(1.9, 3.0), 30.0], [0.6, -0.8]), [0.0, -13.9]).unwrap();
        assert!(near(turned.off, 3.0 + 0.95 - (0.95 * 0.8 + 2.4 * 0.6), 1e-3), "{turned:?}");
        // A parked vehicle passes only if the player moves. One that moves away counts as past.
        let parked = one(2, CAR, [x, 5.0], SOUTH);
        assert_eq!(foreseen(&pedestrian(), [0.0; 2], &parked, [0.0; 2]), None);
        assert!(foreseen(&pedestrian(), [0.0, 6.0], &parked, [0.0; 2]).is_some_and(|g| g.own == 0.0 && near(g.nose, 2.6 / 6.0, 1e-3)));
        assert!(foreseen(&pedestrian(), [0.0; 2], &one(2, CAR, [6.0, 30.0], [1.0, 0.0]), [10.0, 0.0]).is_some_and(|g| g.tail < 0.0 && g.off > 25.0));
        // None: it hits the player, off-centre or head-on; it is on a bridge; a velocity is not known. Aircraft are not
        // excluded by their height.
        assert_eq!(foreseen(&pedestrian(), [0.0; 2], &one(2, CAR, [0.3, 30.0], SOUTH), [0.0, -13.9]), None);
        assert_eq!(foreseen(&pedestrian(), [0.0; 2], &one(2, CAR, [0.0, 30.0], SOUTH), [0.0, -13.9]), None);
        let over = |by: f32, flies: bool| Body { high: [by, by + 2.0], flies, ..one(2, CAR, [x, 30.0], SOUTH) };
        assert_eq!(foreseen(&pedestrian(), [0.0; 2], &over(6.0, false), [0.0, -13.9]), None);
        assert!(foreseen(&pedestrian(), [0.0; 2], &over(6.0, true), [0.0, -40.0]).is_some_and(|g| near(g.off, 5.1f32.hypot(1.0), 1e-3)));
        assert_eq!(foreseen(&pedestrian(), [f32::NAN; 2], &parked, [0.0; 2]), None);
    }

    /// Haptic parameters of a vehicle that passes the player at `kmh`, with its side `by` metres away.
    fn strong(of: [f32; 3], kmh: f32, by: f32, how: How) -> Option<Felt> {
        let it = one(2, of, [off(of[0], by), 30.0], SOUTH);
        foreseen(&pedestrian(), [0.0; 2], &it, [0.0, -kmh / 3.6])?.felt(&it, how)
    }

    #[test]
    fn the_nearer_the_faster_and_the_larger_the_stronger() {
        let loud = |of, kmh, by| strong(of, kmh, by, How::OnFoot).map_or(0.0, |f| f.loud);
        assert!((1.0..1.06).contains(&(loud(CAR, 50.0, 0.9) / A_CAR.0)) && loud(CAR, 130.0, 0.9) == STRONGEST && loud(LORRY, 80.0, 1.3) == STRONGEST * (1.0 - REDUCED), "{} {}", loud(CAR, 50.0, 0.9), loud(LORRY, 80.0, 1.3));
        for (stronger, weaker) in [
            (loud(CAR, 50.0, 0.5), loud(CAR, 50.0, 0.9)), (loud(CAR, 50.0, 0.9), loud(CAR, 50.0, 1.2)), (loud(CAR, 80.0, 1.2), loud(CAR, 50.0, 1.2)),
            (loud(LORRY, 50.0, 1.2), loud(CAR, 50.0, 1.2)), (loud(CAR, 50.0, 1.0), loud([0.8, 1.4, 2.1], 50.0, 1.0)), (loud(LORRY, 80.0, 1.6), 0.0),
        ] {
            assert!(stronger > 1.08 * weaker, "{stronger} {weaker}");
        }
        // A slow or stationary vehicle has no effect. The effect decreases gradually with the distance.
        assert_eq!([loud(CAR, 20.0, 1.0), loud(CAR, 0.0, 1.0)], [0.0; 2]);
        let far: Vec<f32> = (8..15).map(|part| loud(CAR, 90.0, 0.1 * part as f32)).collect();
        assert!(far[2] > 0.25 && far[4] > 0.15 && far[6] == 0.0 && far.windows(2).all(|w| w[1] <= w[0]) && far[..6].windows(2).all(|w| w[1] > 0.55 * w[0]), "{far:?}");
        // A bus at 200 km/h directly beside the player does not exceed the maximum level.
        assert!(loud([2.6, 3.3, 12.0], 200.0, 0.0) <= STRONGEST);
    }

    /// Distance up to which vehicles are felt on foot: cars, pickups, vans and motorcycles less than 1.4 m, lorries, buses
    /// and semi-trailers less than 1.9 m; bicycles never. An aircraft is felt from further away.
    #[test]
    fn only_heavy_vehicles_are_felt_from_further_away() {
        let felt = |of, by| strong(of, 60.0, by, How::OnFoot);
        const PICKUP: [f32; 3] = [2.5, 2.0, 6.0];
        const VAN: [f32; 3] = [2.6, 2.7, 6.4];
        const MOTORCYCLE: [f32; 3] = [0.8, 1.4, 2.1];
        for light in [CAR, PICKUP, VAN, MOTORCYCLE] {
            assert!(felt(light, 1.1).is_some() && felt(light, 1.4).is_none() && felt(light, 3.0).is_none(), "{light:?}");
        }
        for heavy in [LORRY, [3.4, 4.4, 9.1], [2.6, 3.3, 11.0], [3.5, 1.9, 12.4]] {
            let (near, far) = (felt(heavy, 1.0).unwrap(), felt(heavy, 1.65).unwrap());
            assert!(far.loud < 0.8 * near.loud && felt(heavy, 1.9).is_none() && felt(heavy, 4.0).is_none(), "{heavy:?}");
        }
        let passes = |of: Body, how: How| foreseen(&pedestrian(), [0.0; 2], &of, [0.0, -12.0]).unwrap().felt(&of, how);
        let bicycle = Body { bicycle: true, ..one(2, [0.6, 1.8, 1.8], [off(0.6, 0.5), 30.0], SOUTH) };
        assert!([How::OnFoot, How::Sits { open: true }, How::Drives { open: true }].iter().all(|how| passes(bicycle, *how).is_none()));
        assert!(passes(Body { bicycle: false, ..bicycle }, How::OnFoot).is_some());
        let helicopter = Body { flies: true, ..one(2, [2.5, 3.0, 12.0], [off(2.5, 8.0), 60.0], SOUTH) };
        assert!(foreseen(&pedestrian(), [0.0; 2], &helicopter, [0.0, -40.0]).unwrap().felt(&helicopter, How::OnFoot).is_some());
    }

    /// The centre frequency falls while the vehicle passes, the more the faster it is. It is lower for a large vehicle,
    /// which also adds a push of air.
    #[test]
    fn the_frequency_falls_while_a_vehicle_passes() {
        let of = |it, kmh, by| strong(it, kmh, by, How::OnFoot).unwrap();
        let [car, fast, moped, lorry] = [of(CAR, 50.0, 1.0), of(CAR, 144.0, 1.0), of([0.7, 1.6, 2.0], 50.0, 1.0), of(LORRY, 80.0, 1.0)];
        let ratio = |f: &Felt| f.hz[0] / f.hz[1];
        assert!((1.25..1.32).contains(&ratio(&car)) && (1.50..1.54).contains(&ratio(&fast)) && (250.0..265.0).contains(&fast.hz[0]) && (165.0..175.0).contains(&fast.hz[1]), "{car:?} {fast:?}");
        assert!(moped.hz[1] > car.hz[1] && moped.hz[0] < 275.0 && lorry.hz[0] < 0.95 * car.hz[0] && lorry.hz[1] > 140.0, "{moped:?} {lorry:?}");
        assert!(lorry.push == PUSH && [car, fast, moped].iter().all(|f| f.push == 0.0));
    }

    /// Duration of the swish: 0.18 to 0.30 s while driving, and up to 0.50 s for a stationary player. It rises within 75 to
    /// 110 ms, decays for longer, and has its peak while the vehicle is beside the player.
    #[test]
    fn the_duration_depends_on_the_time_in_which_a_vehicle_passes() {
        let on_foot = |all: [([f32; 3], f32, f32); 5]| all.map(|(of, kmh, by)| (strong(of, kmh, by, How::OnFoot).unwrap(), of[2] / (kmh / 3.6)));
        let foot = on_foot([(CAR, 25.0, 0.5), (CAR, 40.0, 0.5), (CAR, 50.0, 1.2), (CAR, 90.0, 1.0), (CAR, 130.0, 1.0)]);
        let lorries = on_foot([(LORRY, 30.0, 0.5), (LORRY, 45.0, 1.0), (LORRY, 60.0, 1.0), (LORRY, 60.0, 1.5), (LORRY, 90.0, 1.5)]);
        let driving = [(CAR, 30.0, -20.0), (CAR, 14.0, -12.0), (CAR, 18.0, 0.0), (LORRY, 25.0, -20.0), (LORRY, 14.0, -5.0)].map(|(of, mine, its)| (beside(of, mine, its, 0.4, false).unwrap(), of[2] / (mine - its)));
        for (longest, all) in [(LONGEST[1], foot), (LONGEST[1], lorries), (LONGEST[0], driving)] {
            for (f, passes) in &all {
                let (rise, decay) = (f.rises[0] + f.top, f.ends[0] - f.top - LATER);
                assert!((0.179..longest + 0.001).contains(&(rise + decay)) && (0.075..0.111).contains(&rise) && decay > 1.3 * rise && f.top <= 0.5 * passes + 1e-4 && f.top <= TOP, "{f:?}");
                // With little room it is shorter.
                assert!(near(f.rises[1] + f.top, SHORTEST[0], 1e-4) && near(f.ends[1] - f.top - LATER, SHORTEST[1], 1e-4), "{f:?}");
            }
            let lasts = all.each_ref().map(|(f, _)| f.rises[0] + f.ends[0] - LATER);
            assert!(near(lasts.into_iter().fold(0.0, f32::max), longest, 1e-3) && lasts.into_iter().fold(1.0, f32::min) < longest - 0.1, "{lasts:?}");
        }
    }

    /// In a stationary vehicle, only close and fast vehicles are felt: more strongly in an open one, and slightly weaker
    /// and at a lower frequency in a closed one.
    #[test]
    fn in_a_stationary_vehicle_only_close_and_fast_ones_are_felt() {
        let sits = |of, kmh, by, open| strong(of, kmh, by, How::Sits { open });
        let [foot, open, closed] = [strong(CAR, 60.0, 0.5, How::OnFoot), sits(CAR, 60.0, 0.5, true), sits(CAR, 60.0, 0.5, false)].map(Option::unwrap);
        assert!(near(open.loud, OPEN * foot.loud, 1e-6) && open.hz == foot.hz && near(closed.loud, INSIDE.0 * foot.loud, 1e-6) && near(closed.hz[0], INSIDE.1 * foot.hz[0], 1e-3));
        assert_eq!([sits(CAR, 60.0, 1.5, false), sits(CAR, 28.0, 0.5, false), sits(LORRY, 90.0, 2.7, true)], [None; 3]);
        assert!(sits(CAR, 60.0, 1.2, false).unwrap().loud < 0.9 * closed.loud && sits(LORRY, 80.0, 1.5, false).unwrap().loud > 0.8 * closed.loud);
    }

    /// Haptic parameters while the player drives north at `mine` m/s: a vehicle in the next lane, with its side `by`
    /// metres away, moves north at `its` m/s (negative: oncoming).
    fn beside(of: [f32; 3], mine: f32, its: f32, by: f32, open: bool) -> Option<Felt> {
        let own = Body { of: 1, ..one(1, CAR, [0.0; 2], NORTH) };
        let ahead = 40.0 * (mine - its).signum();
        let it = one(2, of, [0.95 + by + of[0] / 2.0, ahead], if its < 0.0 { SOUTH } else { NORTH });
        foreseen(&own, [0.0, mine], &it, [0.0, its])?.felt(&it, How::Drives { open })
    }

    /// While driving, the wind of a vehicle is felt most strongly if it is oncoming, close and fast. A car in the next lane is not felt, a lorry is.
    #[test]
    fn an_oncoming_vehicle_is_felt_most_strongly_while_driving() {
        let loud = |of, mine, its, by| beside(of, mine, its, by, false).map_or(0.0, |f| f.loud);
        let [grazes, close, lorry] = [loud(CAR, 25.0, -15.0, 0.2), loud(CAR, 25.0, -15.0, 0.7), loud(LORRY, 25.0, -15.0, 1.5)];
        assert!(near(grazes, DRIVING, 0.02) && (0.45..0.55).contains(&(close / DRIVING)) && near(lorry, 0.5 * DRIVING * (1.0 - REDUCED), 0.005), "{grazes} {close} {lorry}");
        // At 50 km/h in a town it is hardly weaker; a parked vehicle, and one that overtakes the player, are at most half as strong. No effect: a
        // slow vehicle, a car in the next lane, a lorry beyond it, and a parked one at less than 65 km/h.
        let [town, parked, overtakes] = [loud(CAR, 14.0, -12.0, 0.7), loud(CAR, 25.0, 0.0, 0.5), loud(CAR, 18.0, 33.0, 0.5)];
        assert!(town > 0.80 * close && parked < 0.5 * grazes && overtakes < 0.8 * parked && overtakes >= FAINTEST, "{town} {parked} {overtakes}");
        assert_eq!([loud(CAR, 12.0, 24.0, 0.5), loud(CAR, 25.0, -15.0, 0.9), loud(CAR, 25.0, -15.0, 1.6), loud(LORRY, 25.0, -15.0, 2.0), loud(CAR, 17.0, 0.0, 0.5)], [0.0; 5]);
        // One that is almost touched is felt at any speed at which it passes.
        assert!([loud(CAR, 12.0, 24.0, 0.3), loud(CAR, 8.0, 0.0, 0.3), loud(LORRY, 10.0, 0.0, 0.7)].iter().all(|x| *x >= TOUCHING_LEAST * (1.0 - REDUCED)) && loud(CAR, 5.0, 0.0, 0.3) == 0.0);
        assert!(near(beside(CAR, 25.0, -15.0, 0.4, true).unwrap().loud, DRIVING_OPEN * loud(CAR, 25.0, -15.0, 0.4), 1e-6));
    }

    /// A vehicle that the player overtakes is only felt very close to it, and more weakly at a small relative speed.
    #[test]
    fn a_vehicle_that_is_overtaken_is_only_felt_very_closely() {
        let of = |it, mine, its, by| beside(it, mine, its, by, false).map_or(0.0, |f| f.loud);
        let loud = |mine, its, by| of(CAR, mine, its, by);
        let [slow, faster, fast] = [21.0, 27.0, 40.0].map(|mine| loud(mine, 15.0, 0.2));
        assert!(near(fast, OVERTAKEN, 0.01) && (0.7..0.85).contains(&(faster / fast)) && (0.5..0.6).contains(&(slow / fast)), "{slow} {faster} {fast}");
        assert!((0.4..0.6).contains(&(loud(40.0, 15.0, 0.5) / fast)) && loud(40.0, 15.0, 0.3) > 0.99 * fast);
        // In the next lane; in a queue; and at nearly the same speed. A lorry is felt from twice as far away.
        assert_eq!([loud(40.0, 15.0, 0.7), loud(40.0, 15.0, 1.6), loud(6.0, 2.5, 0.2), loud(24.5, 20.0, 0.2)], [0.0; 4]);
        assert!(of(LORRY, 40.0, 15.0, 1.0) > 0.0 && of(LORRY, 40.0, 15.0, 1.4) == 0.0);
    }

    /// The reports while these vehicles pass the player, with 20 checks per second: time since the start (s), and what
    /// is reported. Each vehicle: id, dimensions, position at the start, and velocity, which is also its heading.
    fn goes_by(passes: &mut Passes, how: How, start: Instant, seconds: f32, all: &[(u32, [f32; 3], Flat, Flat)]) -> (Vec<(f32, [Option<Air>; MOST])>, Vec<Went>) {
        let (mut told, mut went, clock) = (Vec::new(), Vec::new(), passes.last.map_or(5000, |l| l + 50));
        for n in 0..(seconds * 20.0) as u32 {
            let t = n as f32 / 20.0;
            let near = all.iter().map(|&(of, wide, at, pace)| one(of, wide, [at[0] + pace[0] * t, at[1] + pace[1] * t], times(pace, 1.0 / size(pace)))).collect();
            let look = Look { at: clock + 50 * n, me: pedestrian(), how, strength: 1.0, right: [1.0, 0.0], near };
            let (tells, by) = passes.look(&look, start + Duration::from_secs_f32(t), 1.0);
            told.push((t, tells.airs));
            went.extend(by);
        }
        (told, went)
    }

    #[test]
    fn a_vehicle_is_reported_in_time_and_until_it_has_passed() {
        let (start, x) = (Instant::now(), off(1.9, 1.0));
        let (told, went) = goes_by(&mut Passes::new(), How::OnFoot, start, 5.0, &[(2, CAR, [x, 27.8], [0.0, -13.9])]);
        let (nose, s) = ((27.8 - 2.4) / 13.9, |at: Instant| (at - start).as_secs_f32());
        let airs: Vec<(f32, Air)> = told.iter().filter_map(|t| Some((t.0, t.1[0]?))).collect();
        assert!(airs.iter().all(|(_, a)| near(s(a.nose), nose, 0.002) && near(s(a.tail) - s(a.nose), 4.8 / 13.9, 0.002)), "{airs:?}");
        let (from, to) = (s(airs[0].1.from), s(airs[0].1.to));
        assert!(airs.iter().all(|(_, a)| near(s(a.from), from, 0.002) && near(s(a.to), to, 0.002)) && (0.04..0.06).contains(&(nose - from)) && (0.25..0.32).contains(&(to - nose)), "{from} {nose} {to}");
        assert!(airs[0].0 < from - 0.1 && airs.last().unwrap().0 > to - 0.06 && airs.last().unwrap().0 < to && told.iter().all(|t| t.1[1].is_none()));
        assert!(went.len() == 1 && near(went[0].side, 1.0, 1e-6) && near(went[0].loud, airs[0].1.loud, 1e-3) && airs.windows(2).all(|w| w[1].0 - w[0].0 < 0.06), "all the time, and it went by once: {went:?}");
    }

    #[test]
    fn a_passing_vehicle_moves_from_hand_to_hand_as_seen() {
        let air = |right: Flat, at: Flat, pace: Flat, how: How| {
            let look = |t: f32, n: u32| Look { at: 100 + 50 * n, me: pedestrian(), how, strength: 1.0, right, near: vec![one(2, CAR, [at[0] + pace[0] * t, at[1] + pace[1] * t], times(pace, 1.0 / size(pace)))] };
            let (mut passes, now) = (Passes::new(), Instant::now());
            passes.look(&look(0.0, 0), now, 1.0);
            passes.look(&look(0.05, 1), now, 1.0).0.airs[0].unwrap()
        };
        let east: Flat = [1.0, 0.0];
        // From left to right in front of the player; the same while looking in the opposite direction; and along the
        // road on the right.
        let across = |right| { let a = air(right, [-6.0, 2.5], [14.0, 0.0], How::OnFoot); (a.side.round(), a.goes.round()) };
        assert_eq!((across(east), across([-1.0, 0.0])), ((0.0, 1.0), (0.0, -1.0)));
        let along = |how, right: f32| { let a = air(east, [right, 6.0], [0.0, -24.0], how); (a.side, a.goes) };
        assert_eq!((along(How::OnFoot, 2.5), along(How::Drives { open: false }, 1.6)), ((1.0, 0.0), (1.0, 0.0)));
    }

    /// The vehicles that were felt, in the order of their arrival: id, and start and end of the swish (s since the
    /// start) as last reported.
    fn swishes(told: &[(f32, [Option<Air>; MOST])], start: Instant) -> Vec<(u32, [f32; 2])> {
        let mut all: Vec<(u32, [f32; 2])> = Vec::new();
        let s = |at: Instant| if at >= start { (at - start).as_secs_f32() } else { -(start - at).as_secs_f32() };
        for (t, airs) in told {
            for air in airs.iter().flatten() {
                match all.iter_mut().find(|a| a.0 == air.of) {
                    // A start in the past is not changed any more.
                    Some(was) => was.1 = [if was.1[0] <= *t { was.1[0] } else { s(air.from) }, s(air.to)],
                    None => all.push((air.of, [s(air.from), s(air.to)])),
                }
            }
        }
        // Vehicles that were reported, but dropped before their swish began, are removed.
        let last = told.last().unwrap().0;
        all.retain(|a| { let t = told.iter().rev().find(|t| t.1.iter().flatten().any(|air| air.of == a.0)).unwrap().0; a.1[0] <= t || t >= last });
        all
    }

    fn gaps(all: &[(u32, [f32; 2])]) -> Vec<f32> {
        all.windows(2).map(|w| w[1].1[0] - w[0].1[1]).collect()
    }

    /// Fifteen cars, one per second: separate swishes at their own level, with silence between them; after the first
    /// ones, some are left out. A lorry among them is not affected.
    #[test]
    fn a_row_of_them_is_separate_swishes_and_gets_thinner() {
        let (x, start) = (off(1.9, 0.9), Instant::now());
        let mut row: Vec<_> = (0..15u8).map(|i| (10 + u32::from(i), CAR, [x, 30.0 + 13.9 * f32::from(i)], [0.0, -13.9])).collect();
        let mut passes = Passes::new();
        let (told, went) = goes_by(&mut passes, How::OnFoot, start, 18.0, &row);
        let felt = swishes(&told, start);
        assert_eq!(felt.iter().map(|f| f.0).collect::<Vec<_>>()[..5], [10, 11, 12, 13, 14]);
        assert!((8..=11).contains(&felt.len()) && went.len() == felt.len() && went.iter().all(|w| near(w.loud, went[0].loud, 1e-3)), "{felt:?}");
        let gaps_ = gaps(&felt);
        assert!(gaps_.iter().all(|g| *g > GAP[0] - 0.005) && gaps_[5..].iter().sum::<f32>() / (gaps_.len() - 5) as f32 > 2.0 * gaps_[..4].iter().sum::<f32>() / 4.0, "{gaps_:?}");
        // The third one from the end is a lorry: it is felt, regardless of the vehicles before it.
        row[12] = (50, LORRY, [off(2.6, 1.0), 30.0 + 13.9 * 12.0], [0.0, -13.9]);
        let (told, _) = goes_by(&mut Passes::new(), How::OnFoot, start, 18.0, &row);
        assert!(swishes(&told, start).iter().any(|f| f.0 == 50) && gaps(&swishes(&told, start)).iter().all(|g| *g > GAP[0] - 0.005));
        // After 10 s the row no longer counts. The level follows the configured strength.
        let look = |t: f32, n: u32| Look { at: 90_000 + 50 * n, me: pedestrian(), how: How::OnFoot, strength: 0.5, right: [1.0, 0.0], near: vec![one(99, CAR, [x, 7.0 - 13.9 * t], SOUTH)] };
        passes.look(&look(0.0, 0), Instant::now(), 1.0);
        assert!(near(passes.look(&look(0.05, 1), Instant::now(), 1.0).0.airs[0].unwrap().loud, 0.5 * A_CAR.0, 0.005));
    }

    #[test]
    fn a_trailer_goes_by_with_what_pulls_it() {
        let (y, start) = (off(2.6, 1.0), Instant::now());
        let (cab, trailer) = ((2, [2.6, 3.4, 6.0], [y, 40.0], [0.0, -22.0]), (3, LORRY, [y, 49.5], [0.0, -22.0]));
        let (told, went) = goes_by(&mut Passes::new(), How::OnFoot, start, 4.0, &[trailer, cab]);
        assert!(went.len() == 1 && near(went[0].goes.tail - went[0].goes.nose, 18.5 / 22.0, 0.01), "{went:?}");
        assert!(told.iter().all(|t| t.1[1].is_none()) && swishes(&told, start).len() == 1);
        // A car at a distance of 4 m behind it is not a trailer.
        let (_, went) = goes_by(&mut Passes::new(), How::OnFoot, start, 6.0, &[cab, (4, CAR, [off(1.9, 0.9), 40.0 + 3.0 + 4.0 + 2.4], [0.0, -22.0])]);
        assert!(went.len() == 2 && near(went[0].goes.tail - went[0].goes.nose, 6.0 / 22.0, 0.01), "{went:?}");
    }

    /// Two lanes: if two vehicles are too close to each other, only the stronger one is felt.
    #[test]
    fn the_stronger_of_two_is_felt() {
        let start = Instant::now();
        // The front of the lorry is beside the player after 1.55 s.
        let lorry = (3, LORRY, [off(2.6, 1.2), 40.0], [0.0, -22.0]);
        let felt = |others: &[(u32, [f32; 3], Flat, Flat)]| {
            let all: Vec<_> = [lorry].iter().chain(others).copied().collect();
            let (told, went) = goes_by(&mut Passes::new(), How::OnFoot, start, 7.0, &all);
            let felt = swishes(&told, start);
            assert!(gaps(&felt).iter().all(|g| *g > GAP[0] - 0.005) && went.len() == felt.len(), "{felt:?}");
            felt.iter().map(|f| f.0).collect::<Vec<_>>()
        };
        // A moped on the other side; its front arrives this many seconds after that of the lorry.
        let moped = |later: f32| (4, [0.7, 1.6, 1.9], [-off(0.7, 0.9), 0.95 + 14.0 * (1.55 + later)], [0.0, -14.0]);
        assert_eq!([0.0, -0.35, 0.6, -1.2, 2.0].map(|later| felt(&[moped(later)])), [vec![3], vec![3], vec![3, 4], vec![4, 3], vec![3, 4]]);
        // A distant and a close car almost at the same time, both well after the lorry.
        let car = |of: u32, by: f32, later: f32| (of, CAR, [if of % 2 == 0 { -off(1.9, by) } else { off(1.9, by) }, 2.4 + 20.0 * (1.55 + later)], [0.0, -20.0]);
        assert_eq!(felt(&[car(6, 1.2, 2.0), car(7, 0.8, 2.2)]), [3, 7]);
        assert_eq!(felt(&[car(6, 0.5, 2.0), car(7, 1.2, 2.1)]), [3, 6]);
    }

    /// The reports and the vehicles that are felt while the player drives north at `mine` m/s, with 20 checks per second.
    /// `near`: the vehicles near the player at a time (s).
    fn drives(mine: f32, seconds: f32, start: Instant, near: impl Fn(f32) -> Vec<Body>) -> (Vec<(f32, [Option<Air>; MOST])>, Vec<Went>, Passes) {
        let (mut passes, mut told, mut went) = (Passes::new(), Vec::new(), Vec::new());
        for n in 0..(seconds * 20.0) as u32 {
            let t = n as f32 / 20.0;
            let me = Body { at: [0.0, mine * t], ..one(1, CAR, [0.0; 2], NORTH) };
            let near = near(t).into_iter().filter(|b| size(less(b.at, me.at)) < REACH).collect();
            let look = Look { at: 5000 + 50 * n, me, how: How::Drives { open: false }, strength: 1.0, right: [1.0, 0.0], near };
            let (tells, by) = passes.look(&look, start + Duration::from_secs_f32(t), 1.0);
            // While driving, each vehicle beside the player is known, whether it is felt or not: the title plays its hiss
            // for each of them.
            let beside = look.near.iter().find(|b| n > 1 && (b.at[1] - b.half[1] - look.me.at[1]).abs() < 0.5 && b.at[0].abs() < 4.0);
            assert!(tells.others == 1.0 && beside.is_none_or(|_| tells.known.iter().flatten().any(|k| k[0].saturating_duration_since(start).abs_diff(Duration::from_secs_f32(t)) < Duration::from_millis(80))), "{t}");
            told.push((t, tells.airs));
            went.extend(by);
        }
        (told, went, passes)
    }

    /// A row of parked cars, bumper to bumper, is not taken for one long vehicle: at 72 km/h it is a few separate weak
    /// swishes, which get fewer; at 45 km/h it has no effect.
    #[test]
    fn a_row_of_parked_cars_is_a_few_separate_swishes() {
        let row: Vec<Body> = (0..50u8).map(|i| one(10 + u32::from(i), CAR, [2.4, 40.0 + 5.6 * f32::from(i)], NORTH)).collect();
        let start = Instant::now();
        let (told, went, _) = drives(20.0, 15.0, start, |_| row.clone());
        let felt = swishes(&told, start);
        assert!((5..=8).contains(&felt.len()) && went.len() == felt.len() && went.iter().all(|w| w.lasts < 0.33 && w.loud < 0.50 * DRIVING), "{felt:?}");
        assert!(felt.iter().all(|f| f.1[1] - f.1[0] < 0.33) && gaps(&felt).iter().all(|g| *g > PARKED_GAP - 0.005), "{felt:?}");
        let (told, went, _) = drives(12.5, 15.0, start, |_| row.clone());
        assert!(went.is_empty() && told.iter().all(|t| t.1 == [None; MOST]));
        // An oncoming car beside the row is felt at its full level, whenever it arrives.
        for later in 0..8u8 {
            let its = |t: f32| one(99, CAR, [-2.4, 200.0 + 3.0 * f32::from(later) - 15.0 * t], SOUTH);
            let (told, went, _) = drives(20.0, 9.0, start, |t| row.iter().copied().chain([its(t)]).collect());
            assert!(went.iter().any(|w| w.body.of == 99 && w.loud > 0.65 * DRIVING) && gaps(&swishes(&told, start)).iter().all(|g| *g > GAP[0] - 0.005), "{later}: {went:?}");
        }
    }

    /// Each vehicle that the player overtakes is one short swish, at the moment when both are side by side.
    #[test]
    fn overtaking_is_one_swish_for_each_vehicle() {
        let start = Instant::now();
        // 8 m/s faster than a car, whose rear is 20 m ahead of the player's centre: both are side by side after 2.8 s.
        let car = |t: f32| vec![one(10, CAR, [-2.3, 22.4 + 15.0 * t], NORTH)];
        let (told, went, _) = drives(23.0, 6.0, start, car);
        let felt = swishes(&told, start);
        assert!(felt.len() == 1 && went.len() == 1 && went[0].side < 0.0 && felt[0].1[0] < 2.8 && felt[0].1[1] > 2.8 && felt[0].1[1] - felt[0].1[0] < 0.33, "{felt:?}");
        // The player comes up beside it and stays there: at first 8 m/s faster, and as fast as soon as its rear has fallen
        // behind the player's centre.
        let own = |t: f32| if t < 2.6 { 15.0 * t } else { 15.0 * 2.6 + 23.0 * (t - 2.6) };
        let (_, went, _) = drives(23.0, 8.0, start, |t| vec![one(10, CAR, [-2.3, 22.4 + own(t)], NORTH)]);
        assert!(went.is_empty(), "{went:?}");
    }

    /// A lane of slower vehicles, half a metre beside the player and 10 m apart: a swish every six seconds, the first at once. An
    /// oncoming vehicle is felt in between. In a lane that the player almost touches each of them is felt.
    #[test]
    fn dense_traffic_that_is_overtaken_is_a_few_swishes() {
        let start = Instant::now();
        let lane = |x: f32, t: f32| -> Vec<Body> { (0..80u8).map(|i| one(10 + u32::from(i), CAR, [x, 25.0 + 10.0 * f32::from(i) + 13.0 * t], NORTH)).collect() };
        let (told, went, _) = drives(25.0, 60.0, start, |t| lane(2.4, t));
        let felt = swishes(&told, start);
        assert!((8..=11).contains(&felt.len()) && went.len() == felt.len() && felt[0].0 == 10 && gaps(&felt).iter().all(|g| *g > 5.4), "{felt:?}");
        let (_, went, _) = drives(25.0, 20.0, start, |t| lane(2.4, t).into_iter().take(40).chain([one(99, CAR, [-2.3, 380.0 - 15.0 * t], SOUTH)]).collect());
        assert!(went.iter().any(|w| w.body.of == 99 && w.loud > 0.60 * DRIVING) && went.len() >= 3, "{went:?}");
        let (_, went, _) = drives(25.0, 20.0, start, |t| lane(2.0, t));
        assert!((22..=25).contains(&went.len()) && went.iter().all(|w| w.loud >= TOUCHING_LEAST * (1.0 - REDUCED)), "{} of 24", went.len());
    }

    /// A vehicle that the player only just misses is felt even if it is known no sooner than it is beside the player, at a low speed, and right after
    /// another one.
    #[test]
    fn one_that_is_almost_touched_is_always_felt() {
        let start = Instant::now();
        // The player steers towards it at the last moment.
        for late in [-0.4, 0.0, 0.05, 0.12] {
            let (mut passes, mut went) = (Passes::new(), Vec::new());
            for n in 0..80u32 {
                // Both are 4.8 m long, and come closer to each other by 40 m/s: the fronts are side by side after 2 s.
                let t = n as f32 / 20.0;
                let near = ((t - 2.0 - late) / 0.2 + 1.0).clamp(0.0, 1.0);
                let its = one(10, CAR, [-3.4 + 1.3 * near, 4.8 + 80.0 - 20.0 * t], SOUTH);
                let look = Look { at: 5000 + 50 * n, me: one(1, CAR, [0.0, 20.0 * t], NORTH), how: How::Drives { open: false }, strength: 1.0, right: [1.0, 0.0], near: vec![its] };
                went.extend(passes.look(&look, start + Duration::from_secs_f32(t), 1.0).1);
            }
            assert_eq!(went.len(), 1, "beside the player {late} s after its front");
        }
        let (told, went, _) = drives(12.0, 8.0, start, |t| vec![one(10, CAR, [2.1, 25.0 + 4.0 * t], NORTH), one(11, CAR, [-2.1, 31.0 + 4.0 * t], NORTH)]);
        let felt = swishes(&told, start);
        assert!(went.len() == 2 && felt.len() == 2, "on both sides: {felt:?}");
        let (_, far, _) = drives(12.0, 8.0, start, |t| vec![one(10, CAR, [2.7, 25.0 + 4.0 * t], NORTH)]);
        assert!(far.is_empty(), "0.8 m away");
    }

    /// Oncoming traffic on a narrow road, closing speed 40 m/s, one car every 0.6 s for 12 s: single swishes of at most 0.32 s with more than a
    /// second of silence between them. A single vehicle later has its full level.
    #[test]
    fn dense_oncoming_traffic_remains_separate_swishes() {
        let start = Instant::now();
        let (told, _, mut passes) = drives(20.0, 20.0, start, |t| {
            (0..21u8).map(|i| one(10 + u32::from(i), CAR, [-(0.95 + 0.5 + 0.95), 60.0 + 24.0 * f32::from(i) + if i == 20 { 160.0 } else { 0.0 } - 20.0 * t], SOUTH)).collect()
        });
        let felt = swishes(&told, start);
        let level = |of: u32| told.iter().flat_map(|t| t.1.into_iter().flatten()).find(|a| a.of == of).unwrap().loud;
        let levels: Vec<f32> = felt.iter().map(|f| level(f.0)).collect();
        assert!((6..=9).contains(&felt.len()) && felt[0].0 == 10 && felt.last().unwrap().0 == 30, "{felt:?}");
        assert!(gaps(&felt).iter().all(|g| *g > ONCOMING_GAP - 0.005) && felt.iter().all(|f| f.1[1] - f.1[0] < 0.32) && felt.iter().map(|f| f.1[1] - f.1[0]).sum::<f32>() < 0.3 * 12.0, "{felt:?}");
        assert!(levels.iter().all(|l| *l > 0.79 * levels[0]) && levels[2] < 0.95 * levels[0] && near(*levels.last().unwrap(), levels[0], 1e-3), "{levels:?}");
        assert!(passes.unfelt(How::Drives { open: false }).is_empty(), "none is beside the player");
    }

    /// From the geometry to the signal: strength in the nearer hand in dB above the perception threshold (haptics/felt.rs),
    /// and the difference to the other hand. Less than 5% of the energy of a car is below 120 Hz.
    #[test]
    fn the_signal_of_each_situation_has_its_intended_strength() {
        use crate::haptics::passing::tests::{generate, strength};
        let start = Instant::now();
        let of = |told: Vec<(f32, [Option<Air>; MOST])>, seconds: f32| {
            let all: Vec<[(f32, f32); 2]> = (1..16).map(|seed| { let one = generate(&told, start, seconds, seed); [strength(&one, 0), strength(&one, 1)] }).collect();
            let mean = |of: &dyn Fn(&[(f32, f32); 2]) -> f32| all.iter().map(of).sum::<f32>() / all.len() as f32;
            (mean(&|a| a[0].0), mean(&|a| a[0].0 - a[1].0), mean(&|a| a[0].1))
        };
        // On the player's left. The vehicle arrives after about one second.
        let stands = |it: [f32; 3], kmh: f32, by: f32, how: How| {
            let side = if let How::OnFoot = how { off(it[0], by) } else { 0.95 + by + it[0] / 2.0 };
            let me = if let How::OnFoot = how { pedestrian() } else { one(1, CAR, [0.0; 2], NORTH) };
            let mut passes = Passes::new();
            let look = |n: u32| Look { at: 5000 + 50 * n, me, how, strength: 1.0, right: [1.0, 0.0], near: vec![one(2, it, [-side, it[2] / 2.0 + kmh / 3.6 * (1.0 - n as f32 / 20.0)], SOUTH)] };
            of((0..40).map(|n| (n as f32 / 20.0, passes.look(&look(n), start + Duration::from_secs_f32(n as f32 / 20.0), 1.0).0.airs)).collect(), 2.0)
        };
        let goes = |it: [f32; 3], mine: f32, its: f32, by: f32| of(drives(mine, 2.0, start, |t| vec![one(2, it, [-(0.95 + by + it[0] / 2.0), it[2] / 2.0 + (mine - its) + its * t], if its < 0.0 { SOUTH } else { NORTH })]).0, 2.0);
        let closed = How::Sits { open: false };
        for (name, (db, less, low), from, to) in [
            ("driving, oncoming car, 40 m/s, 0.5 m", goes(CAR, 25.0, -15.0, 0.5), 32.5, 35.0),
            ("driving, oncoming car, 40 m/s, 0.75 m", goes(CAR, 25.0, -15.0, 0.75), 23.0, 28.5),
            ("driving, oncoming car, 26 m/s, 0.5 m", goes(CAR, 14.0, -12.0, 0.5), 31.0, 34.5),
            ("driving, oncoming lorry, 40 m/s, 1.3 m", goes(LORRY, 25.0, -15.0, 1.3), 30.0, 33.5),
            ("driving, parked car, 20 m/s, 0.5 m", goes(CAR, 20.0, 0.0, 0.5), 24.0, 29.0),
            ("driving, parked car, 9 m/s, 0.2 m", goes(CAR, 9.0, 0.0, 0.2), 28.5, 32.5),
            ("driving, overtaken car, 20 m/s, 0.4 m", goes(CAR, 35.0, 15.0, 0.4), 29.5, 34.0),
            ("driving, overtaken car, 8 m/s, 0.4 m", goes(CAR, 23.0, 15.0, 0.4), 25.5, 30.5),
            ("on foot, car, 50 km/h, 1 m", stands(CAR, 50.0, 1.0, How::OnFoot), 27.5, 30.0),
            ("on foot, car, 90 km/h, 1 m", stands(CAR, 90.0, 1.0, How::OnFoot), 29.5, 32.5),
            ("on foot, car, 50 km/h, 1.2 m", stands(CAR, 50.0, 1.2, How::OnFoot), 23.0, 28.0),
            ("on foot, lorry, 60 km/h, 1.6 m", stands(LORRY, 60.0, 1.6, How::OnFoot), 25.0, 31.0),
            ("on foot, lorry, 80 km/h, 1.2 m", stands(LORRY, 80.0, 1.2, How::OnFoot), 30.5, 34.0),
            ("stationary car, car, 60 km/h, 0.6 m", stands(CAR, 60.0, 0.6, closed), 27.5, 31.5),
        ] {
            println!("{name}: {db:.1} dB, other hand {less:.1} dB less, {:.1}% below 120 Hz", 100.0 * low);
            assert!((from..to).contains(&db) && (6.5..10.5).contains(&less) && (low < 0.05 || name.contains("lorry") && low < 0.15), "{name}: {db} {less} {low}");
        }
    }

    /// If a stronger vehicle appears suddenly, the swish of the weaker one ends at once, and the stronger one is felt.
    #[test]
    fn a_weak_one_gives_way_even_late() {
        let (start, mut passes) = (Instant::now(), Passes::new());
        let mut told = Vec::new();
        for n in 0..60u32 {
            let t = n as f32 / 20.0;
            // The front of the distant car is beside the player after 1 s, that of the lorry after 1.3 s; the lorry is
            // not detected before 0.9 s.
            let mut near = vec![one(2, CAR, [-off(1.9, 1.2), 2.4 + 15.0 * (1.0 - t)], SOUTH)];
            if t > 0.88 {
                near.push(one(3, LORRY, [off(2.6, 1.0), 6.0 + 22.0 * (1.3 - t)], SOUTH));
            }
            let look = Look { at: 5000 + 50 * n, me: pedestrian(), how: How::OnFoot, strength: 1.0, right: [1.0, 0.0], near };
            told.push((t, passes.look(&look, start + Duration::from_secs_f32(t), 1.0).0.airs));
        }
        let felt = swishes(&told, start);
        assert!(felt.len() == 2 && felt[0].0 == 2 && felt[1].0 == 3 && felt[0].1[1] <= felt[1].1[0] + 0.03 && (0.9..1.2).contains(&felt[0].1[1]) && felt[1].1[0] < 1.3 + LATE + 0.01, "{felt:?}");
    }

    /// For any sequence of vehicles, there is silence between two swishes, and the strongest vehicle is among those that
    /// are felt.
    #[test]
    fn there_is_always_a_gap() {
        let mut dice = 7u32;
        let mut roll = |from: f32, to: f32| {
            dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            from + (to - from) * (dice >> 16) as f32 / 65_536.0
        };
        let (mut some, mut all_) = (0, 0);
        for turn in 0..3000 {
            let mut all: Vec<One> = (0..1 + turn % 9).filter_map(|i| {
                let (it, v) = (one(i as u32 + 1, [[0.7, 1.5, 2.0], CAR, [2.1, 2.3, 5.6], LORRY][roll(0.0, 3.99) as usize], [0.0; 2], SOUTH), roll(7.0, 35.0));
                let goes = Goes { nose: roll(0.25, 4.0), tail: 0.0, off: roll(0.2, 7.0), fast: v, own: v, comes: v / 2.0, side: [1.0, 0.0], way: SOUTH, aside: 1.0, overtaken: false };
                let goes = Goes { tail: goes.nose + 2.0 * it.half[1] / v, ..goes };
                Some((goes, goes.felt(&it, [How::OnFoot, How::Drives { open: false }][turn as usize % 2])?, it))
            }).collect();
            all.sort_by(|a, b| a.0.nose.total_cmp(&b.0.nose));
            all.retain(|a| a.0.nose > a.1.rises[1]);
            let lately = turn as usize % 8;
            let last = Last { of: 99, loud: 0.05, from: -1.0, to: -0.2, ends: None };
            let swishes = plan(&all, Some(last), |_| lately);
            assert!(swishes.windows(2).all(|w| w[1].1[0] - w[0].1[1] > if w[1].0.1.gap == TOUCHING_GAP { TOUCHING_GAP } else { GAP[0] } - 1e-3), "{turn}: {swishes:?}");
            for ((goes, felt, _), [from, to]) in &swishes {
                assert!(*from >= 0.0 && goes.nose + felt.top - from > SHORTEST[0] - 1e-3 && to - goes.nose > felt.ends[1] - 1e-3, "{turn}: {from} {to} {goes:?} {felt:?}");
            }
            let strongest = all.iter().filter(|a| a.0.nose > 2.0).max_by(|a, b| a.1.loud.total_cmp(&b.1.loud));
            assert!(strongest.is_none_or(|s| all.iter().any(|a| a.1.loud > s.1.loud) || swishes.iter().any(|w| w.0.1.loud == s.1.loud)), "{turn}");
            (some, all_) = (some + swishes.len(), all_ + all.len());
        }
        assert!(some * 3 > all_ && some < all_, "{some} of {all_}");
    }

    /// The velocity is unknown after a teleport, after a long interval, and if the player's own entity has changed.
    #[test]
    fn what_jumps_does_not_go_by() {
        let x = off(1.9, 1.0);
        let look = |at: u32, y: f32, me: Body| Look { at, me, how: How::OnFoot, strength: 1.0, right: [1.0, 0.0], near: vec![one(2, CAR, [x, y], SOUTH)] };
        let mut passes = Passes::new();
        let now = Instant::now();
        passes.look(&look(0, 90.0, pedestrian()), now, 1.0);
        assert_eq!(passes.look(&look(50, 6.0, pedestrian()), now, 1.0).0.airs, [None; MOST]);
        assert!(passes.look(&look(100, 5.3, pedestrian()), now, 1.0).0.airs[0].is_some());
        assert_eq!(passes.look(&look(2000, 5.0, pedestrian()), now, 1.0).0.airs, [None; MOST]);
        assert_eq!(passes.look(&look(2050, 4.3, Body { of: 77, ..pedestrian() }), now, 1.0).0.airs, [None; MOST]);
    }

    /// Mock memory of the title with the player, the player's car and an approaching car. Every slot of the pool
    /// contains a vehicle.
    struct Street {
        title: Title,
        knows: usize,
        rides: usize,
        cars: usize,
        marks: usize,
        engine: usize,
    }
    const LONG: usize = 0x180;

    /// Id of the `n`th vehicle, whose slot has been assigned for the fifth time.
    fn number(n: u32) -> u32 {
        n | VEHICLES << 17 | 5 << 22
    }

    impl Street {
        fn new() -> Self {
            let mut title = Title::new();
            let components = title.sorts((0x6_0000, 0xABB_EECC), WHO, &[(KNOWS, 0x500), (RIDES, 0x900)]);
            let (pool, cars, marks) = (title.lump(0x40), title.lump(LONG * 64), title.lump(4 * 64));
            title.at(POOLS + 8 * VEHICLES as usize, pool);
            title.put(pool, [cars, LONG | 64 << 32, 0, 0, 0, marks, 1]);
            title.put(components[0] + NEAR, title.base() + LIST);
            let model = title.lump(0x60);
            title.put(model + 0x30, [[-0.95f32, -2.4, -0.5, 0.0], [0.95, 2.4, 1.0, 0.0]]);
            for n in 0..64 {
                title.put(marks + 4 * n, 5 << 17 | 1u32);
                (title.put(cars + LONG * n + 0x20, model), title.put(cars + LONG * n + 0x30, 2u8), title.put(cars + LONG * n + 0x9C, number(n as u32)));
            }
            // Vehicle 5 has an engine.
            let engine = title.sorts((0x4_0000, 0xABB_DFE4), 5, &[(0x12, 0x40)])[0];
            let player = title.player;
            (title.put(player + 0x30, 3u8), title.put(player + 0x9C, 0x6_0000 | WHO));
            let street = Self { title, knows: components[0], rides: components[1], cars, marks, engine };
            street.stands(player, [0.0; 2], NORTH);
            street
        }

        /// Sets position and heading of an entity.
        fn stands(&self, at: usize, [x, y]: Flat, ahead: Flat) {
            // In the grid cells around (3000, -900).
            let [x, y] = [3000.0 + x, -900.0 + y];
            let [a, b] = [(x / 32.0).round(), (y / 32.0).round()];
            self.title.put(at + 0x70, [x - 32.0 * a, y - 32.0 * b, 12.0, f32::from_bits(u32::from(a as i16 as u16) | u32::from(b as i16 as u16) << 16)]);
            self.title.put(at + 0x50, ahead);
        }

        fn car(&self, n: u32) -> usize {
            self.cars + LONG * n as usize
        }

        /// Sets the vehicles near the player, and the one the player is in.
        fn has(&self, near: &[u32], sits: Option<u32>) {
            self.title.put(self.knows + NEAR + 0x68, near.len() as u32);
            near.iter().enumerate().for_each(|(i, &n)| self.title.put(self.knows + NEAR + 8 + 4 * i, number(n)));
            (self.title.put(self.rides + IN_ONE.0, if sits.is_some() { 0x20u8 } else { 0 }), self.title.put(self.rides + THAT, sits.map_or(0, |n| self.car(n))));
        }
    }

    /// Mock game with the normal camera, which answers only these natives. `inside`: the player is indoors.
    fn game(inside: bool) -> Api {
        crate::vh::fake::game(Box::new(move |id, cells| match id {
            PLAYER_PED_ID => Some([7, 1]),
            GAME_CAM => Some([1, 0]),
            INTERIOR => { assert_eq!(cells, [7, 1]); Some([u64::from(inside), 0]) }
            crate::camera::TURNED => { assert_eq!(cells, [2]); Some([0, 0]) }
            _ => Some([0; 2]),
        }))
    }

    /// 40 checks at intervals of 50 ms, while car 3 approaches from the north at `its` m/s and the player moves north
    /// at `mine` m/s.
    fn looks(street: &Street, watch: &mut Watch, api: &Api, strong: f32, sits: Option<u32>, (mine, its): (f32, f32)) -> Vec<Tells> {
        let start = Instant::now();
        (0..40u32).map(|n| {
            let t = n as f32 / 20.0;
            street.stands(street.car(3), [2.45, 28.0 - its * t], SOUTH);
            street.stands(sits.map_or(street.title.player, |n| street.car(n)), [0.0, mine * t], NORTH);
            street.title.at(0xABB_EF40, 100_000 + 50 * n);
            watch.look(api, street.title.base(), strong, start + Duration::from_millis(50 * u64::from(n)));
            crate::haptics::passing::told()
        }).collect()
    }

    #[test]
    fn a_car_passes_a_player_at_the_roadside() {
        let street = Street::new();
        street.has(&[3, 9], None);
        street.stands(street.car(9), [40.0, 3.0], NORTH);
        let told = looks(&street, &mut Watch::new(), &game(false), 1.0, None, (0.0, 14.0));
        // 1.25 m between the player's side and the side of the car, where the level is already fading out.
        let air = told.iter().find_map(|t| t.airs[0]).unwrap();
        assert!(air.of == number(3) && near(air.loud, 0.126, 0.006) && air.side > 0.99 && told.iter().all(|t| t.others == 0.0 && t.airs[1].is_none()), "{air:?}");
        assert!(told.last().unwrap().airs[0].is_some() || told.iter().filter(|t| t.airs[0].is_some()).count() > 15);
        // No effect indoors. Before the next check is due, no natives are called.
        let mut watch = Watch::new();
        assert!(looks(&street, &mut watch, &game(true), 1.0, None, (0.0, 14.0)).iter().all(|t| *t == Tells::NOTHING));
        let due = watch.due.unwrap();
        watch.look(&crate::vh::fake::game(Box::new(|id, _| panic!("{id:x}"))), street.title.base(), 1.0, due - Duration::from_millis(1));
    }

    #[test]
    fn in_a_vehicle_it_is_felt_while_it_stands_and_while_it_goes() {
        let street = Street::new();
        // The player's own car is in the list of nearby vehicles, too.
        street.has(&[5, 3], Some(5));
        let felt = |strong: f32, mine: f32| {
            let told = looks(&street, &mut Watch::new(), &game(false), strong, Some(5), (mine, 14.0));
            (told.iter().filter_map(|t| t.airs[0]).map(|a| a.loud).fold(0.0, f32::max), told.last().unwrap().others)
        };
        // Stationary: at a reduced level. `others` applies only while driving: 0.55 m between the two, at 29 m/s.
        let ((stands, no_others), (push, others)) = (felt(1.0, 0.0), felt(0.5, 15.0));
        assert!((0.25..0.275).contains(&stands) && no_others == 0.0 && (0.19..0.25).contains(&push) && others == 0.5, "{stands} {push} {others}");
    }

    /// For bonnet and boot (fittings.rs): the player stands behind one vehicle and beside the middle of another; a
    /// third one is on the other side of the road.
    #[test]
    fn vehicles_whose_lids_are_in_reach() {
        let (street, mut boxes) = (Street::new(), Boxes::NEW);
        let base = street.title.base();
        for (n, at, ahead) in [(3, [-1.6, 0.0], NORTH), (4, [0.0, 3.4], NORTH), (5, [9.0, 0.0], SOUTH)] {
            street.stands(street.car(n), at, ahead);
        }
        street.has(&[5, 3, 4], None);
        let all = super::near(base, &mut boxes, 4.5);
        assert_eq!((all.iter().map(|n| n.of).collect::<Vec<_>>(), rides(base)), (vec![number(4), number(3)], None));
        // Distance to the rear of the first one; and to the nearer end of the second one, which is more than an arm's
        // length away.
        assert!((all[0].off - 1.0).abs() < 0.01 && (all[1].off - 1.6f32.hypot(2.4)).abs() < 0.01 && all.iter().all(|n| (0.95..1.05).contains(&n.large)), "{all:?}");
        // The player is in one of them: only this one is returned.
        street.has(&[5, 3, 4], Some(3));
        let all = super::near(base, &mut boxes, 4.5);
        assert!(all.len() == 1 && (all[0].of, all[0].off) == (number(3), 0.0) && rides(base) == Some(street.car(3)), "{all:?}");
        // The player cannot be read.
        street.title.at(0xAB5_6E38, 0usize);
        assert!(super::near(base, &mut boxes, 4.5).is_empty() && rides(base).is_none() && super::near(0, &mut boxes, 4.5).is_empty());
    }

    /// This runs ten to twenty times per second in the game's script thread. A road full of vehicles takes 65 reads of
    /// about 1 µs each.
    #[test]
    fn a_full_street_takes_few_reads() {
        let street = Street::new();
        let all: Vec<u32> = (10..34).collect();
        all.iter().for_each(|&n| street.stands(street.car(n), [3.0 * (n - 10) as f32, 20.0], SOUTH));
        street.has(&all, None);
        let (mut watch, api, start) = (Watch::new(), game(false), Instant::now());
        let mut reads = |n: u32| {
            street.title.at(0xABB_EF40, 100_000 + 100 * n);
            let before = crate::cost::CHECKS.load(std::sync::atomic::Ordering::Relaxed);
            watch.look(&api, street.title.base(), 1.0, start + n * Duration::from_millis(100));
            assert_eq!(watch.passes.seen.len(), 24);
            crate::cost::CHECKS.load(std::sync::atomic::Ordering::Relaxed) - before
        };
        // In addition to the list: the model of each vehicle in one block of the pool, to find the trains.
        assert_eq!((reads(0), reads(1)), (89 + 68, 65 + 67));
    }

    /// The vehicles whose headlights are watched (beams.rs): in a vehicle and on foot.
    #[test]
    fn those_that_face_the_player_are_listed() {
        let (street, mut boxes) = (Street::new(), Boxes::NEW);
        let base = street.title.base();
        for (n, at, ahead) in [(3, [0.0, 0.0], NORTH), (4, [-3.5, 30.0], SOUTH), (5, [0.0, -20.0], NORTH), (6, [3.5, 50.0], SOUTH)] {
            street.stands(street.car(n), at, ahead);
        }
        street.stands(street.title.player, [0.0; 2], NORTH);
        let mut listed = |sits: Option<u32>| {
            street.has(&[4, 5, 6], sits);
            facing(base, &mut boxes).unwrap().iter().map(|one| one.0).collect::<Vec<_>>()
        };
        assert_eq!((listed(Some(3)), listed(None)), (vec![number(4), number(6)], vec![number(5), number(4)]));
    }

    /// Invalid ids, pointers and values are not used.
    #[test]
    fn another_title_has_no_vehicles() {
        let street = Street::new();
        let (base, me) = (street.title.base(), pedestrian());
        street.has(&[3, 5, 9], None);
        for n in [3, 5, 9] {
            street.stands(street.car(n), [2.0 * n as f32, 10.0], SOUTH);
        }
        let (player, _) = myself(base, &mut Vec::new()).unwrap();
        assert!(near(player.at[0], 3000.0, 1e-3) && near(player.at[1], -900.0, 1e-3) && player.high == [11.0, 12.9] && player.half == [0.25; 2], "{player:?}");
        let of = |me: &Body| around(base, me, &mut Vec::new()).map(|all| all.iter().map(|b| b.of & 0x1_FFFF).collect::<Vec<_>>());
        assert_eq!((of(&player), of(&me)), (Some(vec![3, 5, 9]), Some(vec![])), "and none that is far off");
        // The dimensions of a vehicle are read once, for as long as it is nearby.
        let mut boxes = vec![(number(60), [[0.0; 4]; 2])];
        let car = around(base, &player, &mut boxes).unwrap()[0];
        assert_eq!(boxes.iter().map(|b| b.0).collect::<Vec<_>>(), [3, 5, 9].map(number));
        boxes[0].1[1][1] = 7.6;
        assert!(near(around(base, &player, &mut boxes).unwrap()[0].half[1], 5.0, 1e-4) && boxes.len() == 3);
        assert!(near(car.at[0], 3006.0, 1e-3) && car.half == [0.95, 2.4] && car.high == [11.5, 13.0] && car.ahead == SOUTH && !car.flies);
        // The slot has been assigned again; the entity is not a vehicle; the heading is invalid.
        street.title.put(street.marks + 4 * 3, 6 << 17 | 1u32);
        street.title.put(street.car(5) + 0x30, 3u8);
        street.title.put(street.car(9) + 0x50, [0.0f32; 2]);
        assert_eq!(of(&player), Some(vec![]));
        // Too many entries, another type of list, no pool.
        street.title.put(street.knows + NEAR + 0x68, 25u32);
        assert_eq!(of(&player), None);
        street.has(&[3], None);
        assert_eq!(of(&player), Some(vec![]));
        street.title.put(street.knows + NEAR, base + LIST + 8);
        assert_eq!(of(&player), None);
        street.title.put(street.knows + NEAR, base + LIST);
        street.title.at(POOLS + 8 * VEHICLES as usize, 0x7FFF_FFFF_0000usize);
        assert_eq!((of(&player), pool(0, VEHICLES).is_none(), myself(0, &mut Vec::new())), (None, true, None));
        let mut watch = Watch::new();
        tell(Tells { others: 0.7, ..Tells::NOTHING });
        watch.look(&game(false), base, 1.0, Instant::now());
        assert_eq!((crate::haptics::passing::told(), watch.tries), (Tells::NOTHING, Some(1)));
    }
}
