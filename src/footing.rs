//! Detection of the moments on foot in which the ground gives way, for haptics/footing.rs. Called from steps.rs,
//! which tracks the player's movement and footfalls.
//!
//! - A sharp turn: the direction of movement changes by more than 70 degrees within 0.4 s while the player runs.
//! - A slide: the title has a task of its own for a player who loses hold on a slope that is too steep. Moving down
//!   while that task is active is a slide; it ends when the task does or when the player no longer moves down.

use crate::haptics::feet::Step;
use crate::haptics::footing::{self, Moment, What, firm};
use crate::vh::Api;

/// GET_IS_TASK_ACTIVE (ped, task) -> bool, and the task of losing hold on a slope.
const TASK_ACTIVE: u64 = 0x3855_BEAA_4F89_FCCE;
const SLOPE: u64 = 57;

/// Speeds (m/s) from which the player runs, and sprints.
const RUNS: f32 = 2.8;
const SPRINTS: f32 = 4.4;
/// Change of direction of a sharp turn (cosine of 70 degrees), the period in which it takes place (s), and the minimum
/// speed after it (m/s): below that the player stops.
const SHARP: f32 = 0.342;
const WITHIN: f64 = 0.4;
const GOES_ON: f32 = 1.5;
/// The player turns round (cosine of 120 degrees): this includes a moment of standing and takes longer (s).
const ROUND: f32 = -0.5;
const ROUND_WITHIN: f64 = 0.6;
/// Time constant with which the velocity is smoothed (s).
const SMOOTH: f32 = 0.05;
/// Minimum time between two turns (s); a turn within this time after the last one (s) is weaker by this factor.
const APART: f64 = 0.8;
const AGAIN: f64 = 4.0;
const WEAKER: f32 = 0.5;
/// Speed of the ground (m/s) by which it may change between two frames: the player steps onto something that moves.
const OTHER_GROUND: f32 = 0.5;

/// Downward speed (m/s) at which a slide begins, and below which it ends after a while (s).
const DOWN: f32 = 0.35;
const STILL: f32 = 0.15;
const STILL_FOR: f64 = 0.20;
/// Speed of the slowest and of the fastest slide (m/s).
const SLIDES: [f32; 2] = [0.5, 5.0];
/// A slide that continues within this time (s) is the same one; and the minimum duration of one that ends with a
/// contact (s).
const SAME: f64 = 0.8;
const LASTS: f64 = 0.35;
/// Interval between two queries of the ground during a slide (s).
const LOOKS: f64 = 0.25;

/// The player's movement in one frame.
#[derive(Clone, Copy, Default)]
pub(crate) struct Frame {
    /// Time (s of game time).
    pub now: f64,
    pub dt: f32,
    /// Velocity relative to the ground, and the velocity of the ground (m/s).
    pub pace: [f32; 3],
    pub ground: [f32; 3],
    /// Height of the right foot above the left one (m).
    pub right: f32,
    /// Nothing prevents a normal step (steps.rs); and nothing prevents a slide.
    pub walks: bool,
    pub on_feet: bool,
    pub stairs: bool,
}

/// A moment whose ground is still to be determined.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Came {
    what: What,
    hard: f32,
    right: bool,
    /// The player sprinted: a turn is also felt on firm ground.
    fast: bool,
}

/// Number of velocities kept: 0.6 s at 100 frames per second.
const PAST: usize = 64;

/// Detects the moments. Independent of the game except for [`Moments::asks`] and [`Moments::tells`].
pub(crate) struct Moments {
    /// Smoothed horizontal velocity, and its values over the last 0.6 s with their times.
    pace: Option<[f32; 2]>,
    past: [(f64, [f32; 2]); PAST],
    n: usize,
    ground: [f32; 3],
    turned: f64,
    /// The slope task is active.
    slope: bool,
    /// Start of the slide, and the time at which the player last moved down in it; the same for the end of the last
    /// one; and the ground under it with the time of the query.
    slide: Option<(f64, f64)>,
    slid: f64,
    under: (f64, Option<Step>),
    came: Option<Came>,
}

impl Moments {
    pub(crate) const NEW: Self = Self {
        pace: None, past: [(-9.0, [0.0; 2]); PAST], n: 0, ground: [0.0; 3], turned: -9.0, slope: false,
        slide: None, slid: -9.0, under: (-9.0, None), came: None,
    };

    /// The player is not on foot, or is another ped.
    pub(crate) fn rest(&mut self) {
        if self.slide.is_some() {
            footing::slide(None);
        }
        *self = Self::NEW;
    }

    /// Queries the title before a frame is evaluated: the task, while the player moves down.
    pub(crate) fn asks(&mut self, api: &Api, [a, b]: [u64; 2], speed: f32, rises: f32) {
        let was = self.slope;
        self.slope = (self.slide.is_some() || rises < -DOWN) && api.has(TASK_ACTIVE) && api.ask(TASK_ACTIVE, &[a, b, SLOPE])[0] & 0xFF != 0;
        if crate::haptics::measure::ON && self.slope && !was {
            tracing::info!("footing: the slope task is active, {speed:.1} m/s, {rises:.1} m/s upwards");
        }
    }

    /// Evaluates one frame.
    pub(crate) fn step(&mut self, frame: &Frame) {
        self.slides(frame);
        self.turns(frame);
    }

    /// Whether footfalls are part of a slide.
    pub(crate) fn sliding(&self) -> bool {
        self.slide.is_some()
    }

    fn slides(&mut self, f: &Frame) {
        let [x, y, z] = f.pace;
        let lower = f.right < 0.0;
        match &mut self.slide {
            None if self.slope && f.on_feet && z <= -DOWN => {
                self.slide = Some((f.now, f.now));
                if f.now - self.slid > SAME {
                    self.came = Some(Came { what: What::Slips, hard: 1.0, right: lower, fast: false });
                }
            }
            None => {}
            Some((since, down)) => {
                if self.slope && z <= -STILL {
                    *down = f.now;
                }
                if !f.on_feet || f.now - *down > STILL_FOR || !self.slope {
                    let long = f.now - *since;
                    (self.slide, self.slid) = (None, f.now);
                    footing::slide(None);
                    if f.on_feet && long >= LASTS {
                        self.came = Some(Came { what: What::Holds, hard: 1.0, right: lower, fast: false });
                    }
                } else if let (_, Some(step)) = self.under {
                    let hard = ((x.hypot(y).hypot(z) - SLIDES[0]) / (SLIDES[1] - SLIDES[0])).clamp(0.0, 1.0);
                    footing::slide(Some(Moment::new(What::Slips, hard, &Step { right: lower, ..step })));
                }
            }
        }
    }

    fn turns(&mut self, f: &Frame) {
        let other = (0..3).any(|i| (f.ground[i] - self.ground[i]).abs() > OTHER_GROUND);
        self.ground = f.ground;
        if !f.walks || f.stairs || other || self.slide.is_some() {
            (self.pace, self.n) = (None, 0);
            return;
        }
        let [x, y, _] = f.pace;
        let [px, py] = self.pace.unwrap_or([x, y]);
        let part = 1.0 - (-f.dt / SMOOTH).exp();
        let v = [px + (x - px) * part, py + (y - py) * part];
        self.pace = Some(v);
        let speed = v[0].hypot(v[1]);
        // At more than 100 frames per second not every frame is kept.
        if self.n == 0 || f.now - self.past[(self.n - 1) % PAST].0 >= 0.0098 {
            self.past[self.n % PAST] = (f.now, v);
            self.n += 1;
        }
        if speed < GOES_ON || f.now - self.turned < APART {
            return;
        }
        let kept = (1..=self.n.min(PAST)).map(|i| self.past[(self.n - i) % PAST]).take_while(|p| f.now - p.0 <= ROUND_WITHIN);
        let sharp = kept.filter_map(|(at, was)| {
            let fast = was[0].hypot(was[1]);
            let cos = (was[0] * v[0] + was[1] * v[1]) / (fast * speed).max(1e-3);
            (fast >= RUNS && (cos <= SHARP && f.now - at <= WITHIN || cos <= ROUND)).then_some((fast, was))
        });
        let Some((fast, was)) = sharp.reduce(|a, b| if b.0 > a.0 { b } else { a }) else { return };
        let mut hard = ((fast - RUNS) / (7.0 - RUNS)).clamp(0.0, 1.0);
        if f.now - self.turned < AGAIN {
            hard *= WEAKER;
        }
        (self.turned, self.n) = (f.now, 0);
        // The outer foot: the right one in a turn to the left.
        let right = was[0] * v[1] - was[1] * v[0] > 0.0;
        self.came = Some(Came { what: What::Turn, hard, right, fast: fast >= SPRINTS });
    }

    /// After a frame: reports what has been detected. `ground` determines the ground and the snow under the left or the
    /// right foot. None: water.
    pub(crate) fn tells(&mut self, now: f64, mut ground: impl FnMut(bool) -> Option<Step>) {
        if self.slide.is_some() && now - self.under.0 >= LOOKS {
            self.under = (now, ground(true));
        }
        let Some(came) = self.came.take() else { return };
        let step = if came.what == What::Turn { ground(came.right) } else { self.under.1 };
        let Some(step) = step else { return };
        if came.what == What::Turn && firm(step.on, step.deep) && !came.fast {
            return;
        }
        if crate::haptics::measure::ON {
            tracing::info!("footing: {:?} {:.2}, {} foot, on {:?}, snow {:.2}", came.what, came.hard, if came.right { "right" } else { "left" }, step.on, step.deep);
        }
        footing::moment(Moment::new(came.what, came.hard, &Step { right: came.right, ..step }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Frame = Frame { now: 0.0, dt: 0.0, pace: [0.0; 3], ground: [0.0; 3], right: 0.0, walks: true, on_feet: true, stairs: false };

    /// Moments with their times for a movement: `at` returns the speed (m/s), the direction (degrees) and the frame's
    /// other properties at a time.
    fn moves(fps: f32, seconds: f32, at: impl Fn(f32) -> (f32, f32, Frame)) -> Vec<(f32, Came)> {
        let (mut moments, mut all) = (Moments::NEW, Vec::new());
        for i in 0..(seconds * fps) as usize {
            let t = i as f32 / fps;
            let (speed, way, frame) = at(t);
            let (y, x) = way.to_radians().sin_cos();
            moments.step(&Frame { now: f64::from(t), dt: 1.0 / fps, pace: [speed * x, speed * y, frame.pace[2]], ..frame });
            all.extend(moments.came.take().map(|came| (t, came)));
        }
        all
    }

    /// Value that changes linearly from `a` to `b` between two times.
    fn from_to(t: f32, times: [f32; 2], [a, b]: [f32; 2]) -> f32 {
        a + (b - a) * ((t - times[0]) / (times[1] - times[0])).clamp(0.0, 1.0)
    }

    #[test]
    fn a_sharp_turn_is_reported_once_with_its_outer_foot() {
        for fps in [30.0, 60.0, 144.0] {
            for (to, right) in [(90.0, true), (-90.0, false), (-110.0, false)] {
                let all = moves(fps, 3.0, |t| (6.0, from_to(t, [1.0, 1.25], [0.0, to]), FRAME));
                assert!(matches!(all[..], [(at, Came { what: What::Turn, right: r, fast: true, .. })] if r == right && (1.1..1.4).contains(&at)), "{fps}, {to}: {all:?}");
            }
            // The player turns round, with a moment of standing.
            let all = moves(fps, 3.0, |t| (from_to(t, [1.0, 1.4], [5.0, -5.0]), 0.0, FRAME));
            assert_eq!(all.len(), 1, "{fps}: {all:?}");
        }
    }

    #[test]
    fn other_movements_are_no_turns() {
        let none = |what: &str, at: &dyn Fn(f32) -> (f32, f32, Frame)| {
            for fps in [30.0, 60.0, 144.0] {
                let all = moves(fps, 4.0, at);
                assert!(all.is_empty(), "{what}, {fps}: {all:?}");
            }
        };
        none("a bend", &|t| (6.0, 100.0 * t, FRAME));
        none("a stop", &|t| (from_to(t, [1.0, 1.3], [6.5, 0.0]), 0.0, FRAME));
        none("walking", &|t| (1.6, from_to(t, [1.0, 1.1], [0.0, 180.0]), FRAME));
        none("a swaying run", &|t| (5.0, 30.0 * (9.0 * t).sin(), FRAME));
        none("on stairs", &|t| (6.0, from_to(t, [1.0, 1.2], [0.0, 90.0]), Frame { stairs: true, ..FRAME }));
        none("in the air", &|t| (6.0, from_to(t, [1.0, 1.2], [0.0, 90.0]), Frame { walks: !(0.9..1.3).contains(&t), ..FRAME }));
    }

    #[test]
    fn repeated_turns_are_fewer_and_weaker() {
        let all = moves(60.0, 8.0, |t| (6.0, if (t / 0.5) as u32 % 2 == 0 { 0.0 } else { 100.0 }, FRAME));
        assert!((5..=10).contains(&all.len()) && all.windows(2).all(|w| w[1].0 - w[0].0 >= 0.79), "{all:?}");
        assert!(all[1..].iter().all(|c| c.1.hard < 0.6 * all[0].1.hard), "{all:?}");
    }

    #[test]
    fn a_slide_has_a_beginning_and_an_end() {
        let _alone = crate::haptics::feet::tests::one();
        let _ = footing::taken();
        let gravel = Step { right: false, gait: crate::haptics::feet::Gait::Jog, hard: 0.2, after: 0.0, wet: false, on: crate::haptics::feet::Ground::Gravel, stair: Default::default(), deep: 0.0, trodden: false };
        let slides = |slope: &dyn Fn(f32) -> bool, down: &dyn Fn(f32) -> f32, on_feet: &dyn Fn(f32) -> bool, wet: bool| {
            let (mut moments, mut all, mut during) = (Moments::NEW, Vec::new(), 0);
            for i in 0..240 {
                let t = i as f32 / 60.0;
                moments.slope = slope(t);
                moments.step(&Frame { now: f64::from(t), dt: 1.0 / 60.0, pace: [2.0, 0.0, -down(t)], right: 0.2, on_feet: on_feet(t), ..FRAME });
                moments.tells(f64::from(t), |_| (!wet).then_some(gravel));
                let (came, slide) = footing::taken();
                all.extend(came.into_iter().map(|m| (m.what, m.right)));
                during += u32::from(slide.is_some_and(|m| m.hard > 0.3 && !m.right));
            }
            assert!(footing::taken().1.is_none());
            (all, during)
        };
        let on = |t: f32| (1.0..3.0).contains(&t);
        let (all, during) = slides(&on, &|_| 2.0, &|_| true, false);
        assert_eq!(all, [(What::Slips, false), (What::Holds, false)]);
        assert!((110..=121).contains(&during), "{during}");
        // An interruption of the task is part of the same slide; a fall ends it without a contact of the feet.
        let twice = slides(&|t| on(t) && !(1.5..1.7).contains(&t), &|_| 2.0, &|_| true, false).0;
        assert_eq!(twice.iter().filter(|c| c.0 == What::Slips).count(), 1, "{twice:?}");
        assert_eq!(slides(&on, &|_| 2.0, &|t| t < 2.0, false).0, [(What::Slips, false)]);
        // The task alone, without moving down, is no slide; nor is moving down without it. Nothing is felt in water.
        assert_eq!(slides(&on, &|_| 0.0, &|_| true, false), (vec![], 0));
        assert_eq!(slides(&|_| false, &|_| 2.0, &|_| true, false), (vec![], 0));
        assert_eq!(slides(&on, &|_| 2.0, &|_| true, true), (vec![], 0));
    }

    #[test]
    fn a_turn_on_firm_ground_needs_a_sprint() {
        let _alone = crate::haptics::feet::tests::one();
        let _ = footing::taken();
        let step = |on| Step { right: false, gait: crate::haptics::feet::Gait::Jog, hard: 0.2, after: 0.0, wet: false, on, stair: Default::default(), deep: 0.0, trodden: false };
        use crate::haptics::feet::Ground::*;
        for (on, fast, n) in [(Stone, false, 0), (Stone, true, 1), (Gravel, false, 1), (Sand, true, 1)] {
            let mut moments = Moments { came: Some(Came { what: What::Turn, hard: 0.5, right: true, fast }), ..Moments::NEW };
            moments.tells(1.0, |_| Some(step(on)));
            let came = footing::taken().0;
            assert!(came.len() == n && came.iter().all(|m| m.right && m.on == on), "{on:?}, {fast}: {came:?}");
        }
    }
}
