//! Detection of footfalls on a treadmill and of pedal strokes on an exercise bike, for haptics/cardio.rs. On both
//! machines the player does not move in the world and no foot comes to rest, so that the step detection does not apply
//! directly:
//!
//! - On a treadmill the foot on the belt moves backwards at the speed of the belt, which is the median velocity of
//!   the lower foot. In a frame of reference that moves with the belt the player walks as on the ground, and the
//!   footfalls are those of steps.rs.
//! - On a bike the feet move on circles. A stroke is reported when the foot passes the middle of its height on its way
//!   down.
//!
//! The title has a haptic sound for a footfall on a treadmill that it uses on no other known occasion
//! (haptics/cardio.rs). It identifies the treadmill. Without it, the paths of the feet decide: on a bike they are about
//! as high as long.

use std::collections::VecDeque;

use crate::haptics::cardio::{Contact, On};
use crate::steps::Feet;

type Place = [f32; 3];

/// Periods over which the paths of the feet and the speed of the belt are evaluated (s): longer than a full cycle of a
/// slow walk, and longer than one step. Nothing is reported before the third value.
const PATHS: f64 = 1.8;
const SPEED: f64 = 1.0;
const LEAST: f64 = 0.7;
/// Minimum speed of a belt (m/s). It has stopped if the lower foot was slower than this share of its speed, or than
/// this speed (m/s), for this long (s): the median follows only later.
const MOVES: f32 = 0.35;
const STOPS: (f32, f32, f64) = (0.25, 0.30, 0.15);
/// Paths of the feet on a bike: minimum height (m), range of the ratio of length to height, and maximum correlation of
/// the heights of the two feet, which move in opposite phase.
const HIGH: f32 = 0.20;
const ROUND: [f32; 2] = [0.55, 1.5];
const OPPOSITE: f32 = -0.15;
/// Shares of the height of the path: above the first one the foot counts as lifted; at the second one, on its way down,
/// the stroke is reported.
const STROKE: [f32; 2] = [0.65, 0.5];
/// Time between two footfalls (s) at which they have their full strength, and the lowest one: single steps are weaker
/// the faster the player runs.
const APART: [f32; 2] = [0.50, 0.28];

/// One frame: time, positions of the feet, and horizontal velocity of the lower one (m/s).
#[derive(Clone, Copy)]
struct Look {
    at: f64,
    feet: [Place; 2],
    pace: [f32; 2],
}

/// Path of one foot over the evaluated period: lowest height, vertical and horizontal extent (m).
#[derive(Clone, Copy)]
struct Path {
    low: f32,
    height: f32,
    length: f32,
}

/// A player on a machine. Independent of the game.
pub(crate) struct Machine {
    now: f64,
    since: f64,
    looks: VecDeque<Look>,
    /// Step detection in the belt's frame of reference, the origin of that frame, and how far it has moved (m).
    feet: Feet,
    from: Place,
    shift: [f32; 2],
    /// Whether each foot has been in the upper part of its path since its last stroke.
    up: [bool; 2],
    /// Time of the last contact (s).
    last: f64,
    /// For the log: number of footfalls and of strokes, sums of the time between two of them (s) and of the belt's
    /// speed.
    told: ([u32; 2], [f32; 2]),
}

impl Machine {
    pub(crate) const NEW: Self =
        Self { now: 0.0, since: 0.0, looks: VecDeque::new(), feet: Feet::NEW, from: [0.0; 3], shift: [0.0; 2], up: [false; 2], last: -9.0, told: ([0; 2], [0.0; 2]) };

    /// The player is not on a machine. Returns the log line of the exercise that ended.
    pub(crate) fn rest(&mut self) -> Option<String> {
        if self.looks.is_empty() {
            return None;
        }
        let ([steps, strokes], [between, pace]) = self.told;
        *self = Self { now: self.now, since: self.now, ..Self::NEW };
        let many = steps + strokes;
        let each = 1.0 / many.max(1) as f32;
        (many > 0).then(|| format!("cardio: {steps} footfalls on a belt, {strokes} pedal strokes, {:.2} s apart, belt at {:.1} m/s", between * each, pace * each))
    }

    /// Velocity of the belt (m/s): the median of that of the lower foot.
    fn belt(&self) -> [f32; 2] {
        [0, 1].map(|x| {
            let mut all: Vec<f32> = self.looks.iter().rev().take_while(|l| self.now - l.at < SPEED).map(|l| l.pace[x]).collect();
            let middle = all.len() / 2;
            if all.is_empty() { 0.0 } else { *all.select_nth_unstable_by(middle, f32::total_cmp).1 }
        })
    }

    fn path(&self, foot: usize) -> Path {
        let (low, high) = self.looks.iter().fold(([f32::MAX; 3], [f32::MIN; 3]), |(low, high), l| {
            (std::array::from_fn(|i| low[i].min(l.feet[foot][i])), std::array::from_fn(|i| high[i].max(l.feet[foot][i])))
        });
        Path { low: low[2], height: high[2] - low[2], length: (high[0] - low[0]).hypot(high[1] - low[1]) }
    }

    /// Correlation of the heights of the two feet, -1 to 1.
    fn alike(&self) -> f32 {
        let many = self.looks.len() as f32;
        let middle = [0, 1].map(|foot| self.looks.iter().map(|l| l.feet[foot][2]).sum::<f32>() / many);
        let [both, left, right] = self.looks.iter().fold([0.0f32; 3], |sums, l| {
            let [a, b] = [0, 1].map(|foot| l.feet[foot][2] - middle[foot]);
            [sums[0] + a * b, sums[1] + a * a, sums[2] + b * b]
        });
        both / (left * right).sqrt().max(1e-9)
    }

    /// Processes one frame of `dt` seconds with the positions of the player's centre and of the left and the right
    /// foot. `heard`: the title has just played its sound of a footfall on a treadmill.
    pub(crate) fn step(&mut self, dt: f32, body: Place, feet: [Place; 2], heard: bool) -> Option<Contact> {
        if !(dt > 0.0) || !body.iter().chain(feet.as_flattened()).all(|x| x.is_finite()) {
            return None;
        }
        self.now += f64::from(dt);
        let was = self.looks.back().map(|l| l.feet);
        if was.is_none() {
            (self.from, self.since) = (body, self.now);
        }
        let low = usize::from(feet[1][2] < feet[0][2]);
        let pace = was.map_or([0.0; 2], |was| [0, 1].map(|x| (feet[low][x] - was[low][x]) / dt));
        self.looks.push_back(Look { at: self.now, feet, pace });
        while self.looks.front().is_some_and(|l| self.now - l.at > PATHS) {
            self.looks.pop_front();
        }
        let belt = self.belt();
        self.shift = [0, 1].map(|x| self.shift[x] - belt[x] * dt);
        let on = |at: Place| [at[0] - self.from[0] + self.shift[0], at[1] - self.from[1] + self.shift[1], at[2]];
        let lands = self.feet.lands(dt, on(body), feet.map(on));
        let was = was?;
        if self.now - self.since < LEAST {
            return None;
        }
        let paths = [self.path(0), self.path(1)];
        let circles = !heard && paths.iter().all(|p| p.height >= HIGH && (ROUND[0]..ROUND[1]).contains(&(p.length / p.height)));
        let speed = belt[0].hypot(belt[1]);
        let (on, right, after) = if circles {
            if self.alike() > OPPOSITE {
                return None;
            }
            let (right, after) = [0, 1].into_iter().filter_map(|i| Some((i == 1, self.stroke(i, paths[i], dt, was[i][2], feet[i][2])?))).last()?;
            (On::Pedals, right, after)
        } else {
            let slow = |l: &Look| l.pace[0].hypot(l.pace[1]) < (STOPS.0 * speed).max(STOPS.1);
            if speed < MOVES || self.looks.iter().rev().take_while(|l| self.now - l.at < STOPS.2).all(slow) {
                return None;
            }
            let (right, after) = lands.into_iter().enumerate().filter_map(|(i, lands)| Some((i == 1, lands?.after))).last()?;
            (On::Belt, right, after)
        };
        let at = self.now + f64::from(after);
        let apart = (at - std::mem::replace(&mut self.last, at)) as f32;
        if apart < 2.0 {
            let (many, sums) = &mut self.told;
            many[usize::from(circles)] += 1;
            *sums = [sums[0] + apart, sums[1] + speed];
        }
        Some(Contact { on, right, hard: ((apart - APART[1]) / (APART[0] - APART[1])).clamp(0.0, 1.0), after })
    }

    /// The stroke of one foot that moved from the height `was` to `is` (m) in this frame: the time until it (s).
    fn stroke(&mut self, foot: usize, path: Path, dt: f32, was: f32, is: f32) -> Option<f32> {
        let [lifted, middle] = STROKE.map(|share| path.low + share * path.height);
        self.up[foot] |= is > lifted;
        // Reported one frame in advance, if the foot reaches that height before the next one.
        let falls = (was - is) / dt;
        let after = if is <= middle { 0.0 } else if falls > 0.0 { (is - middle) / falls } else { f32::MAX };
        (self.up[foot] && after <= dt).then(|| {
            self.up[foot] = false;
            after
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steps::tests::{DASH, RUN, STROLL, Way};
    use std::f32::consts::TAU;

    /// Positions of the player's centre and feet.
    type Pose = (Place, [Place; 2]);

    /// A gait on a belt that moves towards -x: as on the ground, without the way that the player covers there.
    fn treads(way: Way, t: f32) -> Pose {
        let (body, feet) = way.at(t);
        let back = |at: Place| [at[0] - way.pace * t + 812.0, at[1] - 1490.0, at[2] + 11.0];
        (back(body), feet.map(back))
    }

    /// A bike with cranks of 17 cm, at so many turns per second.
    fn pedals(t: f32, rate: f32) -> Pose {
        let foot = |half: f32| {
            let turn = TAU * (t * rate + half);
            [812.0 + 0.17 * turn.sin(), 0.1 - half * 0.4, 11.5 + 0.17 * turn.cos()]
        };
        ([812.0, 0.0, 12.2], [foot(0.0), foot(0.5)])
    }

    /// Runs a machine for `seconds` at this frame rate, with frames of varying duration and positions with an error of
    /// 2 mm. Returns each contact with its time, and the log line of the exercise.
    fn runs(fps: f32, seconds: f32, heard: bool, of: impl Fn(f32) -> Pose) -> (Vec<(f32, Contact)>, Option<String>) {
        let (mut machine, mut all, mut t, mut n) = (Machine::NEW, vec![], 0.0, 0);
        while t < seconds {
            n += 1;
            let dt = (1.0 + 0.1 * (n as f32 * 1.7).sin()) / fps;
            t += dt;
            let (body, feet) = of(t);
            let feet = [0, 1].map(|i| [0, 1, 2].map(|x| feet[i][x] + 0.002 * (n as f32 * (2.9 + x as f32) + i as f32).sin()));
            all.extend(machine.step(dt, body, feet, heard).map(|c| (t + c.after, c)));
        }
        let line = machine.rest();
        (all, line)
    }

    /// Each footfall on a treadmill is reported once and in time at every gait, whether the title's sound is heard or
    /// not.
    #[test]
    fn each_footfall_on_a_treadmill_is_reported_once() {
        for (name, way) in [("walk", STROLL), ("jog", RUN), ("sprint", DASH)] {
            for fps in [28.0, 40.0, 60.0, 144.0] {
                for heard in [true, false] {
                    let (all, line) = runs(fps, 14.0, heard, |t| treads(way, t));
                    let due: Vec<_> = way.touches(13.8).into_iter().filter(|d| d.0 > 3.0).collect();
                    let near = |d: &(f32, usize)| all.iter().filter(|a| usize::from(a.1.right) == d.1 && (a.0 - d.0).abs() < 0.09).count();
                    let missed = due.iter().filter(|d| near(d) != 1).count();
                    let late: Vec<f32> = due.iter().filter_map(|d| all.iter().find(|a| usize::from(a.1.right) == d.1 && (a.0 - d.0).abs() < 0.09).map(|a| 1000.0 * (a.0 - d.0))).collect();
                    let mean = late.iter().sum::<f32>() / late.len() as f32;
                    let extra = all.iter().filter(|a| (3.1..13.7).contains(&a.0) && !due.iter().any(|d| usize::from(a.1.right) == d.1 && (a.0 - d.0).abs() < 0.09)).count();
                    println!("{name} at {fps}, heard {heard}: {} due, {missed} missed, {extra} extra, {mean:.0} ms late; {line:?}", due.len());
                    assert!((missed, extra) == (0, 0) && mean.abs() < 30.0 && all.iter().all(|a| a.1.on == On::Belt), "{name} at {fps}, heard {heard}: {all:?}");
                }
            }
        }
    }

    /// The faster the gait, the weaker each footfall.
    #[test]
    fn faster_footfalls_are_weaker() {
        let [walk, jog, sprint] = [STROLL, RUN, DASH].map(|way| runs(60.0, 12.0, true, |t| treads(way, t)).0.last().unwrap().1.hard);
        assert!(walk == 1.0 && (0.2..0.7).contains(&jog) && sprint < 0.05, "{walk}, {jog}, {sprint}");
    }

    /// The belt changes its speed while the player is on it: footfalls continue within 1.5 s.
    #[test]
    fn the_speed_of_the_belt_may_change() {
        let change = 6.0;
        let (all, _) = runs(30.0, 14.0, true, |t| if t < change { treads(STROLL, t) } else { treads(RUN, t - change) });
        let count = |from: f32, to: f32| all.iter().filter(|a| (from..to).contains(&a.0)).count() as f32;
        assert!((count(3.0, 6.0) - 3.0 * STROLL.steps).abs() <= 1.0 && (count(7.5, 13.5) - 6.0 * RUN.steps).abs() <= 1.0, "{} {}", count(3.0, 6.0), count(7.5, 13.5));
    }

    /// On a bike, one stroke per half turn, by the foot that moves down.
    #[test]
    fn each_half_turn_of_the_pedals_is_one_stroke() {
        for rate in [0.7, 1.2, 1.7] {
            for fps in [28.0, 60.0, 144.0] {
                let (all, line) = runs(fps, 12.0, false, |t| pedals(t, rate));
                let late: Vec<_> = all.iter().filter(|a| a.0 > 2.5).collect();
                assert!((late.len() as f32 - 2.0 * rate * 9.5).abs() < 3.0 && late.windows(2).all(|w| w[0].1.right != w[1].1.right), "{rate}, {fps}: {}, {line:?}", late.len());
                for (t, contact) in late {
                    let of = |t: f32| pedals(t, rate).1[usize::from(contact.right)][2] - 11.5;
                    assert!(contact.on == On::Pedals && of(*t).abs() < 0.05 && of(t + 0.02) < of(t - 0.02), "{rate}, {fps}: {}", of(*t));
                }
            }
        }
    }

    /// Nothing is reported for feet that stand still, or that move together (a leg press).
    #[test]
    fn other_machines_are_ignored() {
        let still = |_: f32| ([0.0, 0.0, 1.0], [[-0.1, 0.0, 0.1], [0.1, 0.0, 0.1]]);
        let press = |t: f32| {
            let (y, z) = (0.15 * (t * 3.0).sin(), 0.5 + 0.15 * (t * 3.0).cos());
            ([0.0, 0.0, 1.0], [[-0.1, y, z], [0.1, y, z]])
        };
        for heard in [false, true] {
            assert!(runs(60.0, 10.0, heard, still).0.is_empty());
        }
        assert!(runs(60.0, 10.0, false, press).0.is_empty());
        let mut machine = Machine::NEW;
        assert_eq!(machine.step(0.016, [f32::NAN; 3], [[f32::NAN; 3]; 2], true), None);
        assert_eq!(machine.rest(), None);
    }

    /// Reports end as soon as the player stops, and the log line has the totals.
    #[test]
    fn nothing_is_reported_after_the_end() {
        let (all, line) = runs(60.0, 9.0, false, |t| treads(RUN, t.min(6.0)));
        assert!(all.iter().any(|a| a.0 > 5.5) && all.iter().all(|a| a.0 < 6.3), "{all:?}");
        // The estimated speed of the belt is within 10% of that of the simulation, 3.1 m/s.
        assert_eq!(line.as_deref(), Some("cardio: 14 footfalls on a belt, 0 pedal strokes, 0.37 s apart, belt at 2.9 m/s"));
    }
}
