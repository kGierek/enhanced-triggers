//! Detects what the vehicle touches, apart from its wheels: the side of another car, a wall, a guard rail, a post, a
//! tree. The title is queried once per frame: whether there is contact, in which direction, how fast the two slide
//! along each other, and what the object is made of. Side contact at the same speed hardly changes the vehicle's
//! velocity and is therefore no jolt (src/wheels.rs), although metal touches metal. The start of a contact is rendered
//! by haptics/crash.rs, its duration by haptics/scrape.rs.

use crate::ground::known;
use crate::haptics::feet::Ground;
use crate::haptics::wheels::{Met, Rubs};
use crate::ride::SPEED_VECTOR;
use crate::vh::Api;

/// Natives as read in the title's code (build 1.0.2.1):
/// - HAS_ENTITY_COLLIDED_WITH_ANYTHING (entity) -> bool: whether it touches something now, apart from its wheels.
/// - _GET_ENTITY_COLLIDING_ENTITY (entity, out: other entity, out: its model) -> bool: whether it touches another
///   entity. Writes 16 and 8 bytes.
/// - GET_ENTITY_TYPE (entity) -> int: 1 ped, 2 vehicle, 3 object, 0 none of these.
const COLLIDED: u64 = 0x38B0_6F00_20E7_8AE1;
const WITH: u64 = 0xB3F7_71DE_1116_4B26;
const TYPE: u64 = 0x5B99_4B1F_6809_6953;
/// Natives for the contact in the title's last step:
/// - GET_COLLISION_NORMAL_OF_LAST_HIT_FOR_ENTITY (entity) -> vector: normal of the face that it touches, pointing out
///   of it or into it.
/// - _GET_COLLISION_INTENSITY (entity) -> float: how hard it is pressed against that face.
pub(crate) const NORMAL: u64 = 0xC4BE_C4FE_44FB_40C6;
const PRESSES: u64 = 0x9DDC_7D7B_92A7_E980;
/// GET_ENTITY_COORDS (entity, bool) -> vector: centre of the entity.
pub(crate) const COORDS: u64 = 0x6C66_0BB2_5792_A0F9;

type Vector = [f32; 3];

/// What a vehicle touches.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Touches {
    Nothing,
    Vehicle,
    Person,
    /// An object: a post, a bin, a young tree.
    Other,
    /// Only the map: a building or the ground.
    Map,
}

/// Output buffer for the title's natives, which may use aligned moves and therefore need this alignment.
#[repr(C, align(16))]
struct Cells([u64; 4]);

/// What the entity touches now, and the other entity (`[0; 2]`: none).
pub(crate) fn touches(api: &Api, [a, b]: [u64; 2]) -> (Touches, [u64; 2]) {
    if ![COLLIDED, WITH, TYPE].iter().all(|&id| api.has(id)) || api.ask(COLLIDED, &[a, b])[0] & 0xFF == 0 {
        return (Touches::Nothing, [0; 2]);
    }
    let mut out = Cells([0; 4]);
    let to = out.0.as_mut_ptr() as u64;
    if api.ask(WITH, &[a, b, to, to + 16])[0] & 0xFF == 0 {
        return (Touches::Map, [0; 2]);
    }
    // SAFETY: the buffer is local. The title has written to it, which the compiler does not know.
    let Cells([other, more, ..]) = unsafe { std::ptr::read_volatile(&out) };
    let is = match api.ask(TYPE, &[other, more])[0] as u32 {
        1 => Touches::Person,
        2 => Touches::Vehicle,
        3 => Touches::Other,
        _ => Touches::Map,
    };
    (is, [other, more])
}

pub(crate) fn vector([flat, up]: [u64; 2]) -> Vector {
    [flat as u32, (flat >> 32) as u32, up as u32].map(f32::from_bits)
}

fn dot(a: Vector, b: Vector) -> f32 {
    (0..3).map(|i| a[i] * b[i]).sum()
}

fn size(v: Vector) -> f32 {
    dot(v, v).sqrt()
}

/// Time without contact (s) after which the next one counts as new: that in which the vehicle covers a distance of `AWAY` (m),
/// within these limits. Along a wall, contact is lost repeatedly for one or two frames; a vehicle that rests against something
/// or is pushed along slowly loses it for longer.
const APART: [f64; 2] = [0.15, 1.2];
const AWAY: f64 = 1.2;
/// Minimum duration of a contact (s) after which another object counts as a new contact, although the contact was not
/// interrupted. A post that breaks off becomes an object of its own within one or two frames.
const OTHER: f64 = 0.18;
/// Maximum vertical part of the contact normal for a contact at the side: excludes the underbody touching the road; and
/// that of a contact with an object, which excludes one that has got under the vehicle.
const LEVEL: [f32; 2] = [0.7, 0.42];
/// Time (s) for which an object that has been struck remains known. When it is touched again within this time, as it
/// tumbles beside or under the vehicle, that is no impact.
const KNOWN: f64 = 3.0;
/// An object that moves along with at least this share of the vehicle's speed was struck before, or is a part of what was: the
/// vehicle pushes it ahead. It is only struck anew at a contact pressure from the second value on.
const PUSHED: (f32, f32) = (0.4, 5.0);
/// Such an object touched again is one along which the vehicle slides if the contact has lasted for this long (s) and the
/// object moves at most at this speed (m/s).
const LASTS: f64 = 0.3;
const STAYS: f32 = 0.5;
/// Length of the ray that determines the material of the object, from the vehicle's centre (m), and its heights
/// relative to the centre (m), one per frame.
const FAR: f32 = 3.6;
const HEIGHTS: [f32; 3] = [0.0, -0.25, 0.35];
/// Time constant of the average contact pressure (s). The pressure is reported relative to that average.
const RULE: f64 = 1.5;
/// Detection of plants and trunks in front of the vehicle: minimum speed (m/s); distance of the ray ahead of the
/// centre, and its extent to each side (m); its heights relative to the centre (m), one per frame; and the time (s)
/// within which a trunk found there is taken to be the object that is hit.
const GOES: f32 = 4.0;
const NOSE: [f32; 2] = [2.3, 0.95];
const BUMPER: [f32; 2] = [0.05, 0.45];
const JUST_NOW: f64 = 0.30;
/// An object that travels with the vehicle: maximum difference of their velocities along and across the surface of
/// contact (m/s), and maximum contact pressure. The pressure of an object that is struck is above 5.
const TOGETHER: [f32; 2] = [2.0, 4.0];
const LIGHT: f32 = 2.0;
/// The same three values for an object that hardly slides on the vehicle: it rattles at higher pressures, too. An object at rest
/// that is struck head-on does not slide either, but the difference across the surface is then the speed of the vehicle.
const RATTLES: [f32; 3] = [0.6, 2.0, 5.0];
/// Contact pressure with another vehicle at which the severity by speed alone is increased by half.
const PRESSED: f32 = 15_000.0;

/// Longest time between two frames of the same ride (s).
const PAUSE: f64 = 0.25;

/// Time without contact after which the next one is new, at this speed (m/s).
fn apart(fast: f32) -> f64 {
    (AWAY / f64::from(fast).max(0.1)).clamp(APART[0], APART[1])
}

/// Factor of the severity of contact with another vehicle at this contact pressure.
fn harder(presses: f32) -> f32 {
    1.0 + 0.5 * (presses / PRESSED).min(1.0)
}

/// For the tests of the effect: minimum severity at this speed and contact pressure.
#[cfg(test)]
pub(crate) fn least_at(touches: Touches, fast: f32, presses: f32) -> f32 {
    (if touches == Touches::Vehicle { harder(presses) } else { 1.0 }) * least(touches, fast)
}

/// Minimum severity of an impact with such an object at the speed `fast` (m/s): the first value at 6 m/s, the second
/// from 35 m/s on. It is higher for objects that break off than for contact side to side. It is lower at walking pace
/// ([`slow`]). A person who only leans against the vehicle or is pushed along by it is not struck.
fn least(touches: Touches, fast: f32) -> f32 {
    let [from, to] = match touches {
        Touches::Nothing => return 0.0,
        Touches::Vehicle => [0.24, 0.45],
        Touches::Person if fast < 1.0 => return 0.0,
        Touches::Person => [0.20, 0.45],
        Touches::Other => [0.26, 0.60],
        Touches::Map => [0.20, 0.40],
    };
    slow(fast) * (from + (to - from) * ((fast - 6.0) / 29.0).clamp(0.0, 1.0))
}

/// Factor of the minimum severity below 6 m/s: 0.65 at 2 m/s, 0.28 for the slowest contact that is an impact, at 0.5 m/s.
pub(crate) fn slow(fast: f32) -> f32 {
    if fast < 0.5 {
        return 0.0;
    }
    0.28 + 0.37 * ((fast - 0.5) / 1.5).clamp(0.0, 1.0) + 0.35 * ((fast - 2.0) / 4.0).clamp(0.0, 1.0)
}

/// State kept from one frame to the next. All times are game time: in slow motion the contacts with an object follow each
/// other more slowly.
pub(crate) struct Rubbing {
    /// Time by the clock at the last frame, and game time (s).
    clock: [f64; 2],
    /// Time of the last contact at a side (s), and number of contacts so far.
    last: f64,
    met: u32,
    /// Start of the present contact (s), and the last other entity in it (`[0; 2]`: none so far).
    began: f64,
    with: [u64; 2],
    /// Velocity in the previous frame.
    before: Option<Vector>,
    /// Orientation of the title's normal, derived from the vehicle's movement before the contact: above 0 it points
    /// into the object.
    into: f32,
    /// Material of the object, and the number of heights at which it has been looked for.
    of: Met,
    looked: usize,
    /// Average contact pressure.
    rule: f32,
    /// Index in [`BUMPER`] of the last ray in front of the vehicle, and the time at which a trunk was found there (s).
    high: usize,
    trunk: f64,
    /// Number of log lines so far (diagnostic builds only).
    lines: u32,
    /// The last object that was found to travel with the vehicle.
    carried: [u64; 2],
    /// The objects that have been struck, and when they were last touched (s).
    struck: [([u64; 2], f64); 8],
    /// A contact with one of these: when it began, and its last frame (s).
    slides: [f64; 2],
    /// Whether an object travels with the vehicle in this frame, and when one did last (s).
    carries: (bool, f64),
}
/// For how long after that its sounds belong to it (s).
const CARRIED: f64 = 0.6;

impl Rubbing {
    pub(crate) const NEW: Self = Self { clock: [0.0; 2], last: -9.0, met: 0, began: -9.0, with: [0; 2], before: None, into: 0.0, of: Met::Unknown, looked: 0, rule: 0.0, high: 0, trunk: -9.0, lines: 0, carried: [0; 2], struck: [([0; 2], -9.0); 8], slides: [-9.0; 2], carries: (false, -9.0) };

    /// What the vehicle with the velocity `speed` touches, without objects that travel with it: a part of the vehicle
    /// that has come loose, or an object on or inside it. The title reports a new contact with these several times per
    /// second at any speed, although nothing is struck.
    pub(crate) fn finds(&mut self, api: &Api, vehicle: [u64; 2], speed: Vector) -> (Touches, [u64; 2]) {
        let (touches, with) = touches(api, vehicle);
        if touches != Touches::Other || ![PRESSES, NORMAL, SPEED_VECTOR].iter().all(|&id| api.has(id)) {
            return (touches, with);
        }
        let its = vector(api.ask(SPEED_VECTOR, &[with[0], with[1], 0]));
        let apart = [0, 1, 2].map(|i| speed[i] - its[i]);
        let normal = vector(api.ask(NORMAL, &vehicle));
        let across = if (0.9..1.1).contains(&size(normal)) { dot(apart, normal) } else { 0.0 };
        let along = size([0, 1, 2].map(|i| apart[i] - across * normal[i]));
        let presses = f32::from_bits(api.ask(PRESSES, &vehicle)[0] as u32);
        let rattles = along < RATTLES[0] && across.abs() < RATTLES[1] && presses < RATTLES[2];
        if !(along < TOGETHER[0] && across.abs() < TOGETHER[1] && (presses < LIGHT || rattles || with == self.carried)) {
            return (touches, with);
        }
        if crate::haptics::measure::ON && self.carried != with {
            tracing::info!("touch: an object travels with the vehicle: {along:.1} m/s along, {across:.1} across, pressed {presses:.1}, at {:.1} m/s", size(speed));
        }
        (self.carried, self.carries.0) = (with, true);
        (Touches::Nothing, [0; 2])
    }

    /// Whether this object has been touched within the time `lately` (s). Notes that it is touched now.
    fn knows(&mut self, with: [u64; 2], now: f64, lately: f64) -> bool {
        if let Some(one) = self.struck.iter_mut().find(|one| one.0 == with) {
            return (0.0..lately).contains(&(now - std::mem::replace(&mut one.1, now)));
        }
        self.struck.rotate_right(1);
        self.struck[0] = (with, now);
        false
    }

    /// One frame at `now` (s by the clock): velocity of the vehicle, direction of its front (east, north), what it touches.
    pub(crate) fn step(&mut self, api: &Api, vehicle: [u64; 2], speed: Vector, nose: [f32; 2], (touches, with): (Touches, [u64; 2]), now: f64) -> Rubs {
        let since = (now - self.clock[0]).max(0.0);
        self.clock = [now, self.clock[1] + since * f64::from(crate::tempo::pace())];
        let now = self.clock[1];
        // After a pause it is the velocity of another ride.
        let came = self.before.replace(speed).filter(|_| since < PAUSE).unwrap_or(speed);
        let bush = size(speed) > GOES && self.goes_through(api, vehicle, nose, now);
        if std::mem::take(&mut self.carries.0) {
            self.carries.1 = now;
        }
        let carries = u32::from((0.0..CARRIED).contains(&(now - self.carries.1)));
        let nothing = Rubs { met: self.met, fast: size(speed), bush: bush.into(), trunk: (now - self.trunk < JUST_NOW).into(), carries, ..Rubs::default() };
        if touches == Touches::Nothing {
            return nothing;
        }
        let at = |of: [u64; 2]| if api.has(COORDS) { vector(api.ask(COORDS, &[of[0], of[1], 1])) } else { [0.0; 3] };
        let its = if with != [0; 2] { vector(api.ask(SPEED_VECTOR, &[with[0], with[1], 0])) } else { [0.0; 3] };
        let its = if its.iter().all(|v| v.abs() < 200.0) { its } else { [0.0; 3] };
        let less = |a: Vector, b: Vector| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let normal = if api.has(NORMAL) { vector(api.ask(NORMAL, &vehicle)) } else { [0.0; 3] };
        let presses = if api.has(PRESSES) { f32::from_bits(api.ask(PRESSES, &vehicle)[0] as u32) } else { 0.0 };
        let presses = if (0.0..1e9).contains(&presses) { presses } else { 0.0 };
        // Contact without direction and pressure is the ground under the vehicle, or an entity without a type, such as a piece of a
        // broken fence that is caught on the vehicle: the title reports that one for a single frame about once per second. An impact
        // may start with one such frame: the contact then begins with the next one.
        if touches == Touches::Map && normal == [0.0; 3] && presses == 0.0 && api.has(NORMAL) && api.has(PRESSES) {
            return nothing;
        }
        let way = if (0.9..1.1).contains(&size(normal)) {
            if normal[2].abs() > LEVEL[usize::from(touches == Touches::Other)] {
                return nothing;
            }
            // The vehicle moved towards the object in the previous frame, whatever its velocity is now.
            let toward = dot(less(came, its), normal);
            if toward.abs() > 0.2 {
                self.into = 0.8 * self.into + toward.signum();
            }
            normal.map(|n| if self.into < 0.0 { -n } else { n })
        } else {
            // The title gives no normal: another vehicle lies in the direction of its centre, a wall in an unknown one.
            let there = less(at(with), at(vehicle));
            let far = size(there);
            if with == [0; 2] || !(0.1..30.0).contains(&far) { [0.0; 3] } else { there.map(|x| x / far) }
        };
        let fast = less(speed, its);
        let along = less(fast, way.map(|n| n * dot(fast, way)));
        if touches == Touches::Other && size(speed) > GOES && dot(its, speed) > PUSHED.0 * dot(speed, speed) && presses < PUSHED.1 {
            self.knows(with, now, KNOWN);
            return nothing;
        }
        // The speed at which they meet: that of the vehicle, which may have been slowed by the contact already, or that of another
        // vehicle relative to it, as that one may be the only one that moves.
        let meets = [speed, came].into_iter().map(|v| size(v).max(if touches == Touches::Vehicle { size(less(v, its)) } else { 0.0 })).fold(0.0, f32::max);
        let apart = apart(meets);
        // To the right and forward, relative to the direction of the front.
        let [x, y] = nose;
        let side = (way[0] * y - way[1] * x).clamp(-1.0, 1.0);
        let another = with != [0; 2] && with != self.with && now - self.began >= OTHER;
        let anew = another || !(0.0..apart).contains(&(now - self.last));
        let known = match touches {
            Touches::Other => self.knows(with, now, KNOWN),
            Touches::Vehicle => self.knows(with, now, apart),
            _ => false,
        };
        let again = touches == Touches::Other && known && anew;
        if again {
            // Not another impact. An object that stays where it is, such as a fence, is one along which the vehicle slides as soon
            // as the contact lasts.
            if !(0.0..apart).contains(&(now - self.slides[1])) {
                self.slides[0] = now;
            }
            self.slides[1] = now;
            if now - self.slides[0] < LASTS || size(its) > STAYS {
                return nothing;
            }
            (self.began, self.last, self.with, self.of, self.looked) = (now, now, with, Met::Unknown, 0);
        }
        let anew = anew && !known;
        if anew {
            (self.began, self.with) = (now, [0; 2]);
            (self.met, self.of, self.looked) = (self.met.wrapping_add(1).max(1), if now - self.trunk < JUST_NOW { Met::Wood } else { Met::Unknown }, 0);
        }
        if with != [0; 2] {
            self.with = with;
        }
        let since = (now - self.last).clamp(0.0, 0.1);
        self.last = now;
        if touches == Touches::Vehicle {
            self.of = Met::Metal;
        } else if touches != Touches::Person && self.of == Met::Unknown && way != [0.0; 3] && let Some(up) = HEIGHTS.get(self.looked) {
            let middle = at(vehicle);
            let to = [0, 1, 2].map(|i| middle[i] + if i < 2 { FAR * way[i] } else { *up });
            self.of = crate::cover::between(api, [middle[0], middle[1], middle[2] + up], to, vehicle).map_or(Met::Unknown, made_of);
            self.looked += 1;
        }
        self.rule = if self.rule == 0.0 { presses } else { self.rule + (presses - self.rule) * (since / RULE) as f32 };
        if crate::haptics::measure::ON {
            crate::haptics::measure::note(5, &[normal[0], normal[1], normal[2], self.into, side, size(along), presses, touches as u32 as f32, self.of as u32 as f32, anew.into()].map(f32::to_le_bytes).concat());
            if anew && self.lines < 150 {
                self.lines += 1;
                let of = self.of;
                tracing::info!("touch: no. {} met, {touches:?} of {of:?}, side {side:.2}, slides {:.1} of {:.1} m/s, itself at {:.1}, normal {normal:.2?} (into {:.1}), pressed {presses:.1}", self.met, size(along), size(speed), size(its), self.into);
            }
        }
        let harder = if touches == Touches::Vehicle { harder(presses) } else { 1.0 };
        let presses = if self.rule > 0.0 { (presses / self.rule).clamp(0.3, 3.0) } else { 1.0 };
        Rubs { least: harder * least(touches, meets), side, ahead: way[0] * x + way[1] * y, along: size(along), presses, of: self.of as u32, thing: (touches == Touches::Other).into(), touches: 1, ..Rubs { met: self.met, ..nothing } }
    }

    /// Looks for plants and trunks in front of the vehicle. Returns whether it is a bush; stores the time of a trunk.
    fn goes_through(&mut self, api: &Api, vehicle: [u64; 2], [x, y]: [f32; 2], now: f64) -> bool {
        if !api.has(COORDS) {
            return false;
        }
        let ([mx, my, mz], [ahead, aside]) = (vector(api.ask(COORDS, &[vehicle[0], vehicle[1], 1])), NOSE);
        self.high = (self.high + 1) % BUMPER.len();
        let at = |side: f32| [mx + ahead * x + side * aside * y, my + ahead * y - side * aside * x, mz + BUMPER[self.high]];
        // Alternately from the left and from the right, as the ray reports the object nearest to its start.
        let [from, to] = if self.high == 0 { [-1.0, 1.0] } else { [1.0, -1.0] }.map(at);
        if !from.iter().chain(&to).all(|x| x.is_finite()) {
            return false;
        }
        let Some((name, feels)) = crate::cover::grows(api, from, to, vehicle).and_then(crate::ground::kind_of).map(known) else { return false };
        if feels == Ground::Wood {
            self.trunk = now;
        }
        name.starts_with("bushes") || name.starts_with("leaves")
    }
}

/// Material of a surface, by the title's ground number, for contact with the side of a vehicle.
fn made_of(number: u32) -> Met {
    let Some(kind) = crate::ground::kind_of(number) else { return Met::Unknown };
    match known(kind).1 {
        Ground::Metal => Met::Metal,
        Ground::Wood | Ground::Grass => Met::Wood,
        _ => Met::Stone,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kind_of_the_touched_entity_is_read() {
        // No contact; only the map; another entity of each type.
        for (collided, with, of_type, is) in [(0, 0, 0, Touches::Nothing), (1, 0, 0, Touches::Map), (1, 1, 2, Touches::Vehicle), (1, 1, 1, Touches::Person), (1, 1, 3, Touches::Other), (1, 1, 0, Touches::Map)] {
            let api = crate::vh::fake::game(Box::new(move |id, of| match id {
                COLLIDED if of == [9, 1] => Some([collided, 0]),
                WITH if of[..2] == [9, 1] && of[2] % 16 == 0 && of[3] == of[2] + 16 => {
                    // SAFETY: 16 bytes into the buffer passed by `touches`, like the title's native.
                    unsafe { (of[2] as *mut [u64; 2]).write([77, 5]) };
                    Some([with, 0])
                }
                TYPE => Some([if of == [77, 5] { of_type } else { 9 }, 0]),
                _ => None,
            }));
            assert_eq!(touches(&api, [9, 1]), (is, if with == 1 { [77, 5] } else { [0; 2] }));
        }
    }

    /// A vehicle going north at 20 m/s, sampled 25 times per second, and the title's answers about the object it
    /// touches. `points`: east component of the normal; `with`: type of the other entity and its speed to the north
    /// (m/s), None: the map.
    fn goes(points: f32, with: Option<(u64, f32)>, touching: impl Fn(u32) -> bool) -> Vec<Rubs> {
        let mut rubs = Rubbing::NEW;
        (0..40).map(|i| {
            let on = touching(i);
            let api = crate::vh::fake::game(Box::new(move |id, of| {
                let tells = |[x, y, z]: Vector| Some([u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32, z.to_bits().into()]);
                match id {
                    COLLIDED => Some([on.into(), 0]),
                    WITH => {
                        // SAFETY: 16 bytes into the buffer passed by `touches`, like the title's native.
                        unsafe { (of[2] as *mut [u64; 2]).write([77, 5]) };
                        Some([with.is_some().into(), 0])
                    }
                    TYPE => Some([with.map_or(0, |w| w.0), 0]),
                    NORMAL => tells([points, 0.0, 0.0]),
                    PRESSES => Some([u64::from(1000.0f32.to_bits()), 0]),
                    SPEED_VECTOR => tells([0.0, with.map_or(0.0, |w| w.1), 0.0]),
                    COORDS => tells(if of[0] == 77 { [3.0, 1.0, 0.0] } else { [0.0; 3] }),
                    _ => None,
                }
            }));
            // The vehicle drifts to the east until the first contact, and no longer after it.
            let speed = if (0..i).any(&touching) { [0.0, 20.0, 0.0] } else { [0.6, 20.0, 0.0] };
            rubs.step(&api, [9, 1], speed, [0.0, 1.0], touches(&api, [9, 1]), 50.0 + 0.04 * f64::from(i))
        }).collect()
    }

    /// A fence loses contact for a moment and is touched again: no other impact, but the vehicle slides along it.
    #[test]
    fn a_fence_that_is_touched_again_is_still_slid_along() {
        let all = goes(1.0, Some((3, 0.0)), |i| i >= 5 && !(15..22).contains(&i));
        assert!(all[10].touches != 0 && all[24].touches == 0 && (all[14].met, all[39].met) == (1, 1), "{:?}", all[24]);
        assert!(all[31..].iter().all(|r| r.touches != 0 && (r.along - 20.0).abs() < 0.01), "{:?}", all[31]);
        // One that tumbles along gives nothing, however long.
        let all = goes(1.0, Some((3, 6.0)), |i| i >= 5 && !(15..22).contains(&i));
        assert!(all[22..].iter().all(|r| r.touches == 0 && r.met == 1), "{:?}", all[39]);
    }

    /// The title's normal may point either way; the movement before the contact resolves this.
    #[test]
    fn it_is_known_on_which_side_the_wall_is_and_how_fast_it_goes_along_it() {
        for points in [-1.0, 1.0] {
            // Contact is lost for single frames, and once for longer.
            let all = goes(points, None, |i| i >= 5 && i % 6 != 4 && !(20..28).contains(&i));
            assert!(all[..5].iter().all(|r| (r.met, r.touches, r.along) == (0, 0, 0.0) && (r.fast - 20.0).abs() < 0.1));
            let on: Vec<_> = all.iter().filter(|r| r.touches != 0).collect();
            assert!(on.iter().all(|r| r.side == 1.0 && r.ahead == 0.0 && (r.along - 20.0).abs() < 0.01 && r.of == Met::Unknown as u32 && r.presses == 1.0 && r.least > 0.25), "{points}: {on:?}");
            assert_eq!((all[19].met, all[24].met, all[39].met), (1, 1, 2), "{points}");
        }
        // Without a normal, the other vehicle's direction is used. At nearly the same speed there is little sliding.
        let all = goes(0.0, Some((2, 19.0)), |i| i >= 5);
        assert!(all[10].side > 0.9 && (all[10].along - 1.0).abs() < 0.35 && all[10].of == Met::Metal as u32 && (all[10].met, all[10].thing) == (1, 0), "{:?}", all[10]);
        assert_eq!(goes(1.0, Some((3, 0.0)), |i| i == 7)[7].thing, 1);
    }

    /// Contact with the map without direction and pressure is the ground. A contact begins with the first frame that has
    /// a direction; another object counts as a new contact, but not right after the start.
    #[test]
    fn a_contact_has_a_direction_and_each_object_is_a_contact_of_its_own() {
        // Per frame of 40 ms: the normal's east component, the contact pressure, and the other entity (0: the map).
        let typed = |of_type: u64, of: &dyn Fn(usize) -> (f32, f32, u64)| -> Vec<Rubs> {
            let mut rubs = Rubbing::NEW;
            (0..20).map(|i| {
                let (points, presses, with) = of(i);
                let api = crate::vh::fake::game(Box::new(move |id, of| {
                    let tells = |[x, y, z]: Vector| Some([u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32, z.to_bits().into()]);
                    match id {
                        COLLIDED => Some([1, 0]),
                        WITH => {
                            // SAFETY: 16 bytes into the buffer passed by `touches`, like the title's native.
                            unsafe { (of[2] as *mut [u64; 2]).write([with, 5]) };
                            Some([(with != 0).into(), 0])
                        }
                        TYPE => Some([of_type, 0]),
                        NORMAL => tells([points, 0.0, 0.0]),
                        PRESSES => Some([u64::from(presses.to_bits()), 0]),
                        SPEED_VECTOR | COORDS => tells([0.0; 3]),
                        _ => None,
                    }
                }));
                rubs.step(&api, [9, 1], [0.6, 20.0, 0.0], [0.0, 1.0], touches(&api, [9, 1]), 50.0 + 0.04 * i as f64)
            }).collect()
        };
        let all = |of: &dyn Fn(usize) -> (f32, f32, u64)| typed(3, of);
        let ground = all(&|_| (0.0, 0.0, 0));
        assert!(ground.iter().all(|r| (r.met, r.touches, r.least) == (0, 0, 0.0)));
        // Nor is an entity without a type that is caught on the vehicle, until it has a direction or is pressed.
        let caught = |points: f32, presses: f32| typed(0, &|i| if i % 6 == 5 { (points, presses, 77) } else { (0.0, 0.0, 0) });
        assert!(caught(0.0, 0.0).iter().all(|r| (r.met, r.touches, r.least) == (0, 0, 0.0)));
        assert!([caught(1.0, 0.0), caught(0.0, 90.0)].iter().all(|all| all[5].met == 1 && all[5].least > 0.25));
        // Pressed, or against an object, it is a contact even without a direction.
        assert!(all(&|_| (0.0, 90.0, 0))[0].met == 1 && all(&|_| (0.0, 0.0, 77))[0].met == 1);
        let post = all(&|i| (if i < 3 { 0.0 } else { 1.0 }, 0.0, 0));
        assert_eq!([2, 3, 19].map(|i| post[i].met), [0, 1, 1]);
        assert!(post[3].least > 0.25);
        // A post of the map becomes an object after one frame; the next object follows at 0.4 s.
        let row = all(&|i| (1.0, 0.0, [0, 77, 78][usize::from(i > 0) + usize::from(i >= 10)]));
        assert_eq!([0, 1, 9, 10, 19].map(|i| row[i].met), [1, 1, 1, 2, 2]);
    }

    /// An object that has been struck tumbles beside and under the vehicle: that is no other contact, unless it is touched
    /// again much later. One that is touched from above is below the vehicle.
    #[test]
    fn an_object_is_struck_once() {
        // Per frame of 40 ms: the object, 0 for none, and the vertical component of the normal. `presses`: the contact
        // pressure; `its`: the object's own speed (m/s), in the direction of the vehicle.
        let meets = |long: usize, of_type: u64, presses: f32, its: f32, of: &dyn Fn(usize) -> (u64, f32)| {
            let mut rubs = Rubbing::NEW;
            (0..long).map(|i| {
                let (with, up) = of(i);
                let api = crate::vh::fake::game(Box::new(move |id, of| {
                    let tells = |[x, y, z]: Vector| Some([u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32, z.to_bits().into()]);
                    match id {
                        COLLIDED => Some([(with != 0).into(), 0]),
                        WITH => {
                            // SAFETY: 16 bytes into the buffer passed by `touches`, like the title's native.
                            unsafe { (of[2] as *mut [u64; 2]).write([with, 5]) };
                            Some([1, 0])
                        }
                        TYPE => Some([of_type, 0]),
                        NORMAL => tells([(1.0 - up * up).sqrt(), 0.0, up]),
                        PRESSES => Some([u64::from(presses.to_bits()), 0]),
                        SPEED_VECTOR => tells([0.0, its, 0.0]),
                        COORDS => tells([0.0; 3]),
                        _ => None,
                    }
                }));
                rubs.step(&api, [9, 1], [0.6, 20.0, 0.0], [0.0, 1.0], touches(&api, [9, 1]), 50.0 + 0.04 * i as f64).met
            }).last().unwrap()
        };
        let met = |long: usize, of_type: u64, of: &dyn Fn(usize) -> (u64, f32)| meets(long, of_type, 20.0, 0.0, of);
        let tumbles = |i: usize| (if [0, 1, 9, 10, 20, 21, 35, 60].contains(&i) { 77 } else { 0 }, 0.0);
        assert_eq!(met(70, 3, &tumbles), 1);
        // Another one is struck while the first one tumbles.
        assert_eq!(met(70, 3, &|i| if (24..27).contains(&i) { (78, 0.0) } else { tumbles(i) }), 2);
        // The same one again after more than three seconds; a vehicle is struck each time.
        assert_eq!(met(120, 3, &|i| (if i < 3 || i > 100 { 77 } else { 0 }, 0.0)), 2);
        assert_eq!(met(70, 2, &|i| (if i < 3 || i > 20 { 77 } else { 0 }, 0.0)), 2);
        assert_eq!([(3, 0.3), (3, -0.6), (2, -0.6), (2, 0.8)].map(|(of_type, up)| met(3, of_type, &|_| (77, up))), [1, 0, 1, 0]);
        // The pieces of a post that the vehicle pushes ahead: each is another object, but moves along and hardly presses. One at
        // rest is struck even if it hardly presses, and one that is pressed hard in any case.
        let pieces = |i: usize| (if i % 8 < 3 { 77 + (i / 8) as u64 } else { 0 }, 0.3);
        assert_eq!([(2.5, 19.0), (2.5, 9.0), (2.5, 0.0), (60.0, 19.0)].map(|(presses, its)| meets(24, 3, presses, its, &pieces)), [0, 0, 3, 3]);
    }

    /// An object with the velocity of the vehicle and without contact pressure is not struck. With a different velocity,
    /// or pressed, it is.
    #[test]
    fn an_object_that_travels_with_the_vehicle_is_no_contact() {
        let game = |its: f32, presses: f32| {
            crate::vh::fake::game(Box::new(move |id, of| {
                let tells = |[x, y, z]: Vector| Some([u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32, z.to_bits().into()]);
                match id {
                    COLLIDED => Some([1, 0]),
                    WITH => {
                        // SAFETY: 16 bytes into the buffer passed by `touches`, like the title's native.
                        unsafe { (of[2] as *mut [u64; 2]).write([77, 5]) };
                        Some([1, 0])
                    }
                    TYPE => Some([3, 0]),
                    NORMAL => tells([1.0, 0.0, 0.0]),
                    PRESSES => Some([u64::from(f32::to_bits(presses)), 0]),
                    SPEED_VECTOR => tells([0.0, its, 0.0]),
                    _ => None,
                }
            }))
        };
        for (its, presses, is) in [(20.0, 0.05, Touches::Nothing), (19.2, 1.0, Touches::Nothing), (19.8, 4.5, Touches::Nothing), (19.2, 4.5, Touches::Other), (20.0, 500.0, Touches::Other), (14.0, 0.0, Touches::Other), (0.0, 0.0, Touches::Other)] {
            let api = game(its, presses);
            let mut rubbing = Rubbing::NEW;
            assert_eq!(rubbing.finds(&api, [9, 1], [0.0, 20.0, 0.0]).0, is, "{its} m/s, {presses}");
        }
        // An object at rest, struck head-on at a low speed: the normal is the direction of travel, and nothing slides.
        for (speed, is) in [(1.5, Touches::Nothing), (3.0, Touches::Other), (3.9, Touches::Other)] {
            let mut rubbing = Rubbing::NEW;
            assert_eq!(rubbing.finds(&game(0.0, 4.0), [9, 1], [speed, 0.0, 0.0]).0, is, "{speed} m/s");
        }
    }

    #[test]
    fn the_faster_it_goes_the_harder_it_meets_what_it_only_touches() {
        for touches in [Touches::Vehicle, Touches::Person, Touches::Other, Touches::Map] {
            let all = [0.4, 1.0, 4.0, 12.0, 25.0, 40.0].map(|fast| least(touches, fast));
            assert!(all[0] == 0.0 && all.windows(2).all(|w| w[1] > w[0]) && (0.38..0.62).contains(&all[5]), "{touches:?}: {all:?}");
        }
        assert_eq!((least(Touches::Nothing, 30.0), least(Touches::Person, 0.8)), (0.0, 0.0));
    }

    /// The title's answers about another entity that goes north at `its` (m/s) and is touched, or not.
    fn other(of_type: u64, its: f32, on: bool) -> Api {
        crate::vh::fake::game(Box::new(move |id, of| {
            let tells = |[x, y, z]: Vector| Some([u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32, z.to_bits().into()]);
            match id {
                COLLIDED => Some([on.into(), 0]),
                WITH => {
                    // SAFETY: 16 bytes into the buffer passed by `touches`, like the title's native.
                    unsafe { (of[2] as *mut [u64; 2]).write([77, 5]) };
                    Some([1, 0])
                }
                TYPE => Some([of_type, 0]),
                NORMAL => tells([0.0, 1.0, 0.0]),
                PRESSES => Some([u64::from(1000.0f32.to_bits()), 0]),
                SPEED_VECTOR => tells([0.0, its, 0.0]),
                COORDS => tells([0.0; 3]),
                _ => None,
            }
        }))
    }

    /// One frame of a vehicle that goes north at `ours` (m/s).
    fn frame(rubs: &mut Rubbing, api: &Api, ours: f32, at: f64) -> Rubs {
        rubs.step(api, [9, 1], [0.0, ours, 0.0], [0.0, 1.0], touches(api, [9, 1]), at)
    }

    /// Its contacts with such an entity, 25 times per second for 10 s; `touching`: whether they touch in this frame.
    fn nudges(of_type: u64, ours: f32, its: f32, touching: impl Fn(u32) -> bool) -> Vec<Rubs> {
        let mut rubs = Rubbing::NEW;
        (0..250).map(|i| frame(&mut rubs, &other(of_type, its, touching(i)), ours, 50.0 + 0.04 * f64::from(i))).collect()
    }

    /// The severity follows the speed at which the two meet: a vehicle at rest is struck by another one as hard as it would
    /// strike that one. A person who runs against it does not count.
    #[test]
    fn a_vehicle_at_rest_is_struck_by_another_one() {
        let meets = |of_type: u64, ours: f32, its: f32| nudges(of_type, ours, its, |i| i == 5)[5].least;
        let same = [meets(2, 0.0, 4.4), meets(2, 4.4, 0.0), meets(2, 0.0, -4.4)];
        assert!(same.iter().all(|least| (least - same[0]).abs() < 1e-5 && *least > 0.18), "{same:?}");
        assert!(meets(2, 3.0, -3.0) > meets(2, 3.0, 0.0) && meets(2, 12.0, 12.0) >= meets(3, 12.0, 0.0) * 0.8);
        assert_eq!((meets(1, 0.0, 3.0), meets(2, 0.2, 0.0)), (0.0, 0.0));
        // The vehicle has been slowed by the contact when it is first seen. The speed of an earlier ride does not count.
        for (later, most) in [(0.04, 1.0), (3.0, 0.0)] {
            let mut rubs = Rubbing::NEW;
            frame(&mut rubs, &other(2, 0.0, false), 5.0, 50.0);
            let least = frame(&mut rubs, &other(2, 0.0, true), 0.1, 50.0 + later).least;
            assert!(least <= most && (least > 0.18 || most == 0.0), "{later} s later: {least}");
        }
    }

    /// Two vehicles that push each other along slowly lose contact again and again: one contact, until they have been apart for
    /// longer. At speed each contact is a new one.
    #[test]
    fn vehicles_that_rest_against_each_other_have_one_contact() {
        let met = |ours: f32, touching: &dyn Fn(u32) -> bool| nudges(2, ours, 0.0, touching).last().unwrap().met;
        // Contact for 0.4 s, none for 0.6 s, and so on.
        let on_and_off = |i: u32| i % 25 < 10;
        assert_eq!([0.6, 1.2, 1.6].map(|ours| met(ours, &on_and_off)), [1; 3]);
        assert_eq!(met(8.0, &on_and_off), 10);
        // Apart for 1.6 s.
        assert_eq!(met(1.2, &|i| i < 10 || (50..60).contains(&i)), 2);
    }
}
