//! Detects that something large near the player falls over because the player has pushed or struck it: a ladder, a screen, a
//! shelf. haptics/small.rs generates one knock as it hits the ground, and a weaker one if it bounces.
//!
//! The title's memory is only read: the list of the objects near the player (switches.rs), and position, axes and box of each. The
//! lower end of such an object can stay where it is, so its highest point is followed instead of its position: it comes down
//! faster and faster and stops suddenly. Objects that a ped carries or drops are in falls.rs, and what lies on the ground and is
//! kicked about does not come down far enough to count.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use crate::building_doors::{PERSON, Placed, THING, corners, dot, less, placed};
use crate::falls::{Sort, THINGS, named};
use crate::ground::{clock, hit, player_ped};
use crate::haptics::feet::Ground;
use crate::haptics::fittings::Side;
use crate::haptics::small::{Does, Made, does};
use crate::haptics::{fists, fittings, measure, melee};
use crate::switches::{objects, place_of};
use crate::touch::{Touches, touches};
use crate::vh::Api;

type Place = [f32; 3];

/// Length of the longest side (m): from which on an object is followed; at which the level is highest; and the limit above which it
/// is a building.
const LONG: [f32; 3] = [0.8, 2.6, 9.0];
/// Its highest point falls at this speed at the beginning, and reaches at least the second one (m/s); it has stopped at less than
/// this share of the highest speed, after it has come down by at least `DROP` (m).
const FALLS: [f32; 2] = [0.35, 1.0];
const STOPS: f32 = 0.35;
const DROP: f32 = 0.30;
/// Its energy as it hits the ground, as a share of that of a free fall over the same height: it is no lift that stops.
const FREELY: f32 = 0.3;
const GRAVITY: f32 = 9.81;
/// The knock after a bounce: minimum speed (m/s), the range of time after the first one (s), and its level as a share of that.
const BOUNCE: (f32, [f64; 2], f32) = (0.6, [0.09, 1.2], 0.45);
/// An object that has fallen counts again after it has been at rest for this long (s).
const RESTS: f64 = 2.0;
/// Time for which a push or a blow counts (s); distance from the box of the object up to which the player has pushed it, and up to
/// which the next one of a row counts, that is knocked over by another one (m).
const LATELY: f64 = 2.0;
const NEAR: f32 = 1.2;
const ROW: f32 = 3.5;
/// Distance up to which the level is highest, and from which on there is no knock (m).
const CLOSE: f32 = 1.5;
const NOTHING: f32 = 5.0;
/// Level of the smallest object relative to that of the largest one (-8 dB).
const SMALLEST: f32 = 0.4;
/// Maximum number of knocks per second.
const PER_SECOND: usize = 3;
/// Interval at which the list of the objects is read (s), the longest interval between two frames (s), and the maximum number of
/// objects that are followed.
const LIST_EVERY: f64 = 0.25;
const GAP: f64 = 0.3;
const MOST: usize = 10;

/// What a fall of an object leads to.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Is {
    /// It has begun to fall.
    Falls,
    /// It hits the ground: the speed of its highest point (m/s), and by how much that has come down (m).
    Lands(f32, f32),
    Bounces,
}

/// Follows the highest point of one object.
#[derive(Clone, Copy, Default, Debug)]
struct Top {
    /// Time (s) and height (m) in the last frame.
    was: Option<(f64, f32)>,
    /// Height from which it falls, and the highest speed since.
    falls: Option<(f32, f32)>,
    /// When it hit the ground, and whether it has bounced; and when it last moved (s).
    landed: Option<(f64, bool)>,
    moved: f64,
}

impl Top {
    fn step(&mut self, at: f64, high: f32) -> Option<Is> {
        let Some((then, was)) = self.was.filter(|w| (0.0..GAP).contains(&(at - w.0))) else {
            *self = Self { was: Some((at, high)), moved: at, ..Self::default() };
            return None;
        };
        let took = (at - then) as f32;
        // The title's clock does not advance, for example in a menu.
        if took < 0.004 {
            return None;
        }
        self.was = Some((at, high));
        let down = (was - high) / took;
        if down.abs() > 0.1 {
            self.moved = at;
        }
        if let Some((landed, bounced)) = self.landed {
            let since = at - landed;
            if at - self.moved > RESTS {
                (self.landed, self.falls) = (None, None);
            } else if !bounced && since < BOUNCE.1[1] {
                let fast = self.falls.map_or(0.0, |f| f.1).max(down);
                self.falls = Some((high, fast));
                if since > BOUNCE.1[0] && fast >= BOUNCE.0 && down < STOPS * fast {
                    self.landed = Some((landed, true));
                    return Some(Is::Bounces);
                }
            }
            return None;
        }
        let Some((from, fast)) = &mut self.falls else {
            return (down > FALLS[0]).then(|| {
                self.falls = Some((was, down));
                Is::Falls
            });
        };
        *fast = fast.max(down);
        if down >= STOPS * *fast {
            return None;
        }
        let (fast, drop) = (*fast, *from - high);
        self.falls = None;
        (fast >= FALLS[1] && drop >= DROP && fast * fast >= FREELY * 2.0 * GRAVITY * drop).then(|| {
            self.landed = Some((at, false));
            Is::Lands(fast, drop)
        })
    }
}

/// Lowest and highest point of an object (m).
fn extent(is: &Placed, [low, high]: &[Place; 2]) -> [f32; 2] {
    is.axes.iter().enumerate().fold([is.at[2]; 2], |[least, most], (k, axis)| {
        let ends = [axis[2] * low[k], axis[2] * high[k]];
        [least + ends[0].min(ends[1]), most + ends[0].max(ends[1])]
    })
}

/// Distance from a point to the box of an object (m), without regard to the height.
fn off(is: &Placed, corners: &[Place; 2], from: Place) -> f32 {
    let to = less(from, is.at);
    let out = [0, 1, 2].map(|k| {
        let along = dot(to, is.axes[k]);
        along - along.clamp(corners[0][k], corners[1][k])
    });
    let apart: Place = std::array::from_fn(|i| (0..3).map(|k| out[k] * is.axes[k][i]).sum());
    apart[0].hypot(apart[1])
}

/// Level of a knock by the length of the object and by its distance (0 to 1).
fn strong(long: f32, away: f32) -> f32 {
    let part = ((long - LONG[0]) / (LONG[1] - LONG[0])).clamp(0.0, 1.0);
    SMALLEST.powf(1.0 - part) * ((NOTHING - away) / (NOTHING - CLOSE)).clamp(0.0, 1.0)
}

/// Its material, by the name and the haptic class of the ground of its surface. None: its impact is soft.
fn made_of(stuff: Option<(&str, Ground)>) -> Option<Made> {
    let Some((name, feels)) = stuff else { return Some(Made::Wood) };
    if ["plastic", "fibreglass", "polystyrene", "rubber", "cardboard"].iter().any(|light| name.contains(light)) {
        return Some(Made::Plastic);
    }
    match feels {
        Ground::Metal => Some(Made::Metal),
        Ground::Wood | Ground::Stone | Ground::Ice => Some(Made::Wood),
        _ => None,
    }
}

struct Tall {
    of: u32,
    at: usize,
    corners: [Place; 2],
    /// Longest side (m), and name of the model for the log.
    long: f32,
    model: u64,
    top: Top,
    /// The fall counts as caused by the player.
    counts: bool,
    /// Material and level of its first knock.
    made: Option<Made>,
    loud: f32,
}

struct Topples {
    all: Vec<Tall>,
    /// Objects that are not followed: small ones, and those that a ped has had.
    others: Vec<u32>,
    listed: f64,
    /// When the player last pushed or struck something of this size, and when an object last fell because of that (s).
    pushed: f64,
    fell: f64,
    /// Times of the last knocks (s).
    told: [f64; PER_SECOND],
}

impl Topples {
    const NEW: Self = Self { all: Vec::new(), others: Vec::new(), listed: f64::MIN, pushed: f64::MIN, fell: f64::MIN, told: [f64::MIN; PER_SECOND] };

    /// This object is not followed.
    fn leave(&mut self, of: u32) {
        if self.others.len() == 128 {
            self.others.clear();
        }
        self.others.push(of);
    }

    /// Whether another knock may be generated at this time (s).
    fn may(&mut self, at: f64) -> bool {
        let is = at - self.told[0] >= 1.0;
        if is {
            self.told.rotate_left(1);
            self.told[PER_SECOND - 1] = at;
        }
        is
    }

    /// Whether the player causes a fall that begins now at this distance from the player (m).
    fn causes(&self, at: f64, off: f32) -> bool {
        at - self.pushed < LATELY && (off < NEAR || at - self.fell < LATELY && off < ROW)
    }
}

/// Reads the list of the objects near the player: those that are large enough are followed, unless a ped has them.
fn list(base: usize, topples: &mut Topples, me: Place) {
    let Some(things) = Sort::new(base, THINGS) else { return };
    let near = objects(base);
    topples.all.retain(|t| near.contains(&t.of));
    for of in near {
        if topples.others.contains(&of) || topples.all.iter().any(|t| t.of == of) {
            continue;
        }
        let found = || {
            let at = things.address(of)?;
            let is = placed(at, THING).filter(|is| is.number == of)?;
            Some((at, is, corners(at, is.model)?))
        };
        let Some((at, is, corners)) = found() else { continue };
        let long = (0..3).map(|k| corners[1][k] - corners[0][k]).fold(0.0, f32::max);
        let away = less(is.at, me);
        if !(LONG[0]..LONG[2]).contains(&long) {
            topples.leave(of);
        } else if topples.all.len() < MOST && away[0].hypot(away[1]) < NOTHING + long {
            topples.all.push(Tall { of, at, corners, long, model: named(base, is.model).unwrap_or(0), top: Top::default(), counts: false, made: None, loud: 0.0 });
        }
    }
    let carried: Vec<u32> = topples.all.iter().map(|t| t.of).filter(|of| things.is_tied(*of)).collect();
    carried.iter().for_each(|of| topples.leave(*of));
    topples.all.retain(|t| !carried.contains(&t.of));
}

/// Queries to the title. The tests replace them.
trait Natives {
    /// Position of the object that the player touches.
    fn touched(&self) -> Option<Place>;
    /// Material of the surface of an object that lies on the ground.
    fn surface(&self, is: &Placed, corners: &[Place; 2]) -> Option<(&'static str, Ground)>;
}

struct Script<'a> {
    api: &'a Api,
    base: usize,
    ped: [u64; 2],
}

impl Natives for Script<'_> {
    fn touched(&self) -> Option<Place> {
        Some(touches(self.api, self.ped)).filter(|t| t.0 == Touches::Other).and_then(|t| place_of(self.api, t.1))
    }

    /// By rays from above: at its middle and at the edges of its longest side, as a ladder has gaps.
    fn surface(&self, is: &Placed, corners: &[Place; 2]) -> Option<(&'static str, Ground)> {
        let half = [0, 1, 2].map(|k| 0.5 * (corners[1][k] - corners[0][k]));
        let mut order = [0, 1, 2];
        order.sort_by(|a, b| half[*b].total_cmp(&half[*a]));
        let [low, high] = extent(is, corners);
        [(0.0, 0.0), (0.5, 0.92), (-0.5, -0.92), (0.0, 0.92)].into_iter().find_map(|(along, across)| {
            let mut aside = [0.0; 3];
            (aside[order[0]], aside[order[1]]) = (along * half[order[0]], across * half[order[1]]);
            let [x, y, _] = point(is, corners, aside);
            let (_, number) = crate::cover::thing(self.api, [x, y, high + 0.15], low - 0.05, self.ped)?;
            hit(self.base, number, 0).0
        })
    }
}

/// The middle of an object, moved along its own axes (m).
fn point(is: &Placed, corners: &[Place; 2], aside: Place) -> Place {
    std::array::from_fn(|i| is.at[i] + (0..3).map(|k| (0.5 * (corners[0][k] + corners[1][k]) + aside[k]) * is.axes[k][i]).sum::<f32>())
}

impl Topples {
    /// Processes a frame at `at` (s, on the title's clock). `struck`: the player hits something in this frame.
    fn frame(&mut self, base: usize, at: f64, me: &Placed, struck: bool, natives: &impl Natives) -> Vec<Does> {
        if at < self.listed {
            // Another save has been loaded: its clock starts anew.
            *self = Self::NEW;
        }
        if !(0.0..LIST_EVERY).contains(&(at - self.listed)) {
            self.listed = at;
            list(base, self, me.at);
        }
        let now: Vec<Option<Placed>> = self.all.iter().map(|t| placed(t.at, THING).filter(|is| is.number == t.of)).collect();
        let near = self.all.iter().zip(&now).any(|(t, is)| is.as_ref().is_some_and(|is| off(is, &t.corners, me.at) < NEAR));
        let touched = if near { natives.touched() } else { None };
        if near && struck || touched.is_some_and(|place| now.iter().flatten().any(|is| less(place, is.at).iter().all(|x| x.abs() < 0.1))) {
            self.pushed = at;
        }
        let (mut told, mut all, mut now) = (Vec::new(), std::mem::take(&mut self.all), now.into_iter());
        all.retain_mut(|t| {
            let Some(is) = now.next().flatten() else { return false };
            let Some(what) = t.top.step(at, extent(&is, &t.corners)[1]) else { return true };
            let away = off(&is, &t.corners, me.at);
            if what == Is::Falls {
                t.counts = self.causes(at, away);
            } else if t.counts {
                let first = what != Is::Bounces;
                let stuff = if first { natives.surface(&is, &t.corners) } else { None };
                (t.made, t.loud) = if first { (made_of(stuff), strong(t.long, away)) } else { (t.made, BOUNCE.2 * t.loud) };
                self.fell = at;
                let to = less(point(&is, &t.corners, [0.0; 3]), me.at);
                let aside = dot(to, me.axes[0]) / to[0].hypot(to[1]).max(0.3);
                let level = (15.0 * t.loud).round() as u8;
                let felt = level > 0 && t.made.is_some() && self.may(at);
                tell(format_args!("{:#x}, {:.1} m long, {}: {what:.1?}, {away:.1} m away, {aside:+.1} to the right, level {level}: {}", t.model, t.long, stuff.map_or("?", |s| s.0), if felt { "felt" } else { "none" }));
                told.extend(t.made.filter(|_| felt).map(|made| Does::Topples(made, Side::of(aside < -0.35, aside > 0.35), level)));
            } else if what != Is::Bounces {
                tell(format_args!("{:#x}, {:.1} m long: {what:.1?}, {away:.1} m away: not the player, {:.1} s after the last push", t.model, t.long, (at - self.pushed).min(99.0)));
            }
            true
        });
        self.all = all;
        told
    }
}

/// Called by small.rs each frame.
pub(crate) fn poll(api: &Api, ped: [u64; 2]) {
    static TOPPLES: Mutex<Topples> = Mutex::new(Topples::NEW);
    let mut topples = TOPPLES.lock().unwrap_or_else(|e| e.into_inner());
    let base = crate::title::base();
    let there = || Some((f64::from(clock(base)?) / 1000.0, placed(player_ped(base)?, PERSON)?));
    // Only on foot.
    let Some((at, me)) = Some(()).filter(|_| base != 0 && !crate::title::driving()).and_then(|_| there()) else {
        topples.all.clear();
        return;
    };
    let last = melee::last().max(fists::last());
    let struck = last != 0 && fittings::now().saturating_sub(last) < 4800;
    for what in topples.frame(base, at, &me, struck, &Script { api, base, ped }) {
        does(what);
    }
}

fn tell(what: std::fmt::Arguments) {
    static LINES: AtomicU32 = AtomicU32::new(0);
    if measure::ON && LINES.fetch_add(1, Relaxed) < 200 {
        tracing::info!("topples: {what}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LADDER: [Place; 2] = [[-0.22, -0.04, 0.0], [0.22, 0.04, 2.6]];

    /// The object after a turn by this angle (rad) about its lower edge: 0 is upright.
    fn turned(angle: f32) -> Placed {
        let (sin, cos) = angle.sin_cos();
        Placed { number: 1, model: 0, axes: [[1.0, 0.0, 0.0], [0.0, cos, -sin], [0.0, sin, cos]], at: [0.0, 1.0, 5.0] }
    }

    /// What is detected while the highest point moves like this (time in s -> height in m).
    fn seen(fps: f64, seconds: f64, high: impl Fn(f64) -> f32) -> Vec<(f64, Is)> {
        let mut top = Top::default();
        (0..(seconds * fps) as u64).filter_map(|n| { let t = n as f64 / fps; top.step(40.0 + t, high(t)).map(|is| (t, is)) }).collect()
    }

    /// A ladder that topples, as a rod about its lower end: the angle every millisecond. It bounces with a quarter of its speed.
    fn topples() -> (Vec<f32>, f64) {
        let (mut angle, mut speed, mut hit, mut all) = (0.08f32, 0.3f32, None, vec![0.0; 500]);
        for n in 0..3000 {
            speed += 1.5 * 9.81 / 2.6 * angle.sin() * 0.001;
            angle += speed * 0.001;
            if angle > std::f32::consts::FRAC_PI_2 {
                (angle, speed) = (std::f32::consts::FRAC_PI_2, if speed > 0.2 { -0.25 * speed } else { 0.0 });
                hit = hit.or(Some(0.5 + f64::from(n) / 1000.0));
            }
            all.push(angle);
        }
        (all, hit.unwrap())
    }

    #[test]
    fn a_ladder_that_topples_is_one_knock_and_a_smaller_one() {
        let (angles, hit) = topples();
        for fps in [30.0, 60.0, 144.0] {
            let all = seen(fps, 3.4, |t| extent(&turned(angles[(t * 1000.0) as usize]), &LADDER)[1]);
            println!("{fps} fps: {all:.2?}, it hits the ground at {hit:.2} s");
            // It can seem to begin several times while it is still slow.
            let all = &all[all.iter().rposition(|s| s.1 == Is::Falls).unwrap()..];
            assert!(matches!(all, [_, (_, Is::Lands(..)), (_, Is::Bounces)]), "{all:?}");
            let (at, Is::Lands(fast, drop)) = all[1] else { unreachable!() };
            assert!((0.0..2.2 / fps + 0.002).contains(&(at - hit)) && (5.0..10.0).contains(&fast) && (1.5..2.7).contains(&drop));
            assert!((0.09..0.8).contains(&(all[2].0 - at)));
        }
    }

    /// What the player touches, and the material.
    struct World(std::cell::Cell<Option<Place>>);

    impl Natives for World {
        fn touched(&self) -> Option<Place> {
            self.0.get()
        }

        fn surface(&self, _: &Placed, _: &[Place; 2]) -> Option<(&'static str, Ground)> {
            Some(("metal_thin", Ground::Metal))
        }
    }

    /// The same in the title's memory: only a ladder that nobody carries is followed, and it is felt if the player has pushed it.
    #[test]
    fn a_ladder_that_the_player_pushes_is_felt() {
        use crate::falls::tests::{Street, number};
        use crate::ground::tests::WHO;
        let (angles, hit) = topples();
        let runs = |touches: bool, struck: bool| {
            let mut street = Street::new();
            let t = &mut street.title;
            let base = t.base();
            let components = t.sorts((0x6_0000, 0xABB_EECC), WHO, &[(crate::switches::KNOWS, 0x200)]);
            t.put(components[0] + crate::switches::LIST.0, base + crate::switches::LIST.1);
            // A ladder, another one that a ped carries, one far away, and a phone.
            for (i, n) in [2, 3, 4, 1].into_iter().enumerate() {
                t.put(components[0] + crate::switches::LIST.0 + 8 + 4 * i, number(THINGS, n));
            }
            t.put(components[0] + crate::switches::LIST.0 + 8 + 4 * 24, 4u32);
            let model = t.lump(0x60);
            t.put(model + 0x30, [[LADDER[0][0], LADDER[0][1], LADDER[0][2], 0.0], [LADDER[1][0], LADDER[1][1], LADDER[1][2], 0.0]]);
            let stands = |street: &Street, at: usize, place: Place, angle: f32| {
                street.stands(at, place);
                let axes = turned(angle).axes;
                street.title.put(at + 0x40, [axes[0], axes[1], axes[2]].map(|a| [a[0], a[1], a[2], 0.0]));
            };
            [2, 3, 4].iter().for_each(|n| street.title.put(street.at(THINGS, *n) + 0x20, model));
            street.tie((THINGS, 3), Some(1), None, None);
            let me = street.title.player;
            stands(&street, me, [0.0, 0.0, 1.0], 0.0);
            stands(&street, street.at(THINGS, 1), [0.3, 0.3, 0.0], 0.0);
            stands(&street, street.at(THINGS, 3), [0.8, 0.5, 0.0], 0.0);
            stands(&street, street.at(THINGS, 4), [40.0, 0.5, 0.0], 0.0);
            let (mut topples, mut told) = (Topples::NEW, Vec::new());
            for n in 0..200 {
                let t = f64::from(n) / 60.0;
                stands(&street, street.at(THINGS, 2), [0.4, 0.8, 0.0], angles[(t * 1000.0) as usize]);
                let me = placed(me, PERSON).unwrap();
                let its = placed(street.at(THINGS, 2), THING).unwrap().at;
                let world = World(std::cell::Cell::new(Some(its).filter(|_| touches && t < 0.6)));
                told.extend(topples.frame(base, 60.0 + t, &me, struck && t < 0.5, &world).into_iter().map(|what| (t, what)));
                assert_eq!(topples.all.iter().map(|t| t.of).collect::<Vec<_>>(), [number(THINGS, 2)]);
            }
            told
        };
        for (touches, struck) in [(true, false), (false, true)] {
            let told = runs(touches, struck);
            assert!(matches!(told[..], [(_, Does::Topples(Made::Metal, Side::Both, 15)), (_, Does::Topples(Made::Metal, Side::Both, 7))]), "{told:?}");
            assert!((0.0..0.05).contains(&(told[0].0 - hit)));
        }
        assert!(runs(false, false).is_empty());
    }

    /// The platform of a lift that goes down and stops is not a fall.
    #[test]
    fn a_lift_that_stops_has_no_knock() {
        for (fast, far) in [(1.5f32, 3.0f32), (2.5, 6.0), (4.0, 12.0)] {
            let high = |t: f64| far - (fast * (t as f32 - 0.5).max(0.0)).min(far);
            assert!([30.0, 60.0].iter().all(|fps| seen(*fps, 5.0, &high).iter().all(|s| !matches!(s.1, Is::Lands(..)))), "{fast} m/s");
        }
    }

    /// The clock of another save may be earlier: nothing from before counts there.
    #[test]
    fn loading_another_save_resets_the_state() {
        let mut topples = Topples { listed: 5400.0, pushed: 5400.0, fell: 5400.0, told: [5400.0; PER_SECOND], ..Topples::NEW };
        let me = turned(0.0);
        assert!(topples.frame(0, 30.0, &me, false, &World(std::cell::Cell::new(None))).is_empty());
        assert!(topples.may(30.0) && !topples.causes(30.0, 0.5));
    }

    #[test]
    fn what_does_not_fall_over_has_no_knock() {
        let lands = |high: &dyn Fn(f64) -> f32| [30.0, 60.0].iter().any(|fps| seen(*fps, 3.0, high).iter().any(|s| s.1 != Is::Falls));
        // It wobbles and stands again, it is pushed along, lowered slowly, or lies on the ground and is kicked.
        let wobbles = |t: f64| extent(&turned(if t < 1.0 { 0.0 } else { 0.18 * ((t - 1.0) * 6.0).sin().abs() as f32 }), &LADDER)[1];
        assert!(!lands(&wobbles) && !lands(&|_| 2.6) && !lands(&|t| 3.0 - 0.6 * (t as f32 - 1.0).clamp(0.0, 1.5)));
        assert!(!lands(&|t| { let t = (t - 1.0) % 0.4; 0.1 + if t > 0.0 { (1.4 * t - 4.9 * t * t).max(0.0) as f32 } else { 0.0 } }));
        // A frame that takes long is no fall.
        let mut top = Top::default();
        assert!([(0.0, 2.6), (0.02, 2.6), (0.60, 0.1), (0.62, 0.1), (0.64, 0.1)].iter().all(|(t, high)| top.step(*t, *high).is_none()));
    }

    #[test]
    fn it_counts_if_the_player_has_pushed_it() {
        let mut topples = Topples::NEW;
        assert!(!topples.causes(100.0, 0.5));
        topples.pushed = 100.0;
        assert_eq!([(100.5, 0.6), (101.9, 1.1), (102.1, 0.6), (100.5, 2.0)].map(|(at, off)| topples.causes(at, off)), [true, true, false, false]);
        // The next one of a row, which the first one knocks over.
        topples.fell = 100.9;
        assert_eq!([(101.0, 2.0), (101.0, 4.0), (103.0, 2.0)].map(|(at, off)| topples.causes(at, off)), [true, false, false]);
        // Three knocks a second.
        assert_eq!([0.0, 0.1, 0.2, 0.3, 0.9, 1.05, 1.06].map(|t| topples.may(200.0 + t)), [true, true, true, false, false, true, false]);
    }

    #[test]
    fn its_level_follows_its_size_and_distance() {
        let level = |long: f32, away: f32| strong(long, away);
        assert!((level(2.6, 0.5) - 1.0).abs() < 0.01 && (level(0.8, 0.5) - 0.4).abs() < 0.01 && (level(4.0, 3.25) - 0.5).abs() < 0.01 && level(2.6, 5.0) == 0.0);
        // Upright and on the ground: its extent, and the distance from its box.
        let (stands, lies) = (turned(0.0), turned(std::f32::consts::FRAC_PI_2));
        let [low, high] = extent(&stands, &LADDER);
        assert!((low - 5.0).abs() < 0.01 && (high - 7.6).abs() < 0.01 && extent(&lies, &LADDER).iter().all(|z| (z - 5.0).abs() < 0.05));
        assert!((off(&stands, &LADDER, [0.0, 0.0, 6.0]) - 0.96).abs() < 0.01 && off(&lies, &LADDER, [0.0, 2.0, 6.0]) < 0.01 && (off(&lies, &LADDER, [1.22, 2.0, 6.0]) - 1.0).abs() < 0.01);
    }

    #[test]
    fn its_material_decides_on_the_knock() {
        use Ground::*;
        let all = [("metal_thin", Metal, Some(Made::Metal)), ("wood", Wood, Some(Made::Wood)), ("plastic_solid_small", Wood, Some(Made::Plastic)), ("fibreglass", Metal, Some(Made::Plastic)), ("ceramic", Stone, Some(Made::Wood)), ("cloth", Cloth, None)];
        assert!(all.iter().all(|(name, feels, is)| made_of(Some((name, *feels))) == *is) && made_of(None) == Some(Made::Wood));
    }
}
