//! Haptics of the wheels: grass, sand and gravel as they roll over them, sliding, compressed springs, the pulses of the ABS, and the
//! landing after a jump. The title has a boom for some bumps, a hiss and one steady tone for skidding, and nothing for any type of
//! ground.
//!
//! Tyres are only felt to skid when they clearly do ([`Skid`]): the vehicle slides sideways at an angle, a brake locks a
//! wheel, or a blocked one is dragged along. The slip in every curve, during ordinary braking and at full throttle has
//! no effect. A skid is an event of its beginning ([`Road::slips`]): an effect that lasts as long as a drift covers the small things
//! on the road. If it is configured ([`Strong::long`]), a drift is felt until the tyres hold again ([`Road::drags`]). On unpaved ground
//! only sliding sideways is felt, softer than on a road.
//!
//! The front tyres of a stationary vehicle rub on the road while they are turned ([`Road::rubs`]).
//!
//! All effects consist of grains (grain.rs). These are not timed by a clock but by the vehicle: distance rolled,
//! distance slid, compression of a spring. They are therefore sparse at walking pace and dense at speed, and never a
//! hum. Each hand receives the wheel on its side: with one wheel on the gravel beside the road, only that hand feels the
//! gravel. A motorcycle has a single front wheel, which both hands receive equally.
//!
//! The state of the wheels is reported once per game frame, 22 to 60 times per second (src/wheels.rs). In between, the
//! speeds are interpolated ([`Glide`]), as each frame would otherwise be perceptible as a step.

use std::f32::consts::TAU;

use super::LOUDER;
use super::grain::{self, Grains, Shape, Shape::*};
use super::habit::{Habit, Of};
use super::hammer::{Blow, Hammers, PEAK};
use super::rain::{RATE, mix};
use super::revving::Runs;
use super::tyres::{ASIDE, RIM};

/// Types of ground by their haptic character. src/wheels.rs maps the title's types to them.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u32)]
pub(crate) enum On {
    #[default]
    Asphalt,
    /// Paving, brick, stones.
    Cobbles,
    Wood,
    Metal,
    Grass,
    Earth,
    Sand,
    Gravel,
    Mud,
    Ice,
}
/// Unpaved ground.
const LOOSE: [On; 5] = [On::Grass, On::Earth, On::Sand, On::Gravel, On::Mud];
impl On {
    pub(crate) fn loose(self) -> bool {
        LOOSE.contains(&self)
    }
}
const KINDS: usize = On::Ice as usize + 1;
const NAMES: [&str; KINDS] = ["asphalt", "cobbles", "wood", "metal", "grass", "earth", "sand", "gravel", "mud", "ice"];

/// State of the wheel on one side. Contains four-byte numbers only, as wheels.rs passes it on as an array of `u32`.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
#[repr(C)]
pub(crate) struct Side {
    /// Tread speed of the wheel, and speed of the vehicle at that point (m/s, positive: forward).
    pub tread: f32,
    pub along: f32,
    /// Degree of sliding, 0 to 1 (the title's own measure), of the wheel on that side that slides the most, and the
    /// speed of its tread over the ground (m/s).
    pub slides: f32,
    pub slip: f32,
    /// Type of ground ([`On`]); share of it that is covered by snow (0 to 1), and the state of that snow (1: untouched,
    /// 0: compacted).
    pub on: u32,
    pub cover: f32,
    pub press: f32,
    /// Whether it touches the ground; and whether it is in standing water ([`FRONT`]), or only the wheel behind it
    /// ([`REAR`]; 0: neither).
    pub touches: u32,
    pub wet: u32,
}

/// Values of [`Side::wet`].
pub(crate) const FRONT: u32 = 1;
pub(crate) const REAR: u32 = 2;

/// The rear wheels, which are not steered: how the vehicle moves relative to its own direction.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
#[repr(C)]
pub(crate) struct Rear {
    /// Speed over the ground: to the right, and ahead (m/s).
    pub goes: [f32; 2],
    /// Sliding of the wheel on the ground that slides the most, relative to the limit of its grip (above 1: it slides);
    /// and the highest speed of a tread over the ground (m/s).
    pub slides: f32,
    pub slip: f32,
}

/// Value of [`Rolls::one`] for a bicycle.
pub(crate) const BICYCLE: u32 = 2;

/// State of all wheels, and of the engine, in one game frame.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
#[repr(C)]
pub(crate) struct Rolls {
    pub sides: [Side; 2],
    pub rear: Rear,
    /// The wheel on the ground that turns the most faster than the vehicle moves: by how much its tread is faster (m/s), and
    /// its sliding relative to the limit of its grip.
    pub spins: [f32; 2],
    /// Number of times each spring was compressed abruptly, and severity of the last one (0 to 1). Order: front left,
    /// front right, rear left, rear right.
    pub knocks: [u32; 4],
    pub hard: [f32; 4],
    /// Whether that was at a kerb, up or down.
    pub kerb: [u32; 4],
    /// Number of smaller edges that each wheel ran over, height of the last one (m; negative: downwards), and whether
    /// one side of it is metal.
    pub over: [u32; 4],
    pub high: [f32; 4],
    pub metal: [u32; 4],
    /// Number of rails of a railway that each wheel has met; whether the vehicle is on the tracks; whether a wheel on this
    /// side is on the sleepers, now or up to 2 m ago; and whether one is on unpaved ground, now or a moment ago.
    pub rails: [u32; 4],
    pub tracks: u32,
    pub ties: [u32; 2],
    pub loose: u32,
    /// State of each tyre (tyres.rs), and rotation speed of its wheel (rotations per second; 0 without contact with the
    /// ground).
    pub flat: [u32; 4],
    pub turns: [f32; 4],
    /// Whether a wheel on this side is blocked and dragged along, although the player does not brake; and whether one is
    /// locked by a brake.
    pub stuck: [u32; 2],
    pub locked: [u32; 2],
    /// Whether a wheel on this side is beside the road: on another ground than most wheels have been for a while; and
    /// whether one is on a rumble strip that runs along the road ([`RIDGED`]) or on a metal grating ([`GRATED`]).
    pub beside: [u32; 2],
    pub strip: [u32; 2],
    /// No wheel touches the ground.
    pub flies: u32,
    /// Distance between the front and the rear wheels (m).
    pub long: f32,
    /// A single front wheel for both hands (motorcycle; [`BICYCLE`]).
    pub one: u32,
    /// Speed at which the front wheels of a stationary vehicle are turned (rad/s, positive: to the right). 0: they are not, or
    /// the vehicle moves.
    pub steers: f32,
    pub runs: Runs,
}

/// Interval at which everything but the grains themselves is updated (frames; s).
const STEP: usize = 64;
const DT: f32 = STEP as f32 / RATE;

fn part(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

/// Interpolates a reported value for the audio thread: a straight line from the present value to the latest one, over
/// the duration of the last game frame, with smoothed corners.
#[derive(Clone, Copy, Default)]
pub(super) struct Glide {
    line: f32,
    grows: f32,
    left: f32,
    since: f32,
    is: f32,
}

impl Glide {
    pub(super) fn tells(&mut self, to: f32) {
        let gap = self.since.clamp(0.008, 0.060);
        (self.grows, self.left, self.since) = ((to - self.line) / gap, gap, 0.0);
    }

    /// The present value.
    pub(super) fn now(&self) -> f32 {
        self.is
    }

    /// The value after `dt` more seconds.
    pub(super) fn step(&mut self, dt: f32) -> f32 {
        let along = dt.min(self.left);
        self.line += self.grows * along;
        self.left -= along;
        self.since += dt;
        self.is += (self.line - self.is) * (dt / 0.012);
        self.is
    }
}

/// Properties of a type of ground under a wheel.
#[derive(Clone, Copy)]
struct Ground {
    /// Distance between two grains at low speed (m), and their maximum rate at any speed (per second).
    space: f32,
    most: f32,
    /// Frequency of the weakest and of the strongest grain (Hz); level of the strongest; and the distribution: the
    /// greater `few`, the fewer strong ones.
    hz: [f32; 2],
    loud: f32,
    few: f32,
    shape: Shape,
    /// Level at 30 m/s relative to that at low speed; and the variation of the level with each turn of the wheel, and
    /// from one stretch of the road to the next.
    fast: f32,
    turns: f32,
    patches: f32,
    /// Larger irregularities: distance between two (m), frequency (Hz) and level.
    lumps: [f32; 3],
    /// Skidding tyres, relative to tarmac: level (dB) and frequency.
    skid: [f32; 2],
    /// Level of the material that piles up in front of a braked wheel.
    plough: f32,
}

/// Ground on which rolling wheels are not felt, with its values for skidding tyres.
const fn still(skid: [f32; 2]) -> Ground {
    Ground { space: 1.0, most: 1.0, hz: [140.0; 2], loud: 0.0, few: 1.0, shape: Round, fast: 1.0, turns: 0.0, patches: 0.0, lumps: [1.0, 80.0, 0.0], skid, plough: 0.0 }
}
/// Indexed by [`On`]. Rolling wheels are felt on grass, sand and gravel only.
const GROUNDS: [Ground; KINDS] = [
    still([0.0, 1.0]),
    still([0.0, 1.0]),
    still([-1.5, 0.90]),
    still([-1.0, 1.15]),
    Ground { space: 0.34, most: 13.0, hz: [144.0, 104.0], loud: 0.074, few: 0.9, shape: Round, fast: 1.0, turns: 0.1, patches: 0.3, lumps: [1.9, 78.0, 0.082], skid: [0.0, 1.0], plough: 0.042 },
    still([0.0, 1.05]),
    Ground { space: 0.10, most: 22.0, hz: [164.0, 124.0], loud: 0.068, few: 0.9, shape: Round, fast: 0.8, turns: 0.15, patches: 0.3, lumps: [2.8, 80.0, 0.064], skid: [-0.5, 1.1], plough: 0.110 },
    Ground { space: 0.085, most: 30.0, hz: [198.0, 126.0], loud: 0.088, few: 1.4, shape: Crisp, fast: 0.9, turns: 0.0, patches: 0.3, lumps: [2.4, 96.0, 0.100], skid: [0.0, 1.1], plough: 0.070 },
    still([-0.5, 1.0]),
    // Ice: almost no effect, as in reality.
    still([-4.5, 1.1]),
];
/// Tyres that skid on snow, which vehicles have compacted or which is untouched: as [`Ground::skid`].
const SNOW: [[f32; 2]; 2] = [[-2.0, 0.95], [-3.0, 0.90]];

impl Ground {
    /// This ground below snow that covers the share `cover` of it and is untouched to the degree `press` (0 to 1): what is felt of it fades out,
    /// and tyres skid as on snow.
    fn below(self, cover: f32, press: f32) -> Self {
        let left = 1.0 - cover;
        let skid = [0, 1].map(|i| mix([self.skid[i], mix([SNOW[0][i], SNOW[1][i]], press)], cover));
        let [far, hz, strong] = self.lumps;
        Self { loud: self.loud * left, lumps: [far, hz, strong * left], plough: self.plough * left, skid, ..self }
    }
}

/// State of one hand.
#[derive(Clone, Copy)]
struct Hand {
    told: Side,
    ground: Ground,
    /// Tread speed of the wheel (m/s).
    v: Glide,
    /// Time until the next grain, irregularity and heap, each as a share of the average interval.
    due: [f32; 3],
    /// Phase of the wheel's rotation (0 to 1), and the distance over which loose material has been pushed (m).
    turn: f32,
    pushed: f32,
}

const BREAK: usize = 0;
const LUMP: usize = 1;
const HEAP: usize = 2;

/// Why tyres skid: the vehicle slides sideways, a brake locks a wheel, a blocked wheel is dragged along.
const DRIFTS: usize = 0;
const LOCKED: usize = 1;
const DRAGGED: usize = 2;
const CAUSES: [&str; DRAGGED + 1] = ["sideways", "locked", "dragged"];
/// What is not felt: wheels spin on the spot, or driven wheels spin while the vehicle sets off.
const SPINS: usize = 3;
const SETS_OFF: usize = 4;

/// Level of a skid at its weakest and at its strongest, sideways and straight on (dB): of several causes the one with the highest level
/// is felt. A drift has a wide range, as its angle is what the player controls in it. And the level of a grain at the actuators' full
/// scale (55 to 95 Hz; dB above the perception threshold).
const SIDEWAYS: [f32; 2] = [29.5, 35.5];
const STRAIGHT: [f32; 2] = [22.0, 24.0];
const WHOLE: f32 = 44.9;
/// A vehicle slides sideways from this angle between its own direction and that of its travel on, as configured (degrees),
/// until the angle falls below this share of it; and above the first speed, until it falls below the second one (m/s).
const ANGLES: [f32; 9] = [3.0, 5.0, 8.0, 10.0, 12.0, 15.0, 20.0, 25.0, 30.0];
const AGAIN: f32 = 2.0 / 3.0;
const MOVES: [f32; 2] = [4.0, 3.0];
/// For each of these angles: sliding of the rear tyres relative to the limit of their grip at which it begins; it ends below
/// the last value, as a share of that. In a curve, tyres that hold have 0.06 for each degree, which is 0.75 at 13 degrees
/// and 30 m/s: from 8 degrees on they have to lose their grip. The two smallest angles are reached in every fast curve, and
/// are therefore felt while the tyres still hold.
const SLIPS: [f32; ANGLES.len()] = [0.15, 0.25, 0.85, 0.90, 0.95, 1.0, 1.0, 1.0, 1.0];
const HOLDS_AT: f32 = 0.8;
/// Its level grows until the angle is larger than the first one by this much (degrees) and up to this speed of the tyres
/// over the ground (m/s); and the share of the angle in that.
const FULLY: (f32, f32, f32) = (37.0, 8.0, 0.85);
/// Attenuation in the hand whose wheels are on unpaved ground (dB).
const YIELDING: f32 = 3.0;
/// Share of the level in the hand on the side away from which the vehicle slides (-2.5 dB).
const AWAY: f32 = 0.75;
/// Wheels spin on the spot: minimum speed of the tread over the ground (m/s), the speed of the vehicle below which this
/// begins and the one at which it ends (m/s). A vehicle that sets off exceeds the first one before the time in [`AFTER`]
/// has passed.
const BURNS: f32 = 3.0;
const STAYS: [f32; 2] = [1.0, 4.0];
/// Driven wheels spin while the vehicle sets off: how much faster than the vehicle their tread has to be for a beginning,
/// and below which value this ends (m/s); the same for the sliding of the tyre relative to the limit of its grip, and for the
/// speed of the vehicle, below the first value and up to the second one (m/s). A tyre that holds at full throttle, also after
/// a change of gear, is up to 3 m/s faster than the vehicle, at 0.3 to 0.8 of that limit.
const SPUN: [f32; 2] = [3.0, 2.0];
const GIVES_WAY: [f32; 2] = [1.1, 0.7];
const UP_TO: [f32; 2] = [20.0, 24.0];
/// While the vehicle stays below this speed (m/s), they spin on the spot.
const MOVES_OFF: f32 = 1.5;
/// In a vehicle that is faster than this (m/s) it begins later (s): after a change of gear the tyres often spin for a moment.
const CHIRPS: (f32, f32) = (4.0, 0.25);
/// Time for which the conditions have to be met before a skid begins, by its cause (s), as a kerb or a bump makes a wheel
/// slide for a moment, and a damaged wheel jams for a moment again and again ([`JAM`]); and the longest interruption of
/// them during a skid (s).
const AFTER: [f32; SETS_OFF + 1] = [0.15, 0.15, 0.30, 0.50, 0.08];
const BRIDGES: f32 = 0.12;
/// The beginning of a skid: a short scrape that slows down, like something that is dragged over the road and gets caught. Number of its
/// contacts; the time between two of them, their frequency and their level, at its start and at its end (s, Hz, and share of the level); and from
/// where to where it moves, relative to the side to which the vehicle slides (1: that hand).
const SCRAPES: usize = 13;
const DRAGS: [f32; 2] = [0.008, 0.025];
const LOWERS: [f32; 2] = [218.0, 128.0];
const WANES: [f32; 2] = [1.0, 0.35];
const SWEEPS: [f32; 2] = [-0.6, 0.9];
/// Level of a slow and of a fast one (1 = full scale): 34 and 37 dB above the perception threshold, as the brakes, a kerb or
/// the engine are often felt at the same time; that on unpaved ground relative to it; and for how long the other effects of the road recede (s).
const LETS_GO: [f32; 2] = [0.62, 1.05];
const SOFTLY: f32 = 0.6;
const FELT: f32 = 0.22;
/// Shortest time between the beginnings of two skids (s).
const ANEW: f32 = 0.35;
/// A drift that is felt for as long as it lasts: after that scrape further ones follow, as the tyres catch on the road and let go again. They are
/// shorter and weaker, and separated by pauses, so that they do not merge into a hum. Smallest and largest number of contacts of one of them; the
/// pause after it for a slow and for a fast slide (s), and its random variation; the level relative to that of the slide ([`Skid::to`]), whose
/// range is then 28 to 34 dB above the perception threshold; the level at the end of a scrape relative to its start; from where to where it
/// moves, as [`SWEEPS`]; and by how much they fade during a long drift, and when (dB, s).
const SCRAPING: [f32; 2] = [5.0, 8.99];
const PAUSES: [f32; 2] = [0.150, 0.045];
const VARIED: [f32; 2] = [0.6, 1.5];
const BESIDE: f32 = 2.1;
const EASES: f32 = 0.45;
const OUTWARDS: [f32; 2] = [0.0, 0.8];
const WEARS: (f32, [f32; 2]) = (4.0, [2.5, 7.0]);

/// The front tyres of a stationary vehicle that are turned on the road: the rubber sticks and slips, again and again. Lowest speed
/// of turning that is felt (rad/s), and the one from which on the effect no longer increases; at each of the two, the rate of
/// the grains (per second) and their frequency (Hz); and the level of the strongest ones (dB above the perception threshold).
const TURNS: [f32; 2] = [0.12, 1.6];
const STICKS: [f32; 2] = [8.5, 19.0];
const GROANS: [f32; 2] = [53.0, 65.0];
const SCRUBS: f32 = 21.8;
/// What the turned tyres do to the ground: rate of the grains at both speeds of [`TURNS`] (per second), their frequency
/// (Hz), their shape, and the level of the strongest ones (dB). A road holds them; stones grind against each other; sand,
/// earth and mud are pushed aside; grass hardly resists; and snow is compressed.
struct Under {
    rate: [f32; 2],
    hz: [f32; 2],
    shape: Shape,
    high: f32,
}
const HOLDS: Under = Under { rate: STICKS, hz: GROANS, shape: Long, high: SCRUBS };
const STONES: Under = Under { rate: [9.0, 26.0], hz: [178.0, 236.0], shape: Crisp, high: 25.0 };
const SOIL: Under = Under { rate: [9.0, 20.0], hz: [96.0, 124.0], shape: Round, high: 17.0 };
const MEADOW: Under = Under { rate: [6.0, 12.0], hz: [104.0, 128.0], shape: Round, high: 13.5 };
const SNOWED: Under = Under { rate: [12.0, 26.0], hz: [140.0, 182.0], shape: Round, high: 20.5 };
/// The narrow tyre of a bicycle: level relative to the others (dB), and factor of the frequency.
const NARROW: (f32, f32) = (-2.0, 1.25);
/// Snow that covers more than this share of the ground separates the tyres from the road.
const SNOWY: f32 = 0.3;

/// One cause of a skid: for how long its conditions have been met (s; None: not met), and for how long they are
/// interrupted (s).
#[derive(Clone, Copy, Default)]
struct Cause {
    since: Option<f32>,
    gone: f32,
    on: bool,
}

impl Cause {
    /// One game frame of `dt` seconds. `after`: how long the conditions have to be met before the skid begins (s).
    fn step(&mut self, dt: f32, meets: bool, after: f32) {
        if meets {
            (self.since, self.gone) = (Some(self.since.map_or(0.0, |since| since + dt)), 0.0);
        } else {
            self.gone += dt;
            if !self.on || self.gone > BRIDGES {
                self.since = None;
            }
        }
        self.on = self.since.is_some_and(|since| self.on || since >= after);
    }
}

/// Tyres that skid.
#[derive(Clone, Copy, Default)]
struct Skid {
    causes: [Cause; SETS_OFF + 1],
    /// Level in each hand according to the latest report (1 = full scale; 0: that side does not skid), and the cause with the highest level.
    to: [f32; 2],
    by: usize,
    /// The sliding speed relative to the range of [`LETS_GO`]; the frequency relative to tarmac ([`Ground::skid`]); and whether the
    /// ground is unpaved.
    fast: f32,
    higher: f32,
    yields: bool,
    /// Wheels spin in snow while the vehicle sets off.
    buried: bool,
    /// Whether the scrape is felt (0 or 1), by which the ground under the wheels recedes.
    share: f32,
    /// Whether the tyres skid, and for how long the scrape is still felt (s); the time since the last beginning (s); and its side (-1 to 1)
    /// and its share (habit.rs; 0: there was none yet).
    on: bool,
    felt: f32,
    ago: f32,
    way: f32,
    had: f32,
    /// A drift that goes on: for how long it has done so (s); the time until its next contact (s); and the number of contacts of the present
    /// scrape, and of those that are left of it.
    lasts: f32,
    due: f32,
    scrape: [usize; 2],
    /// Diagnostic builds only: duration of the present skid (s), its highest angle (degrees) and speed (m/s); and the number
    /// of skids so far.
    most: [f32; 3],
    many: u32,
}

/// Level of a bump (1 = full scale): the weakest one, the hardest one, and the level below which it is only a short dry
/// knock without a heavy low-frequency part. Level of a kerb, for the least and the greatest severity: it is a blow of its own
/// (hammer.rs), with 42 to 49 dB above the perception threshold. Level of a landing, from a hop to the deepest drop that a car survives.
/// For comparison, a crash has 0.26 to 1.85.
const BUMPS: [f32; 3] = [0.11, 0.75, 0.26];
const KERBS: [f32; 2] = [0.45, 1.00];
/// Severity from which on that blow has its full weight; share of it in the other hand, as the whole vehicle is shaken; and under the rear
/// wheel.
const WEIGHTY: f32 = 0.45;
const ACROSS: f32 = 0.50;
const REAR_KERB: f32 = 0.85;
const LANDS: [f32; 2] = [0.20, 1.00];
/// Level of a strike of the underside on the road, for the least and the greatest severity.
const UNDER: [f32; 2] = [0.30, 0.42];
/// Fall speed at which a landing reaches its maximum (m/s); and the minimum severity, also for an unknown speed.
const FALLS: f32 = 13.0;
const LEAST: f32 = 0.10;

/// Edges that are too small for a bump, such as a grating, a joint or a low kerb: range of heights (m), and the level
/// at both ends, 25 to 30 dB above the perception threshold. While driving, a single edge below 25 dB is not noticed; a
/// spring's knock that is clearly noticeable has 28 to 32 dB.
const EDGES: [f32; 2] = [0.005, 0.030];
const HEAVY: [f32; 2] = [0.122, 0.190];
/// Level of the same edge under the rear wheel, relative to the front wheel; and the maximum deviation from the
/// calculated time (s) at which a separate report of the rear wheel counts as the same edge.
const BEHIND: f32 = 0.66;
const SAME: f32 = 0.09;
/// How strongly the weakest of each kind of small knocks is felt, for habit.rs (dB above the perception threshold): a light knock of a
/// spring, an edge, a joint and a rail.
const LIGHTLY: f32 = 22.7;
const EDGED: f32 = 25.0;
const JOINED: f32 = 28.0;
const RAILED: f32 = 36.0;

/// A joint in the road, by the title's sound of it: a dry knock of this frequency (Hz) in the hand of its wheel, whose level is the first one for
/// the usual sound and the second one for one of the last level in the title's mix: 28 and 31 dB above the perception threshold. The title
/// makes the sound louder by at least this factor on the side of the wheel. Speed below which there is none (m/s).
const SEAM: f32 = 188.0;
const SEAMS: ([f32; 2], [f32; 2]) = ([0.34, 0.48], [0.026, 0.050]);
const ASIDE_OF: f32 = 1.02;
pub(super) const MOVES_ON: f32 = 1.0;

/// Ridges of a rumble strip: level for the faintest and for the loudest sound that the title plays for one (0.02 in its
/// mix); and the minimum time between two of them (s), as they would otherwise merge into a hum.
const TEETH: [f32; 2] = [0.135, 0.175];
const TOOTH: f32 = 0.046;
/// Time constant with which the number of recent ridges decays (s).
const RECENT: f32 = 3.0;

/// Values of [`Rolls::strip`]: a rumble strip along the road; and an open metal grating, such as the deck of a bridge.
pub(crate) const RIDGED: u32 = 1;
pub(crate) const GRATED: u32 = 2;
/// A rumble strip along the road, known by its ground: distance between two ridges (m); the highest rate at which they are
/// rendered, as the actuators cannot separate more (per second); and the speed below which a vehicle stands (m/s).
const RIDGE: f32 = 0.30;
const DENSEST: f32 = 90.0;
const CREEPS: f32 = 0.3;
/// Up to this rate (per second) each ridge is a knock of its own, above it they merge into a growl. Level of one ridge in
/// either case: 26 to 27 dB above the perception threshold as a knock, and 28 to 30 dB for the growl from 10 m/s on.
const GROWLS: f32 = 25.0;
const RIDGES: [f32; 2] = [0.20, 0.25];
/// Share of the level that remains on a long strip, and the durations at which the attenuation starts and is complete (s).
const RUNS_ON: (f32, [f32; 2]) = (0.30, [0.4, 1.2]);
/// A metal grating: distance between two of its bars (m); up to which rate each of them is a contact of its own, and the highest rate of the
/// contacts (per second, see [`trill`]); frequency of a contact at walking pace and from [`QUICK`] on (Hz); its level, 29 dB above the perception
/// threshold; and the share of that which remains on a long grating.
const BARS: f32 = 0.12;
const TRILLS: [f32; 2] = [24.0, 42.0];
const FINE: [f32; 2] = [215.0, 240.0];
const QUICK: f32 = 12.0;
const GRATING: f32 = 0.36;
const GRATED_ON: f32 = 0.30;

/// The rate at which contacts are rendered that follow each other `rate` times per second. More than about 40 separate ones merge into a hum:
/// above `each` the rate rises more and more slowly, up to `most`.
fn trill(rate: f32, [each, most]: [f32; 2]) -> f32 {
    if rate <= each { rate } else { most - (most - each) * (-(rate - each) / (most - each)).exp() }
}

/// A rail of a railway under a wheel: a short firm knock, 35 to 38 dB above the perception threshold, slightly weaker at low
/// speed. Levels of its two parts, and that of the rear axle relative to the front one.
const RAIL: [f32; 2] = [0.55, 0.44];
const LAST: f32 = 0.72;
/// Between the title's steps a vehicle covers more than the width of a rail, so that its wheels are not seen on every one.
/// From this speed on (m/s) the first contact therefore stands for the whole crossing: both rails, at this distance (m),
/// under the front and then under the rear axle. It is a crossing if there was no contact in this time before (s).
const FASTER: f32 = 8.0;
const GAUGE: f32 = 1.5;
const BEFORE: f32 = 1.0;

/// The sleepers of a railway along which the vehicle drives: distance between two of them (m), as the title's tracks have
/// it; the speed from which on they are felt (m/s); and the highest number of knocks per second. If the vehicle meets more,
/// only every second, third ... one is felt, so that it remains a rhythm; the first number applies if small knocks are kept apart
/// (habit.rs). This number changes only if the rate is off the limit by the last value, as a share of it.
const SLEEPER: f32 = 0.605;
const ROLLS_ON: f32 = 1.0;
const RHYTHM: ([f32; 2], f32) = ([5.8, 11.0], 0.1);
/// One knock on wood: frequency (Hz); level at 2 m/s and from 10 m/s on, and that of such a pulse at the actuators' full
/// scale (dB above the perception threshold); and position if only the wheels of one side are on the sleepers. The level is
/// as high as that of other single events in a vehicle, as the rhythm has to be noticed beside the engine and the tyres. It
/// is at the limit of the range of the reduced power, so the full power is requested for this time after each knock (ms).
const WOOD: (f32, [f32; 2], f32, f32) = (112.0, [35.5, 37.5], 45.7, 0.4);
const POWERED: u32 = 300;
/// Distance on the sleepers from which on they are felt, and for which they are not after a rail (m): a vehicle that crosses
/// the tracks only has the knocks of the rails.
const CROSSED: [f32; 2] = [1.0, 2.7];

/// A wheel drives into standing water, which pushes against it: one soft and broad push without a click, and a second one
/// while the wheel is still in the water. Speed from which on it is felt, and the one from which on it no longer increases
/// (m/s); its level at both, and that of such a push at the actuators' full scale (dB above the perception threshold); and
/// time (s) and level of the second push.
const POOLS: [f32; 2] = [4.0, 20.0];
const PUSHES: [f32; 2] = [28.0, 33.5];
const PUSH: f32 = 49.6;
const STILL: (f32, f32) = (0.045, 0.75);
/// Minimum time without water, and since the last splash, before it is another puddle (s). The rear wheels only count if no wheel in front of them has
/// been in it for the time in which they follow, and this distance more (m).
const DRY: f32 = 0.35;
const LATER: f32 = 0.9;
const FOLLOWS: f32 = 1.5;
/// The spray from the second push on: its end (s), mean rate of its grains (per second), and level of the strongest one (1 =
/// full scale) at the higher speed. It fades out, and ends as the wheel leaves the water.
const SPRAY: (f32, f32, f32) = (0.25, 60.0, 0.20);

/// A wheel jams while the vehicle moves: level of that hit; minimum time between two of them (s); the attenuation for
/// each recent one and its maximum; and the time constant with which their number decays (s).
const JAM: f32 = 0.22;
const JAMS: (f32, [f32; 2], f32) = (1.0, [0.35, 2.2], 8.0);

/// Pulse of the ABS: level of the click and of the low-frequency part.
const PEDAL: [f32; 2] = [0.20, 0.17];

/// Circumference of a wheel with a radius of 0.33 m (m).
const ROUND: f32 = TAU * 0.33;
/// Time in which the other effects recover from their attenuation by a knock (s).
const BACK: f32 = 0.18;
/// Within this time after a knock (s), another one counts as the same, unless it is much harder.
const ONE: f32 = 0.090;
/// Without a report for this time (s) all effects stop: the game's menu is open.
const OLD: f32 = 0.25;
/// Minimum time in the air that counts as a jump (s).
const FLIGHT: f32 = 0.25;

/// Strength of each effect as configured, 1 at 100%.
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct Strong {
    /// The ground; sliding tyres; the ABS; bumps, kerbs and landings.
    pub ground: f32,
    pub slides: f32,
    pub abs: f32,
    pub bumps: f32,
    /// Index into [`ANGLES`].
    pub angle: usize,
    /// A drift is felt for as long as it lasts, not only as it begins.
    pub long: bool,
}

pub(super) struct Road {
    grains: Grains,
    /// The blows of kerbs; and the severity of the last one until it is asked for.
    hammers: Hammers,
    kerbed: Option<f32>,
    /// Frames already rendered that do not yet add up to a whole step.
    owed: usize,
    hands: [Hand; 2],
    skid: Skid,
    /// Speed of the vehicle.
    along: Glide,
    /// The same until the turned front tyres slip next.
    rubs: f32,
    /// Roughness of the present and of the next stretch of the road (0 to 1); and the distance between them: share
    /// covered, and total (m).
    rough: [f32; 2],
    way: [f32; 2],
    /// How much slower the game's time runs than real time. The speeds are reduced accordingly.
    pub slower: f32,
    /// The latest report, the time since then (s), and its counters of knocks and edges; None: no report yet.
    now: Rolls,
    since: f32,
    seen: Option<[[u32; 4]; 3]>,
    strong: Strong,
    /// Small knocks in a row, with those of the reflectors (nearby.rs) and the title's own joints.
    pub habit: Habit,
    /// The last knock: time since then (s), and severity; and the attenuation of the other effects by it (0 to 1).
    knocked: (f32, f32),
    hit: f32,
    /// Time since a wheel ran over a small edge (s).
    edge: f32,
    /// Edges that the front wheels have met, and what has compressed their springs, until the rear wheels have passed it.
    due: [Option<Edge>; 8],
    bumps: [Option<Bump>; 8],
    /// Time since the last ridge of a rumble strip (s), and the number of recent ones.
    tooth: f32,
    teeth: f32,
    /// Way to the next ridge of a strip along the road, as a share of their distance; and for how long the vehicle has been
    /// on it (s).
    ridge: f32,
    strip: f32,
    /// Time since the last contact with a rail (s); and for how long further contacts belong to a crossing that has been
    /// rendered (s).
    rail: f32,
    crosses: f32,
    /// Number of sleepers passed since the last one that was felt, and which part of them is felt: each (1), every second one
    /// (2), and so on (0: the vehicle is not on them).
    tie: f32,
    every: f32,
    /// For each side: time since a wheel was in standing water, and since the last splash (s), whether its second push is
    /// due, and the time until the next grain of the spray, as a share of the average interval.
    dry: [f32; 2],
    splash: [f32; 2],
    again: [bool; 2],
    spray: [f32; 2],
    /// Whether a wheel on each side is blocked, time since the last one jammed (s), and the number of recent ones.
    stuck: [bool; 2],
    jammed: f32,
    jams: f32,
    /// Time in the air so far (s), fall speed now or until a moment ago (m/s), and time since the last landing (s).
    flies: f32,
    falls: f32,
    down: f32,
    /// Whether the ABS pulses, and at which rate (per second); the remaining level of the pulses; and the phase of the
    /// present one.
    brakes: (bool, f32),
    pulse: f32,
    turn: f32,
    /// Duration of constant conditions (s), the speed at their beginning (m/s), and the remaining level (see
    /// [`Self::gets_used`]).
    same: f32,
    pace: f32,
    news: f32,
    told: Counted,
}

/// Counters for the log, since the last summary.
#[derive(Default)]
struct Counted {
    /// Seconds on each type of ground and in snow (left wheel), of skids by their cause, and of ABS pulses.
    on: [f32; KINDS],
    snow: f32,
    slid: [f32; CAUSES.len()],
    pulsed: f32,
    /// Seconds for which the front tyres were turned at a standstill, and how often they slipped.
    rubbed: (f32, u32),
    knocks: u32,
    edges: u32,
    teeth: u32,
    /// Seconds on rumble strips along the road, and number of knocks of rails and of sleepers.
    strips: f32,
    rails: u32,
    ties: u32,
    /// Number of puddles.
    pools: u32,
    lands: u32,
    jams: u32,
    top: f32,
    /// Number of the title's sounds for the springs.
    heard: u32,
}

/// A small edge that the front wheels have met: time until the rear wheels reach it (s; negative: since then), the side, and the share
/// of its knock in front (habit.rs). The knock: its level, whether the edge is of metal, and how far it leads downwards (0 to 1).
/// `hard`: it is no small knock; `done`: it has been rendered.
#[derive(Clone, Copy)]
struct Edge {
    after: f32,
    side: f32,
    share: f32,
    hard: bool,
    heavy: f32,
    metal: bool,
    down: f32,
    done: bool,
}

/// What has compressed the springs of the front wheels: the same three values, and whether its knock was a hard one.
#[derive(Clone, Copy)]
struct Bump {
    after: f32,
    side: f32,
    share: f32,
    hard: bool,
}

/// Whether two contacts have a side in common (-1: left, 1: right, 0: both).
fn meets_at(a: f32, b: f32) -> bool {
    a * b >= 0.0
}

/// Severity from which a jolt from below is rendered on unpaved ground (0 to 1).
const DITCH: f32 = 0.4;

/// Whether this wheel is on unpaved ground.
fn loose(side: &Side) -> bool {
    LOOSE.iter().any(|on| *on as u32 == side.on)
}

impl Road {
    pub(super) fn new(seed: u64) -> Self {
        let hand = Hand { told: Side::default(), ground: GROUNDS[0], v: Glide::default(), due: [0.5; 3], turn: 0.0, pushed: 0.0 };
        Self {
            grains: Grains::new(seed), hammers: Hammers::new(), kerbed: None, owed: 0, hands: [hand, Hand { due: [0.9, 0.2, 0.0], turn: 0.4, ..hand }], skid: Skid::default(), along: Glide::default(), rubs: 0.5, rough: [0.7, 0.9], way: [0.0, 12.0], slower: 0.0, now: Rolls::default(), since: 9.0, seen: None, strong: Strong::default(), habit: Habit::new(),
            knocked: (9.0, 0.0), hit: 0.0, edge: 9.0, due: [None; 8], bumps: [None; 8], tooth: 9.0, teeth: 0.0, ridge: 0.0, strip: 0.0, rail: 9.0, crosses: 0.0, tie: 0.0, every: 0.0, dry: [9.0; 2], splash: [9.0; 2], again: [false; 2], spray: [0.5; 2], stuck: [false; 2], jammed: 9.0, jams: 0.0, flies: 0.0, falls: 0.0, down: 9.0, brakes: (false, 13.0), pulse: 0.0, turn: 0.0, same: 0.0, pace: 0.0, news: 1.0, told: Counted::default(),
        }
    }

    /// The state of the wheels, once per game frame.
    pub(super) fn tells(&mut self, now: &Rolls) {
        let pace = 1.0 - part(self.slower);
        for (hand, side) in self.hands.iter_mut().zip(&now.sides) {
            hand.ground = GROUNDS.get(side.on as usize).unwrap_or(&GROUNDS[0]).below(part(side.cover), part(side.press));
            let speed = |v: f32| if v.is_finite() { v.clamp(-150.0, 150.0) * pace } else { 0.0 };
            hand.v.tells(speed(side.tread).abs());
            hand.told = *side;
        }
        self.skids(now, self.since.min(OLD));
        self.now.sides = now.sides;
        let along = 0.5 * (now.sides[0].along + now.sides[1].along);
        self.along.tells(if along.is_finite() { along.abs().min(150.0) * pace } else { 0.0 });
        if let Some([seen, over, met]) = self.seen {
            for (left, right) in [(0, 1), (2, 3)] {
                match [left, right].map(|i| now.rails[i] != met[i]) {
                    [true, true] => self.meets(now, left > 1, 0.0),
                    [true, false] => self.meets(now, left > 1, -1.0),
                    [false, true] => self.meets(now, left > 1, 1.0),
                    _ => {}
                }
            }
            // The hardest of the new knocks counts; two at once are felt in both hands.
            let new = |i: usize| if now.knocks[i] != seen[i] { now.hard[i] } else { 0.0 };
            let [left, right] = [new(0).max(0.7 * new(2)), new(1).max(0.7 * new(3))];
            let hard = left.max(right);
            if hard > 0.0 {
                let kerb = (0..4).any(|i| new(i) > 0.0 && now.kerb[i] != 0);
                self.knocks(part(hard), (right - left) / hard, new(0).max(new(1)) == 0.0, kerb);
            }
            for (left, right) in [(0, 1), (2, 3)] {
                let larger = if now.high[left].abs() > now.high[right].abs() { left } else { right };
                match [left, right].map(|i| now.over[i] != over[i]) {
                    [true, true] => self.runs_over(now, larger, 0.0),
                    [true, false] => self.runs_over(now, left, -1.0),
                    [false, true] => self.runs_over(now, right, 1.0),
                    _ => {}
                }
            }
        }
        self.wades(now);
        let new = [0, 1].map(|side| now.stuck[side] != 0 && !self.stuck[side]);
        if new != [false; 2] {
            self.jam(if new[0] == new[1] || now.one != 0 { 0.0 } else if new[1] { ASIDE } else { -ASIDE });
        }
        self.stuck = now.stuck.map(|s| s != 0);
        (self.seen, self.now, self.since) = (Some([now.knocks, now.over, now.rails]), *now, 0.0);
    }

    /// Which tyres skid and how much, once per game frame of `dt` seconds.
    fn skids(&mut self, now: &Rolls, dt: f32) {
        let Rear { goes: [aside, ahead], slides, slip } = now.rear;
        let (speed, angle) = (aside.hypot(ahead), aside.abs().atan2(ahead.abs()).to_degrees());
        let spin = now.sides.iter().filter(|side| side.touches != 0 && side.slides > 0.5).fold(0.0, |most: f32, side| most.max(side.slip));
        let [faster, gives] = now.spins;
        let valid = [speed, angle, slides, slip, spin, faster, gives].iter().all(|x| x.is_finite());
        let (from, slip_from) = (ANGLES[self.strong.angle.min(ANGLES.len() - 1)], SLIPS[self.strong.angle.min(SLIPS.len() - 1)]);
        let s = &mut self.skid;
        if now.flies != 0 || !valid {
            (s.causes, s.to, s.buried) = (Default::default(), [0.0; 2], false);
            return;
        }
        let on = s.causes.map(|cause| usize::from(cause.on));
        let meets = [
            // A vehicle that reverses does not drift, but one that has turned around while it slides still does.
            angle > from * [1.0, AGAIN][on[DRIFTS]] && speed > MOVES[on[DRIFTS]] && slides > slip_from * [1.0, HOLDS_AT][on[DRIFTS]] && (s.causes[DRIFTS].on || ahead > 0.0),
            // While the ABS pulses, no wheel is locked for good.
            now.locked != [0; 2] && speed > MOVES[on[LOCKED]] && !self.brakes.0,
            now.stuck != [0; 2],
            spin > BURNS && speed < STAYS[on[SPINS]],
            faster > SPUN[on[SETS_OFF]] && gives > GIVES_WAY[on[SETS_OFF]] && speed < UP_TO[on[SETS_OFF]] && !(s.causes[SPINS].on && speed < MOVES_OFF)
                && !self.brakes.0 && now.stuck == [0; 2] && now.tracks == 0,
        ];
        let mut after = AFTER;
        if speed > CHIRPS.0 {
            after[SETS_OFF] = CHIRPS.1;
        }
        s.causes.iter_mut().zip(meets).zip(after).for_each(|((cause, meets), after)| cause.step(dt, meets, after));
        let grows = |x: f32, from: f32, to: f32| part((x - from) / (to - from));
        let (full, fast, of_angle) = FULLY;
        let drift = of_angle * grows(angle, from, from + full) + (1.0 - of_angle) * grows(slip, 1.0, fast);
        let away = if now.one != 0 { [1.0; 2] } else if aside > 0.0 { [AWAY, 1.0] } else { [1.0, AWAY] };
        let straight = mix(STRAIGHT, grows(speed, MOVES[0], 20.0));
        let on_side = |of: [u32; 2]| of.map(|of| if of != 0 { 1.0 } else { 0.0 });
        let each = [
            (mix(SIDEWAYS, drift), away, slip / 10.0),
            (straight, on_side(now.locked), speed / 15.0),
            (straight, on_side(now.stuck), speed / 15.0),
        ];
        let loud = |db: f32| 10f32.powf((db - WHOLE) / 20.0);
        s.to = [0.0; 2];
        // Snow covers the ground below it.
        let snowed = [0, 1].map(|i| now.sides[i].cover >= SNOWY);
        let yields = [0, 1].map(|i| loose(&now.sides[i]) && !snowed[i]);
        s.buried = s.causes[SETS_OFF].on && snowed == [true; 2];
        for (by, (db, hands, fast)) in each.into_iter().enumerate().filter(|(by, _)| s.causes[*by].on && self.strong.slides > 0.0) {
            // Unpaved ground gives way under tyres that are locked; and a rim has its own hits (tyres.rs), which a skid would
            // mask.
            let to: [f32; 2] = std::array::from_fn(|i| {
                let rim = now.flat[i] == RIM || now.flat[i + 2] == RIM;
                let db = if yields[i] { db - YIELDING } else { db };
                if rim || by != DRIFTS && loose(&now.sides[i]) { 0.0 } else { self.strong.slides * loud(db + self.hands[i].ground.skid[0]) * hands[i] }
            });
            if to[0].max(to[1]) > s.to[0].max(s.to[1]) {
                // With the wheels of one side on a road, they scrape as on that.
                let of = if yields[0] == yields[1] { usize::from(to[1] > to[0]) } else { usize::from(yields[0]) };
                (s.by, s.fast, s.higher, s.yields) = (by, part(fast), self.hands[of].ground.skid[1], yields[of]);
            }
            s.to = [0, 1].map(|i| s.to[i].max(to[i]));
        }
        if super::measure::ON {
            if s.to != [0.0; 2] {
                s.most = [s.most[0] + dt, s.most[1].max(angle), s.most[2].max(speed)];
            } else if s.most[0] > 0.0 {
                let [time, angle, speed] = std::mem::take(&mut s.most);
                s.many += 1;
                if time > 0.2 && s.many <= 150 {
                    tracing::info!("TEST skid {}: {time:.2} s, {}, up to {angle:.0} degrees, {speed:.1} m/s", s.many, CAUSES[s.by]);
                }
            }
        }
    }

    /// A wheel stops turning while the vehicle moves on: one hard hit. The sliding that follows is rendered in
    /// [`Self::slips`]. A damaged wheel may jam every other second: each further hit is attenuated ([`JAMS`]).
    fn jam(&mut self, side: f32) {
        if self.jammed < JAMS.0 || self.now.flies != 0 {
            return;
        }
        let by = JAM / (1.0 + JAMS.1[0] * self.jams).min(JAMS.1[1]) * mix([0.6, 1.0], part(self.along.line / 10.0)) * self.strong.slides;
        (self.jammed, self.jams) = (0.0, self.jams + 1.0);
        self.told.jams += 1;
        let g = &mut self.grains;
        let [a, b] = [0.07, 0.07].map(|by| g.unlike(by));
        g.strike(0.0, (168.0 * a, Crisp, 0.8 * by), (74.0 * b, Thud, by), 0.003, side);
    }

    /// A front or rear wheel, or both of them (`side` 0), ran over a small edge: a short dry knock if it leads upwards
    /// or is low, a softer one if it leads downwards. `i`: index of the wheel whose height counts.
    fn runs_over(&mut self, now: &Rolls, i: usize, side: f32) {
        let (high, back) = (now.high[i], i > 1);
        // The rear wheel reaches an edge already rendered for the front wheel, or all wheels jump at once. Not rendered
        // either: on a rumble strip, during or just after a jump, or with a spring just compressed.
        let same = back && (self.edge < 0.03 || self.due.iter().flatten().any(|due| meets_at(due.side, side) && due.after.abs() < SAME));
        if !high.is_finite() || same || self.unpaved() || self.on_strip() || self.flies > 0.0 || self.down < 0.15 || self.knocked.0 < ONE {
            return;
        }
        let along = self.along.line;
        // The rear wheel reaches the edge once the vehicle has covered the distance between its axles.
        let (after, follows) = (now.long / along.max(0.1), !back && now.long > 0.5 && along > 3.0);
        self.edge = 0.0;
        let [low, most] = EDGES;
        let level = mix(HEAVY, part((high.abs() - low) / (most - low)).sqrt()) * mix([0.9, 1.2], part(along / 25.0)) * if back { BEHIND } else { 1.0 };
        // The highest ones are kerbs and the edges of potholes.
        let hard = high.abs() >= most;
        let share = if hard {
            self.habit.hard();
            1.0
        } else {
            self.habit.small(Of::Edge, EDGED + 20.0 * (level / HEAVY[0]).log10(), 0.0).unwrap_or(0.0)
        };
        let heavy = level * self.grains.unlike(0.12) * share * self.strong.bumps;
        // 0 for an upward edge or a drop of up to 2 cm, 1 for a drop of 5 cm or more.
        let edge = Edge { after, side, share, hard, heavy, metal: now.metal[i] != 0, down: part((-high - 0.02) / 0.03), done: false };
        if follows && let Some(free) = self.due.iter_mut().find(|due| due.is_none()) {
            *free = Some(Edge { heavy: BEHIND * heavy, ..edge });
        }
        if share == 0.0 {
            return;
        }
        self.told.edges += 1;
        self.hit = self.hit.max(0.6 * share);
        self.edges(edge);
        self.told.top = self.told.top.max(heavy);
        if super::measure::ON {
            super::measure::note(3, &[i as f32, high, heavy, along].map(f32::to_le_bytes).concat());
        }
    }

    /// The knock of a small edge, now.
    fn edges(&mut self, Edge { heavy, metal, down, side, .. }: Edge) {
        let g = &mut self.grains;
        let [a, b] = [0.08, 0.08].map(|by| g.unlike(by));
        let [hz, low] = if metal { [204.0, 108.0] } else { [mix([176.0, 150.0], down), mix([94.0, 80.0], down)] };
        g.strike(0.0, (hz * a, Crisp, mix([0.8, 0.25], down) * heavy), (low * b, Round, heavy), 0.0025, side);
    }

    /// Wheels of the front or of the rear axle (`back`) meet a rail of a railway: on one side, or on both (`side` 0). While
    /// the vehicle drives along the tracks each contact is one knock in that hand; a fast crossing is rendered as a whole.
    fn meets(&mut self, now: &Rolls, back: bool, side: f32) {
        let (since, along) = (std::mem::replace(&mut self.rail, 0.0), self.along.line);
        if self.crosses > 0.0 || self.flies > 0.0 || along < CREEPS {
            return;
        }
        let long = if now.long > 0.5 { now.long } else { 2.6 };
        let every = [(0.0, 1.0), (GAUGE, 1.0), (long, LAST), (long + GAUGE, LAST)];
        let whole = since > BEFORE && along > FASTER;
        let all = match (whole, back) {
            (true, false) => &every[..],
            (true, true) => &every[2..],
            (false, false) => &every[..1],
            (false, true) => &every[2..3],
        };
        let (first, last) = (all[0].0, all[all.len() - 1].0);
        if whole {
            self.crosses = (last - first + 2.0 * GAUGE) / along + 0.05;
        }
        // The springs and the edges of the rail are the same event.
        (self.knocked, self.hit) = ((0.0, 1.0), 1.0);
        let (side, strong) = (if whole { 0.0 } else { side }, mix([0.7, 1.0], part(along / FASTER)) * self.strong.bumps);
        // A whole crossing counts as one: its first contact that is felt has the share of all of them.
        let (g, mut felt) = (&mut self.grains, None);
        for (way, by) in all {
            let at = (way - first) / along;
            let share = match felt {
                Some((last, share)) => Some(share).filter(|_| self.habit.has_room(at - last)),
                None => self.habit.small(Of::Rail, RAILED, at),
            };
            let Some(share) = share else { continue };
            felt = Some((at, share));
            let by = by * strong * share * g.unlike(0.06);
            let [a, b] = [0.05, 0.05].map(|by| g.unlike(by));
            g.strike(at, (208.0 * a, Crisp, RAIL[0] * by), (102.0 * b, Round, RAIL[1] * by), 0.0025, side);
            self.told.rails += 1;
            self.told.top = self.told.top.max(RAIL[0] * by);
        }
        if let Some((last, _)) = felt {
            self.habit.goes_on(last);
        }
    }

    /// Wheels that drive into standing water ([`POOLS`]). A wet road has none.
    fn wades(&mut self, now: &Rolls) {
        let along = self.along.line;
        let follows = DRY.max((now.long + FOLLOWS) / along.max(1.0));
        let into = [0, 1].map(|i| self.splash[i] > LATER && match now.sides[i].wet {
            FRONT => self.dry[i] > DRY,
            REAR => self.dry[i] > follows,
            _ => false,
        });
        if into != [false; 2] && along > POOLS[0] && now.flies == 0 {
            (0..2).filter(|i| into[*i]).for_each(|i| (self.splash[i], self.again[i], self.spray[i]) = (0.0, true, 0.3));
            self.told.pools += 1;
            self.pushes(into, 1.0);
        }
        (0..2).filter(|i| now.sides[*i].wet != 0).for_each(|i| self.dry[i] = 0.0);
    }

    /// The push of the water against the wheels on these sides. `by`: level relative to that at this speed.
    fn pushes(&mut self, on: [bool; 2], by: f32) {
        let fast = part((self.along.line - POOLS[0]) / (POOLS[1] - POOLS[0]));
        let side = match on { [true, true] => 0.0, [true, false] => -1.0, _ => 1.0 };
        let g = &mut self.grains;
        let by = by * 10f32.powf((mix(PUSHES, fast) - PUSH) / 20.0) * g.unlike(0.08) * self.strong.bumps;
        let [a, b] = [0.06, 0.10].map(|by| g.unlike(by));
        g.hit(0.0, 74.0 * a, Swell, by, side);
        g.hit(0.011, 103.0 * b, Swell, 0.4 * by, side);
        self.told.top = self.told.top.max(by);
    }

    /// Whether a wheel at the front is on unpaved ground, and none on a metal grid; or the vehicle is on the sleepers and the
    /// ballast of a railway. Such ground is uneven throughout, and large parts of the map are unpaved: compressed springs,
    /// edges and sliding are not rendered there. Landings after a jump, blocked wheels and rumble strips are; the latter are
    /// known by the title's sound and often lie between the road and the ground beside it.
    fn unpaved(&self) -> bool {
        self.now.tracks != 0 || self.now.sides.iter().any(loose) && self.now.sides.iter().all(|side| side.on != On::Metal as u32)
    }

    /// Whether the vehicle is on a rumble strip: small edges reported by its wheels are then ridges that have already
    /// been rendered.
    fn on_strip(&self) -> bool {
        self.now.strip != [0; 2] || self.tooth < 0.25 && self.teeth > 1.5
    }

    /// The title plays its sound for a rumble strip, and the ridge follows in `after` seconds: a sharp pulse in the
    /// hand whose wheels are on the strip. `loud`: level of that sound in the title's mix.
    pub(super) fn tooth(&mut self, after: f32, loud: f32) {
        if self.tooth + after < TOOTH || !self.habit.has_room(self.tooth + after) || self.since > OLD || self.along.line < 2.0 || self.now.strip != [0; 2] || self.now.tracks != 0 {
            return;
        }
        self.tooth = -after;
        self.told.teeth += 1;
        let side = match self.now.beside.map(|b| b != 0) { [false, true] => 1.0, [true, false] => -1.0, _ => 0.0 };
        let g = &mut self.grains;
        let by = mix(TEETH, part(loud / 0.02)) * self.habit.share(Of::Joint) * g.unlike(0.10) * self.strong.bumps;
        self.teeth += 1.0;
        let [a, b] = [0.05, 0.05].map(|by| g.unlike(by));
        g.strike(after, (184.0 * a, Crisp, by), (98.0 * b, Round, 0.7 * by), 0.0025, side);
        self.told.top = self.told.top.max(by);
        if super::measure::ON {
            super::measure::note(4, &[side, by, after, loud].map(f32::to_le_bytes).concat());
        }
    }

    /// The title plays its sound for a joint in the road, under one wheel: a short dry knock in the hand of that wheel, `after` seconds from now.
    /// `loud`: level of that sound in the title's mix, left and right. The sounds of a grating or a rumble strip are the same, but those are
    /// rendered by [`Self::strips`].
    pub(super) fn joins(&mut self, after: f32, [left, right]: [f32; 2]) {
        if self.since > OLD || self.along.line < MOVES_ON || self.on_strip() || self.now.tracks != 0 || self.now.flies != 0 || !(left.max(right) > 0.0) {
            return;
        }
        let Some(share) = self.habit.small(Of::Joint, JOINED, after) else { return };
        let side = if self.now.one != 0 { 0.0 } else if right > ASIDE_OF * left { 1.0 } else if left > ASIDE_OF * right { -1.0 } else { 0.0 };
        let (levels, [usual, loud]) = SEAMS;
        let g = &mut self.grains;
        let by = mix(levels, part((left.max(right) - usual) / (loud - usual))) * g.unlike(0.08) * share * self.strong.bumps;
        let hz = SEAM * g.unlike(0.05);
        g.hit(after, hz, Tick, by, side);
        self.told.teeth += 1;
        self.told.top = self.told.top.max(by);
        if super::measure::ON {
            super::measure::note(4, &[side, by, after, left.max(right)].map(f32::to_le_bytes).concat());
        }
    }

    /// The title plays a sound for the springs. Its beginning does not reveal the cause, but in the air it can only be
    /// the landing.
    pub(super) fn hears(&mut self) {
        self.falls_now();
        self.told.heard += 1;
    }

    /// A jolt from below with this severity (0 to 1), detected like a crash: a landing after a jump, or a ditch.
    pub(super) fn sits(&mut self, hard: f32) {
        if self.down > 0.15 && (hard > DITCH || !self.unpaved()) {
            self.lands(part(hard));
        }
    }

    /// The underside strikes the road with this severity (0 to 1): one short dry knock in both hands, on any ground. None
    /// beside a landing, or beside a knock of a wheel that is about as hard.
    pub(super) fn bottoms(&mut self, hard: f32) {
        if self.falls_now() || self.down < 0.15 || self.knocked.0 < ONE && hard < 1.4 * self.knocked.1 + 0.06 {
            return;
        }
        (self.knocked, self.hit) = ((0.0, hard), self.hit.max(part(0.35 + 1.5 * hard)));
        self.told.knocks += 1;
        self.habit.hard();
        let g = &mut self.grains;
        let heavy = mix(UNDER, hard) * g.unlike(0.10) * self.strong.bumps;
        let [a, b] = [0.08, 0.08].map(|by| g.unlike(by));
        g.strike(0.0, (168.0 * a, Crisp, heavy), (98.0 * b, Round, 0.8 * heavy), 0.0025, 0.0);
        self.told.top = self.told.top.max(heavy);
    }

    /// A spring is compressed with this severity (0 to 1): a click, and its low-frequency part 3 ms later. `back`: only at
    /// the rear; `kerb`: at a kerb, which has unpaved ground on one side as often as not.
    fn knocks(&mut self, hard: f32, side: f32, back: bool, kerb: bool) {
        // Not rendered as a knock: the landing after a jump, a weak knock at an edge or on a rumble strip, and a
        // repetition of the last one.
        let light = !kerb && (self.edge < ONE && hard < 0.2 || self.on_strip() && hard < if self.now.strip != [0; 2] { 0.45 } else { 0.3 });
        if self.falls_now() || self.unpaved() && !kerb || self.down < 0.15 || light || self.knocked.0 < ONE && hard < 1.4 * self.knocked.1 + 0.06 {
            return;
        }
        if kerb {
            return self.climbs(hard, side, back);
        }
        let [least, most, soft] = BUMPS;
        let level = mix([least, most], hard.powf(1.6));
        // The same bump under the rear wheel.
        let same = |bump: &&Bump| back && meets_at(bump.side, side) && bump.after.abs() < SAME;
        let share = if level >= soft {
            self.habit.hard();
            1.0
        } else if let Some(bump) = self.bumps.iter().flatten().filter(same).min_by(|a, b| a.after.abs().total_cmp(&b.after.abs())) {
            self.habit.again((!bump.hard).then_some(Of::Edge), bump.share).unwrap_or(0.0)
        } else {
            self.habit.small(Of::Edge, LIGHTLY + 20.0 * (level / least).log10(), 0.0).unwrap_or(0.0)
        };
        if !back && self.now.long > 0.5 && let Some(free) = self.bumps.iter_mut().find(|bump| bump.is_none()) {
            *free = Some(Bump { after: self.now.long / self.along.line.max(0.1), side, share, hard: level >= soft });
        }
        if share == 0.0 {
            return;
        }
        (self.knocked, self.hit) = ((0.0, hard), self.hit.max(part(0.35 + 1.5 * hard) * share));
        self.told.knocks += 1;
        let g = &mut self.grains;
        let heavy = level * g.unlike(0.12) * share * self.strong.bumps;
        let [a, b] = [0.09, 0.09].map(|by| g.unlike(by));
        if heavy < soft {
            // Weak, as from a grating or a low edge: short and dry.
            g.strike(0.0, (172.0 * a, Crisp, heavy), (96.0 * b, Round, 0.8 * heavy), 0.0025, side);
        } else {
            let crack = (0.40 + 0.55 * heavy).min(1.0) * heavy.min(1.0).sqrt();
            g.strike(0.0, (mix([176.0, 156.0], hard) * a, Crisp, crack), (mix([72.0, 61.0], hard) * b, Thud, heavy), 0.003, side);
        }
        self.told.top = self.told.top.max(heavy);
    }

    /// The wheels of one side or of an axle hit a kerb: one hard dry blow, in both hands and mostly in that of its side.
    fn climbs(&mut self, hard: f32, side: f32, back: bool) {
        super::power::whole(0.15);
        self.habit.hard();
        (self.knocked, self.hit, self.kerbed) = ((0.0, hard), 1.0, Some(hard));
        self.told.knocks += 1;
        let loud = mix(KERBS, hard) * self.grains.unlike(0.05).min(1.0) * if back { REAR_KERB } else { 1.0 } * self.strong.bumps;
        let hand = |hand: f32| loud * (1.0 - (1.0 - ACROSS) * part(-hand * side));
        self.hammers.put(if hard < WEIGHTY { Blow::Light } else { Blow::Heavy }, PEAK, [hand(-1.0), hand(1.0)]);
        self.told.top = self.told.top.max(loud);
    }

    /// The severity of a kerb that was hit since the last call.
    pub(super) fn kerbed(&mut self) -> Option<f32> {
        self.kerbed.take()
    }

    /// Renders the landing if the vehicle has been in the air long enough for a jump. Returns whether it has.
    fn falls_now(&mut self) -> bool {
        if self.flies < FLIGHT {
            return false;
        }
        self.lands(if self.falls > 0.0 { (self.falls / FALLS).clamp(LEAST, 1.0) } else { LEAST });
        true
    }

    /// A landing with this severity (0 to 1): in both hands, with a stronger low-frequency part than click, and one
    /// rebound of the springs.
    fn lands(&mut self, hard: f32) {
        super::power::whole(0.15);
        self.habit.hard();
        (self.flies, self.down, self.knocked, self.hit) = (0.0, 0.0, (0.0, hard), 1.0);
        self.told.lands += 1;
        let g = &mut self.grains;
        let heavy = mix(LANDS, hard.powf(0.9)) * g.unlike(0.10) * self.strong.bumps;
        let [a, b, c, d] = [0.12, 0.10, 0.15, 0.15].map(|by| g.unlike(by));
        // The harder the landing, the more likely the pulse has four oscillations instead of two.
        let long = g.dice.roll() < 2.2 * (hard - 0.40);
        g.strike(0.0, (146.0 * a, Round, (0.8 * heavy).min(0.9)), (mix([68.0, 59.0], hard) * b, if long { Heavy } else { Thud }, heavy), 0.005, 0.0);
        g.hit(mix([0.105, 0.150], hard) * c, 67.0 * b, Thud, 0.42 * heavy * d, 0.0);
        self.told.top = self.told.top.max(heavy);
    }

    /// Called before each block. `falls`: fall speed now or until a moment ago (m/s). `pulses`: rate of the ABS pulses
    /// (per second); None: no pulses.
    pub(super) fn turn(&mut self, falls: f32, pulses: Option<f32>, strong: Strong) {
        (self.falls, self.strong, self.brakes) = (falls, strong, (pulses.is_some(), pulses.unwrap_or(self.brakes.1)));
        if self.since > OLD {
            // Pulses that are already scheduled play to their end; the next report starts afresh.
            self.quiet();
        }
    }

    fn quiet(&mut self) {
        for hand in &mut self.hands {
            (hand.v, hand.pushed, hand.told.touches) = (Glide::default(), 0.0, 0);
        }
        self.skid = Skid { most: self.skid.most, many: self.skid.many, ..Skid::default() };
        (self.along, self.seen, self.flies, self.pulse, self.due, self.bumps) = (Glide::default(), None, 0.0, 0.0, [None; 8], [None; 8]);
    }

    /// Resets the state when the player is no longer in a vehicle. Pulses that are already scheduled play to their end.
    pub(super) fn rests(&mut self) {
        self.quiet();
        (self.since, self.knocked, self.down) = (9.0, (9.0, 0.0), 9.0);
    }

    /// Adds the effect to `block`, at the level of the title's mix (see grain.rs).
    pub(super) fn add(&mut self, block: &mut [[f32; 2]]) {
        for piece in block.chunks_mut(STEP) {
            // The block length need not be a multiple of [`STEP`]. Without this count, the time and with it the ABS
            // pulses would run too fast.
            self.owed += piece.len();
            if self.owed >= STEP {
                self.owed -= STEP;
                self.step();
            }
            self.grains.blend(piece);
        }
        self.hammers.add(block, 1.0 / LOUDER);
    }

    fn step(&mut self) {
        for ago in [&mut self.since, &mut self.knocked.0, &mut self.down, &mut self.edge, &mut self.tooth, &mut self.jammed, &mut self.rail] {
            *ago += DT;
        }
        self.habit.step(DT);
        self.jams *= 1.0 - DT / JAMS.2;
        self.crosses -= DT;
        self.dry.iter_mut().chain(&mut self.splash).for_each(|ago| *ago += DT);
        // Kept for a while after the rear wheels have reached them, as these can report them later than calculated.
        for i in 0..self.due.len() {
            let Some(edge) = &mut self.due[i] else { continue };
            edge.after -= DT;
            let (edge, comes) = (*edge, edge.after <= 0.0 && !std::mem::replace(&mut edge.done, true));
            if edge.after <= -SAME {
                self.due[i] = None;
            }
            if comes && self.since < OLD && self.habit.again((!edge.hard).then_some(Of::Edge), edge.share).is_some() {
                self.edges(edge);
            }
        }
        for slot in &mut self.bumps {
            if let Some(bump) = slot {
                bump.after -= DT;
                if bump.after <= -SAME {
                    *slot = None;
                }
            }
        }
        self.teeth *= 1.0 - DT / RECENT;
        self.hit = (self.hit - DT / BACK).max(0.0);
        if self.since > OLD || self.strong.ground + self.strong.slides + self.strong.abs + self.strong.bumps == 0.0 {
            return;
        }
        let along = self.along.step(DT);
        if self.now.flies != 0 {
            self.flies += DT;
        } else if !self.falls_now() {
            self.flies = 0.0;
        }
        self.pulse = if self.brakes.0 { 1.0 } else { (self.pulse - DT / 0.08).max(0.0) };
        self.gets_used(along);
        self.stretches(along);
        let room = 1.0 - 0.8 * self.hit;
        self.slips(room);
        self.rubs(room);
        self.strips(along, room);
        self.sleepers(along, room);
        self.sprays(along);
        for i in 0..if self.now.one != 0 { 1 } else { 2 } {
            self.hand(i, along, room);
        }
        self.pedal(along);
    }

    /// Reduces constant conditions to 75% after 4 s, until something changes: the speed by more than a tenth, a knock,
    /// or tyres that skid.
    fn gets_used(&mut self, along: f32) {
        if (along - self.pace).abs() > 0.1 * self.pace + 0.5 || self.hit > 0.5 || self.skid.share > 0.2 {
            (self.same, self.pace) = (0.0, along);
        }
        self.same += DT;
        let to = if self.same < 4.0 { 1.0 } else { 0.75 };
        self.news += (to - self.news) * (DT / if to > self.news { 0.25 } else { 3.0 });
    }

    /// Varies the roughness of the road: every 7 to 26 m it changes gradually to another value.
    fn stretches(&mut self, along: f32) {
        self.way[0] += along * DT / self.way[1];
        if self.way[0] >= 1.0 {
            let dice = &mut self.grains.dice;
            (self.rough, self.way) = ([self.rough[1], dice.roll()], [0.0, mix([7.0, 26.0], dice.roll())]);
        }
    }

    /// Renders the beginning of a skid. `room`: share that remains during a knock.
    fn slips(&mut self, room: f32) {
        let s = &mut self.skid;
        let on = s.to != [0.0; 2];
        let was = std::mem::replace(&mut s.on, on);
        (s.felt, s.ago, s.share) = ((s.felt - DT).max(0.0), s.ago + DT, f32::from(u8::from(s.felt > 0.0)));
        if on {
            self.told.slid[s.by] += DT;
            // One side skids, or both of them with the stronger effect on the side to which the vehicle slides.
            let [left, right] = s.to;
            let way = if left == 0.0 || right == 0.0 || s.by == DRIFTS { (right - left).signum() * f32::from(u8::from(right != left)) } else { 0.0 };
            if !was && (s.had == 0.0 || s.ago > ANEW) {
                (s.way, s.ago, s.felt, s.had) = (way, 0.0, FELT, self.habit.another(Of::Skid));
                let one = left == 0.0 || right == 0.0;
                self.scrapes(room, one);
            }
            let s = &mut self.skid;
            if !was {
                (s.lasts, s.due, s.scrape) = (0.0, PAUSES[1], [0; 2]);
            }
            if self.strong.long && s.causes[DRIFTS].on && s.felt == 0.0 {
                self.drags(room, way);
            }
        }
    }

    /// One step of a drift that goes on: the next contact of the present scrape, or the first one of a new one. `room`: share that remains during
    /// a knock; `way`: the side to which the vehicle slides.
    fn drags(&mut self, room: f32, way: f32) {
        let (s, g) = (&mut self.skid, &mut self.grains);
        // The ground under the wheels recedes meanwhile.
        s.share = 1.0;
        s.lasts += DT;
        s.due -= DT;
        if s.due > 0.0 {
            return;
        }
        if s.scrape[1] == 0 {
            s.scrape = [mix(SCRAPING, g.dice.roll()) as usize; 2];
        }
        let along = 1.0 - (s.scrape[1] - 1) as f32 / (s.scrape[0] - 1) as f32;
        let (shape, higher) = if s.yields { (Round, 0.8 * s.higher) } else { (Tick, s.higher) };
        let (less, [from, to]) = WEARS;
        let worn = 10f32.powf(-less * part((s.lasts - from) / (to - from)) / 20.0);
        let ground = if s.yields { SOFTLY } else { 1.0 };
        // The pulses of the ABS remain distinct.
        let by = BESIDE * ground * s.to[0].max(s.to[1]) * mix([1.0, EASES], along) * mix([0.7, 1.0], g.dice.roll()) * worn * room * (1.0 - 0.5 * self.pulse);
        let hz = mix(LOWERS, along) * higher * g.unlike(0.12);
        g.hit((DT + s.due).max(0.0), hz, shape, by, way * mix(OUTWARDS, along));
        s.scrape[1] -= 1;
        s.due += if s.scrape[1] == 0 { mix(PAUSES, s.fast) * mix(VARIED, g.dice.roll()) } else { mix(DRAGS, along) * mix([0.75, 1.25], g.dice.roll()) };
    }

    /// Level of the present skid as an event (1 = full scale). `room`: share that remains during a knock.
    fn slip(&self, room: f32) -> f32 {
        let s = &self.skid;
        let ground = 10f32.powf(self.hands[usize::from(s.way > 0.0)].ground.skid[0] / 20.0) * if s.yields { SOFTLY } else { 1.0 };
        mix(LETS_GO, s.fast) * ground * self.strong.slides * s.had * room
    }

    /// The scrape with which a skid begins. `one`: only the wheels of one side skid.
    fn scrapes(&mut self, room: f32, one: bool) {
        let (loud, s, g) = (self.slip(room), &self.skid, &mut self.grains);
        let (shape, higher) = if s.yields { (Round, 0.8 * s.higher) } else { (Tick, s.higher) };
        let mut at = 0.0;
        for i in 0..SCRAPES {
            let part = i as f32 / (SCRAPES - 1) as f32;
            let by = loud * mix(WANES, part) * mix([0.7, 1.0], g.dice.roll());
            let side = if one { s.way } else { s.way * mix(SWEEPS, part) };
            let hz = mix(LOWERS, part) * higher * g.unlike(0.12);
            g.hit(at, hz, shape, by, side);
            at += mix(DRAGS, part) * mix([0.75, 1.25], g.dice.roll());
        }
    }

    /// Renders the front tyres that are turned at a standstill, by the ground under each of them ([`Under`]). The grains are
    /// timed by the angle, so that they stop with the wheels. `room`: share that remains during a knock.
    fn rubs(&mut self, room: f32) {
        let (now, strong) = (&self.now, self.strong.bumps * room);
        let under = [0, 1].map(|i| {
            let side = &now.sides[i];
            let is = |on: On| side.on == on as u32;
            if side.touches == 0 || now.flat[i] == RIM {
                None
            } else if side.cover > SNOWY {
                Some(&SNOWED)
            } else if is(On::Ice) {
                None
            } else if is(On::Gravel) {
                Some(&STONES)
            } else if is(On::Grass) {
                Some(&MEADOW)
            } else if loose(side) {
                Some(&SOIL)
            } else {
                Some(&HOLDS)
            }
        });
        // The hand on the side to which the wheels turn has the full level, and a hand whose wheel has no grip nothing.
        // A single front wheel is that of both hands.
        let toward = if now.one != 0 { [1.0; 2] } else if now.steers > 0.0 { [AWAY, 1.0] } else { [1.0, AWAY] };
        let (less, higher) = if now.one == BICYCLE { NARROW } else { (0.0, 1.0) };
        let each = [0, 1].map(|i| under[i].map_or(0.0, |u| toward[i] * 10f32.powf((u.high + less - WHOLE + if u.high == SCRUBS { self.hands[i].ground.skid[0] } else { 0.0 }) / 20.0)));
        let main = usize::from(each[1] > each[0]);
        // A skid is stronger than this.
        let Some(under) = under[main].filter(|_| now.steers.abs() > TURNS[0] && strong > 0.0 && self.skid.share == 0.0) else { return };
        self.told.rubbed.0 += DT;
        let fast = part((now.steers.abs() - TURNS[0]) / (TURNS[1] - TURNS[0]));
        let grains = &mut self.grains;
        if let Some(late) = next(&mut self.rubs, mix(under.rate, fast), [0.45, 2.4], grains) {
            let top = each[main];
            let by = top * mix([0.7, 1.0], grains.dice.roll());
            let side = if main == 1 { grain::side(each[0] / top) } else { -grain::side(each[1] / top) };
            let hz = higher * mix(under.hz, fast) * grains.unlike(0.14);
            self.told.rubbed.1 += 1;
            grains.touch(late, hz, under.shape, by * strong, side);
        }
    }

    /// Renders a rumble strip along the road in the hand whose wheels are on it: one ridge for each [`RIDGE`] covered, so that
    /// it is silent while the vehicle stands and ends with the strip. The front and the rear wheel of a side are one strip.
    /// All ridges of the growl begin in the same direction: it has their rate then, and is not a noise. `room`: share that
    /// remains during a knock.
    fn strips(&mut self, along: f32, room: f32) {
        let on = self.now.strip.map(|s| s != 0);
        if on == [false; 2] || self.now.flies != 0 || along < CREEPS {
            (self.ridge, self.strip) = (0.0, (self.strip - DT).max(0.0));
            return;
        }
        (self.strip, self.told.strips) = (self.strip + DT, self.told.strips + DT);
        if !self.now.strip.contains(&RIDGED) {
            return self.grating(on, along, room);
        }
        let (rate, g) = ((along / RIDGE).min(DENSEST), &mut self.grains);
        let Some(late) = next(&mut self.ridge, rate, [0.90, 2.0], g) else { return };
        let ((least, [from, to]), growls) = (RUNS_ON, rate > GROWLS);
        let uneven = if growls { mix([0.55, 1.0], g.dice.roll()) } else { g.unlike(0.10) };
        let by = RIDGES[usize::from(growls)] * uneven * mix([1.0, least], part((self.strip - from) / (to - from))) * room * self.strong.bumps;
        let side = match on { [true, true] => 0.0, [true, false] => -1.0, _ => 1.0 };
        let [a, b] = [0.05, 0.05].map(|by| g.unlike(by));
        if growls {
            g.click(late, 156.0 * a, by, side, true);
            g.click(late + 0.0025, 92.0 * b, 0.9 * by, side, true);
        } else {
            g.strike(late, (184.0 * a, Crisp, by), (98.0 * b, Round, 0.7 * by), 0.0025, side);
        }
        self.told.top = self.told.top.max(by);
    }

    /// Renders a metal grating in the hands whose wheels are on it: one light dry contact after another, with silence between them.
    fn grating(&mut self, on: [bool; 2], along: f32, room: f32) {
        let g = &mut self.grains;
        let Some(late) = next(&mut self.ridge, trill(along / BARS, TRILLS), [0.92, 1.6], g) else { return };
        let [from, to] = RUNS_ON.1;
        let by = GRATING * g.unlike(0.08) * mix([1.0, GRATED_ON], part((self.strip - from) / (to - from))) * room * self.strong.bumps;
        let side = match on { [true, true] => 0.0, [true, false] => -1.0, _ => 1.0 };
        let hz = mix(FINE, part(along / QUICK)) * g.unlike(0.04);
        g.hit(late, hz, Tick, by, side);
        self.told.top = self.told.top.max(by);
    }

    /// Renders the sleepers of a railway while the vehicle drives along the tracks: one knock on wood for each of them, or for
    /// every second, third ... one ([`RHYTHM`]), for both axles together. `room`: share that remains during a knock.
    fn sleepers(&mut self, along: f32, room: f32) {
        let on = self.now.ties.map(|on| on != 0);
        if on == [false; 2] || self.now.flies != 0 {
            self.every = 0.0;
            return;
        }
        if along < ROLLS_ON {
            return;
        }
        let (([apart, most], off), rate, begins) = (RHYTHM, along / SLEEPER, self.every == 0.0);
        let most = if self.habit.has_room(1.0 / most) { most } else { apart };
        if rate > (1.0 + off) * most * self.every || rate < (1.0 - off) * most * (self.every - 1.0) {
            self.every = (rate / most).ceil();
        }
        if begins {
            self.tie = self.every - CROSSED[0] / SLEEPER;
        }
        self.tie += rate * DT;
        let over = self.tie - self.every;
        if over < 0.0 {
            return;
        }
        self.tie = if over < rate * DT { over } else { 0.0 };
        if self.crosses > 0.0 || self.rail * along < CROSSED[1] {
            return;
        }
        let ((hz, high, full, aside), g) = (WOOD, &mut self.grains);
        let (db, after) = (mix(high, part((along - 2.0) / 8.0)), (DT - over / rate).max(0.0));
        let Some(share) = self.habit.small(Of::Rail, db, after) else { return };
        let by = 10f32.powf((db - full) / 20.0) * g.unlike(0.08) * share * room * self.strong.bumps;
        let side = match on { [true, true] => 0.0, [true, false] => -aside, _ => aside };
        let hz = hz * g.unlike(0.04);
        g.hit(after, hz, Thud, by, side);
        if share > 0.5 {
            super::power::full(POWERED);
        }
        self.told.ties += 1;
        self.told.top = self.told.top.max(by);
    }

    /// The rest of a splash while the wheel is in the water: its second push, and the spray.
    fn sprays(&mut self, along: f32) {
        let wet = self.now.sides.map(|side| side.wet != 0);
        let still = [0, 1].map(|i| self.again[i] && self.splash[i] >= STILL.0);
        if still != [false; 2] {
            self.again = [0, 1].map(|i| self.again[i] && !still[i]);
            let on = [0, 1].map(|i| still[i] && wet[i]);
            if on != [false; 2] {
                self.pushes(on, STILL.1);
            }
        }
        let (long, rate, loud) = SPRAY;
        let fast = mix([0.6, 1.0], part((along - POOLS[0]) / (POOLS[1] - POOLS[0]))) * self.strong.bumps;
        for i in (0..2).filter(|i| wet[*i] && (STILL.0..long).contains(&self.splash[*i])) {
            let g = &mut self.grains;
            if let Some(late) = next(&mut self.spray[i], rate, [0.25, 3.0], g) {
                let left = (long - self.splash[i]) / (long - STILL.0);
                let by = loud * fast * left * mix([0.4, 1.0], g.dice.roll());
                let hz = mix([168.0, 236.0], g.dice.roll());
                g.touch(late, hz, Crisp, by, [-1.0, 1.0][i]);
            }
        }
    }

    /// Whether driven wheels spin in snow while the vehicle sets off.
    pub(super) fn burns(&self) -> bool {
        self.skid.buried
    }

    /// Renders the wheel of one hand at this speed of the vehicle. `room`: share that remains during a knock.
    fn hand(&mut self, i: usize, along: f32, room: f32) {
        let (ground, brakes) = (self.strong.ground, 1.0 - 0.8 * self.pulse);
        let side = if self.now.one != 0 { 0.0 } else { [-1.0, 1.0][i] };
        let Hand { told, ground: g, .. } = self.hands[i];
        let h = &mut self.hands[i];
        let v = h.v.step(DT);
        if i == 0 && told.touches != 0 && v > 0.5 {
            self.told.on[(told.on as usize).min(KINDS - 1)] += DT;
            self.told.snow += if told.cover > 0.3 { DT } else { 0.0 };
        }
        if told.touches == 0 || g.loud * ground == 0.0 {
            h.pushed = 0.0;
            return;
        }
        h.turn = (h.turn + v / ROUND * DT).fract();
        // Rolling: grains by the distance covered. The more the tyres skid, the weaker they are.
        let lasts = mix([1.0, g.fast], part(v / 30.0)) * part(v / 0.6) * (1.0 + g.patches * (mix(self.rough, self.way[0]) - 0.5)) * (1.0 + g.turns * (1.0 - part(v / 14.0)) * (TAU * h.turn).cos());
        let loud = ground * lasts * (1.0 - 0.6 * self.skid.share) * room * self.news * brakes;
        let grains = &mut self.grains;
        if let Some(late) = next(&mut h.due[BREAK], v / (g.space + v / g.most), [0.35, 4.0], grains) {
            let luck = 0.15 + 0.85 * grains.dice.roll().powf(g.few);
            let hz = mix(g.hz, luck.sqrt()) * grains.unlike(0.10) * (1.0 - 0.12 * part(v / 25.0));
            grains.touch(late, hz, g.shape, g.loud * luck * loud, side);
        }
        let [far, hz, strong] = g.lumps;
        if let Some(late) = next(&mut h.due[LUMP], v / (far + v / 5.0), [0.30, 4.0], grains) {
            let (hz, by) = (hz * grains.unlike(0.12), strong * mix([0.5, 1.0], grains.dice.roll()) * part(v / 2.0));
            grains.touch(late, hz, Round, by * ground * room, side);
        }
        // Braking: loose material is pushed ahead of the wheel, with grains by the distance over which it is pushed.
        let pushes = (along - v).max(0.0);
        h.pushed = if pushes > 0.5 { (h.pushed + pushes * DT).min(3.0) } else { (h.pushed - 3.0 * DT).max(0.0) };
        if h.pushed > 0.05 && along > 0.5 && let Some(late) = next(&mut h.due[HEAP], pushes / (0.05 + pushes / 28.0), [0.45, 3.0], grains) {
            let hz = mix([128.0, 92.0], part(h.pushed / 2.0)) * grains.unlike(0.12);
            let by = g.plough * part(0.25 + h.pushed / 1.6) * mix([0.45, 1.0], grains.dice.roll()) * part(along / 3.0).sqrt();
            grains.touch(late, hz, Round, by * room * ground, 0.8 * side);
        }
    }

    /// The ABS pulse alternates between the left and the right front wheel, with one distinct pulse per cycle in each
    /// hand. A single front wheel has one for both hands.
    fn pedal(&mut self, along: f32) {
        if self.pulse == 0.0 || self.now.flies != 0 {
            self.turn = 0.0;
            return;
        }
        self.told.pulsed += DT;
        let (hz, was) = (self.brakes.1, self.turn);
        self.turn = (was + hz * DT).fract();
        // The slower the pulses, the lower their frequency.
        let high = mix([126.0, 140.0], part((hz - 9.0) / 4.0));
        let each: &[_] = if self.now.one != 0 { &[(0.0, 0.0)] } else { &[(0.0, -1.0), (0.5, 1.0)] };
        for &(at, side) in each {
            if (was..was + hz * DT).contains(&at) || self.turn < was && at < self.turn {
                let [a, b, c] = [0.06, 0.06, 0.12].map(|by| self.grains.unlike(by));
                let by = c * self.pulse * mix([0.6, 1.0], part(along / 15.0)) * self.strong.abs;
                self.grains.strike(0.0, (high * a, Crisp, PEDAL[0] * by), (0.52 * high * b, Round, PEDAL[1] * by), 0.003, side);
            }
        }
    }

    /// Expected level within the next `frames`, at the actuators.
    pub(super) fn soon(&self, frames: i32) -> f32 {
        self.grains.soon(frames).max(self.hammers.loudest())
    }

    /// Summary for the log since the last call; None: no events.
    pub(super) fn told(&mut self) -> Option<String> {
        let Counted { on, snow, slid, pulsed, rubbed, knocks, edges, teeth, strips, rails, ties, pools, lands, jams, top, heard } = std::mem::take(&mut self.told);
        let mut grounds: Vec<_> = NAMES.iter().zip(on).filter(|g| g.1 > 0.5).map(|(name, s)| format!("{name} {s:.0} s")).collect();
        if snow > 0.5 {
            grounds.push(format!("{snow:.0} s of it in snow"));
        }
        let skids: Vec<_> = CAUSES.iter().zip(slid).filter(|skid| skid.1 > 0.1).map(|(name, s)| format!("{s:.1} s {name}")).collect();
        let slid = if skids.is_empty() { "0 s".into() } else { skids.join(" + ") };
        (!grounds.is_empty() || knocks + edges + teeth + rails + ties + pools + lands + jams > 0 || !skids.is_empty() || pulsed > 0.2 || rubbed.1 > 0 || strips > 0.0).then(|| {
            let grounds = if grounds.is_empty() { "nothing".into() } else { grounds.join(", ") };
            format!("rolled on {grounds}; skidded {slid}, turned at a standstill {:.1} s with {} slips, brakes pulsed {pulsed:.1} s, {knocks} bumps, {edges} edges, {teeth} teeth, {strips:.1} s on rumble strips, {rails} rails, {ties} sleepers, {pools} puddles, {lands} landings, {jams} blocked wheels, {top:.2} at most ({heard} sounds of the springs)", rubbed.0, rubbed.1)
        })
    }
}

/// Whether the next event at a rate of `rate` per second falls into this step, and when (s). `due`: time until then, as
/// a share of the average interval. The intervals vary: a fixed share of `least`, plus a random part that is limited to
/// `longest` times its average.
fn next(due: &mut f32, rate: f32, [least, longest]: [f32; 2], grains: &mut Grains) -> Option<f32> {
    let goes = rate * DT;
    if *due > goes {
        *due -= goes;
        return None;
    }
    let late = if goes > 0.0 { (*due / goes).max(0.0) * DT } else { return None };
    *due += least + (1.0 - least) * grains.dice.gap().min(longest) - goes;
    Some(late)
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::LOUDER;
    use super::super::felt::levels;
    use super::super::grain::{HIGHEST, tests::{between as energy, force, parts}};
    use super::*;

    pub(crate) const ALL: Strong = Strong { ground: 1.0, slides: 1.0, abs: 1.0, bumps: 1.0, angle: 5, long: false };

    /// A wheel that rolls at `v` (m/s) on this ground.
    pub(crate) fn rolls(on: On, v: f32) -> Side {
        Side { tread: v, along: v, on: on as u32, press: 1.0, touches: 1, ..Side::default() }
    }

    fn both(side: Side) -> Rolls {
        Rolls { sides: [side; 2], long: 2.7, ..Rolls::default() }
    }

    /// `seconds` of output at the actuators. `does`: state of the wheels at a time (s), reported `fps` times per second
    /// at slightly irregular intervals.
    fn drive(road: &mut Road, fps: f32, seconds: f32, pulses: impl Fn(f32) -> Option<f32>, does: impl Fn(f32) -> Rolls) -> Vec<[f32; 2]> {
        falling(road, fps, seconds, |_| 0.0, pulses, does)
    }

    fn falling(road: &mut Road, fps: f32, seconds: f32, falls: impl Fn(f32) -> f32, pulses: impl Fn(f32) -> Option<f32>, does: impl Fn(f32) -> Rolls) -> Vec<[f32; 2]> {
        let (mut all, mut next) = (vec![[0.0f32; 2]; (seconds * RATE) as usize], 0.0f32);
        for (i, block) in all.chunks_mut(480).enumerate() {
            let t = i as f32 * 0.01;
            if t + 0.005 >= next {
                road.tells(&does(t));
                next += (1.0 + 0.25 * (37.0 * t).sin()) / fps;
            }
            road.turn(falls(t), pulses(t), ALL);
            road.add(block);
        }
        all.iter().map(|x| x.map(|x| x * LOUDER)).collect()
    }

    fn goes(on: On, v: f32) -> Vec<[f32; 2]> {
        drive(&mut Road::new(5), 25.0, 8.0, |_| None, |_| both(rolls(on, v)))
    }

    fn top(of: &[[f32; 2]]) -> f32 {
        of.iter().flatten().fold(0.0, |t, x| t.max(x.abs()))
    }

    fn rms(of: &[[f32; 2]], hand: usize) -> f32 {
        (of.iter().map(|x| x[hand] * x[hand]).sum::<f32>() / of.len() as f32).sqrt()
    }

    /// Level in the left hand, in dB above the perception threshold: median and 90th percentile of the maxima of all
    /// 100 ms periods. For comparison, the player's footsteps have 14 dB (walking), 19 (jogging) and 22 (sprinting).
    pub(crate) fn strong(of: &[[f32; 2]]) -> [f32; 2] {
        let ms = levels(&of.iter().map(|x| x[0]).collect::<Vec<_>>(), 3);
        let mut tenths: Vec<f32> = ms.chunks_exact(100).map(|c| c.iter().copied().fold(f32::MIN, f32::max)).collect();
        tenths.sort_by(f32::total_cmp);
        [5, 9].map(|part| tenths[tenths.len() * part / 10])
    }

    /// Times (ms) at which the level exceeds `least` after at least `apart` ms below it.
    fn begins(of: &[[f32; 2]], hand: usize, least: f32, apart: usize) -> Vec<usize> {
        let ms: Vec<f32> = of.chunks(48).map(|c| c.iter().fold(0.0f32, |t, x| t.max(x[hand].abs()))).collect();
        (apart..ms.len()).filter(|&i| ms[i] > least && ms[i - apart..i].iter().all(|x| *x <= least)).collect()
    }

    const EACH: [On; KINDS] = [On::Asphalt, On::Cobbles, On::Wood, On::Metal, On::Grass, On::Earth, On::Sand, On::Gravel, On::Mud, On::Ice];

    /// As strong as footsteps, but continuous, and never a boom.
    #[test]
    fn grass_sand_and_gravel_are_felt_and_no_other_ground() {
        assert!((0..KINDS).all(|i| EACH[i] as usize == i) && GROUNDS.len() == NAMES.len());
        for on in EACH {
            for v in [2.0, 8.0, 20.0, 40.0] {
                let all = goes(on, v);
                if !matches!(on, On::Grass | On::Sand | On::Gravel) {
                    assert_eq!(top(&all), 0.0, "{on:?} at {v}");
                    continue;
                }
                let [is, most] = strong(&all);
                assert!(is < 23.0 && (12.0..27.0).contains(&most) && (!(5.0..30.0).contains(&v) || is > 8.0 && most > 17.5), "{on:?} at {v}: {is} {most}");
                let one: Vec<f32> = all[48_000..144_000].iter().map(|x| x[0]).collect();
                let [low, high] = parts(&one, [[5, 55], [320, 800]]);
                assert!(low < 0.24 && high < 0.06, "{on:?} at {v}: {low} under 55 Hz, {high} over 320");
            }
            assert_eq!(top(&goes(on, 0.0)), 0.0, "it stands");
        }
    }

    #[test]
    fn grains_follow_the_distance_at_irregular_intervals() {
        for on in [On::Gravel, On::Sand, On::Grass] {
            let n = [1.0, 3.0, 9.0, 27.0].map(|v| begins(&goes(on, v), 0, 0.004, 5).len());
            // Up to the maximum rate that a hand can distinguish.
            assert!(n[0] >= 8 && n[1] as f32 > 1.3 * n[0] as f32 && n[2] > n[1] && n[3] as f32 > 0.9 * n[2] as f32, "{on:?}: {n:?}");
        }
        let at = begins(&goes(On::Gravel, 6.0), 0, 0.004, 5);
        let gaps: Vec<f32> = at.windows(2).map(|w| (w[1] - w[0]) as f32).collect();
        let mean = gaps.iter().sum::<f32>() / gaps.len() as f32;
        let apart = (gaps.iter().map(|g| (g - mean).powi(2)).sum::<f32>() / gaps.len() as f32).sqrt() / mean;
        assert!(gaps.len() > 60 && apart > 0.4, "{} of them, {apart}", gaps.len());
    }

    #[test]
    fn in_slow_motion_each_stone_comes_for_itself() {
        let of = |slower: f32| begins(&drive(&mut Road { slower, ..Road::new(5) }, 25.0, 8.0, |_| None, |_| both(rolls(On::Gravel, 9.0))), 0, 0.012, 5).len();
        let [fast, slow] = [of(0.0), of(0.85)];
        assert!(slow > 10 && slow * 10 < fast * 6, "{fast} {slow}");
    }

    /// The game may run at only 22 to 28 FPS while driving, which must not be perceptible.
    /// A skid would mask the hits of a rim: it is mainly in the hand of the wheel with a tyre.
    #[test]
    fn a_rim_does_not_skid() {
        let of = |flat: [u32; 4]| slip(|_| Rolls { flat, ..drifts(On::Asphalt, 15.0, 30.0) });
        let ([tyre, _], [rim, other], none) = (of([0; 4]), of([0, 0, RIM, 0]), of([RIM, RIM, 0, 0]));
        assert!(rim < tyre - 5.0 && rim < other - 8.0 && other > 25.0 && none.iter().all(|db| *db < 0.0), "{tyre:?} {rim:?} {other:?} {none:?}");
    }

    #[test]
    fn it_is_the_same_however_fast_the_game_runs() {
        let pulls_away = |t: f32| both(rolls(On::Gravel, 3.0 * t));
        let of = |fps: f32| { let all = drive(&mut Road::new(9), fps, 10.0, |_| None, pulls_away); (rms(&all, 0), begins(&all, 0, 0.004, 5).len() as f32) };
        let (rms_at, many) = of(100.0);
        for fps in [22.0, 30.0, 60.0] {
            let (r, n) = of(fps);
            assert!((0.85..1.15).contains(&(r / rms_at)) && (0.85..1.15).contains(&(n / many)), "{fps}: {r} {n} beside {rms_at} {many}");
        }
        // Between two reports the value changes without a step.
        let mut g = Glide::default();
        let mut most = 0.0f32;
        for i in 0..3000 {
            if i % 30 == 0 { g.tells(0.2 * i as f32 * DT * 30.0) }
            let was = g.is;
            most = if i > 100 { most.max((g.step(DT) - was).abs()) } else { g.step(DT); 0.0 };
        }
        assert!(most < 1.6 * 6.0 * DT, "{most}");
    }

    #[test]
    fn each_hand_has_the_wheel_of_its_side() {
        // The left wheels are on the gravel beside the road.
        let mut now = both(rolls(On::Asphalt, 12.0));
        now.sides[0].on = On::Gravel as u32;
        let all = drive(&mut Road::new(3), 25.0, 6.0, |_| None, |_| now);
        assert!(rms(&all, 0) > 1.8 * rms(&all, 1), "{} {}", rms(&all, 0), rms(&all, 1));
        // Snow covers the ground: the more of it, the less is felt.
        let snow = |cover: f32| rms(&drive(&mut Road::new(3), 25.0, 6.0, |_| None, |_| both(Side { cover, ..rolls(On::Gravel, 12.0) })), 0);
        let [none, half, full] = [0.0, 0.5, 1.0].map(snow);
        assert!((0.4..0.6).contains(&(half / none)) && full == 0.0, "{none} {half} {full}");
    }

    #[test]
    fn a_motorcycle_has_one_wheel_for_both_hands() {
        let all = drive(&mut Road::new(3), 25.0, 6.0, |_| None, |_| Rolls { one: 1, ..both(rolls(On::Gravel, 12.0)) });
        assert!(all.iter().all(|x| x[0] == x[1]) && strong(&all)[0] > 12.0, "{:?}", strong(&all));
        // Its ABS has one pulse per cycle, in both hands.
        let all = drive(&mut Road::new(3), 25.0, 4.0, |t| (t > 0.5).then_some(13.0), |_| Rolls { one: 1, ..both(rolls(On::Asphalt, 20.0)) });
        let beats = begins(&all[48_000..], 0, 0.13, 18).len();
        assert!(all.iter().all(|x| x[0] == x[1]) && (38..=40).contains(&beats), "{beats}");
    }

    /// A vehicle that moves at `v` (m/s), at `angle` degrees to its own direction; positive: it slides to the right. The rear
    /// wheels exceed the limit of their grip from 12 degrees on.
    fn drifts(on: On, v: f32, angle: f32) -> Rolls {
        let (across, along) = angle.to_radians().sin_cos();
        Rolls { rear: Rear { goes: [v * across, v * along], slides: 0.4 + angle.abs() / 20.0, slip: (v * across).abs() }, ..both(rolls(on, (v * along).abs())) }
    }

    /// `seconds` of output at the actuators, 30 reports per second, with the configured strength of the skids only.
    fn skids_at(strong: f32, road: &mut Road, seconds: f32, pulses: Option<f32>, does: impl Fn(f32) -> Rolls) -> Vec<[f32; 2]> {
        skids_with(Strong { ground: 0.0, slides: strong, abs: strong, bumps: 0.0, ..ALL }, road, seconds, pulses, does)
    }

    fn skids_with(strong: Strong, road: &mut Road, seconds: f32, pulses: Option<f32>, does: impl Fn(f32) -> Rolls) -> Vec<[f32; 2]> {
        let mut all = vec![[0.0f32; 2]; (seconds * RATE) as usize];
        let mut next = 0.0;
        for (i, block) in all.chunks_mut(480).enumerate() {
            let t = i as f32 * 0.01;
            if t + 0.005 >= next {
                road.tells(&does(t));
                next += (1.0 + 0.25 * (37.0 * t).sin()) / 30.0;
            }
            road.turn(0.0, pulses, strong);
            road.add(block);
        }
        all.iter().map(|x| x.map(|x| x * LOUDER)).collect()
    }

    fn skids(road: &mut Road, seconds: f32, does: impl Fn(f32) -> Rolls) -> Vec<[f32; 2]> {
        skids_at(1.0, road, seconds, None, does)
    }

    /// Highest level in each hand, in dB above the perception threshold.
    fn most(of: &[[f32; 2]]) -> [f32; 2] {
        [0, 1].map(|hand| levels(&of.iter().map(|x| x[hand]).collect::<Vec<_>>(), 3).into_iter().fold(f32::MIN, f32::max))
    }

    /// The same for the first second of a skid: the mean of several of them.
    fn slip_at(strong: f32, does: impl Fn(f32) -> Rolls) -> [f32; 2] {
        let all = [1, 2, 3, 4, 5, 6, 7, 8].map(|seed| most(&skids_at(strong, &mut Road::new(seed), 1.0, None, &does)));
        [0, 1].map(|hand| all.iter().map(|x| x[hand]).sum::<f32>() / all.len() as f32)
    }

    fn slip(does: impl Fn(f32) -> Rolls) -> [f32; 2] {
        slip_at(1.0, does)
    }

    /// The first and the last time (s) at which this is so while the vehicle moves like this. `angle`: index into [`ANGLES`].
    fn while_it(is: impl Fn(&Road) -> bool, angle: usize, seconds: f32, pulses: Option<f32>, does: impl Fn(f32) -> Rolls) -> Option<[f32; 2]> {
        let (mut road, mut lasts) = (Road::new(3), None);
        for t in (0..(seconds * 100.0) as usize).map(|i| i as f32 * 0.01) {
            skids_with(Strong { ground: 0.0, bumps: 0.0, angle, ..ALL }, &mut road, 0.01, pulses, |_| does(t));
            if is(&road) {
                lasts = Some([lasts.map_or(t, |[first, _]: [f32; 2]| first), t]);
            }
        }
        lasts
    }

    /// For each hand, as [`strong`].
    fn judder(of: &[[f32; 2]]) -> [[f32; 2]; 2] {
        [0, 1].map(|hand| strong(&of.iter().map(|x| [x[hand]; 2]).collect::<Vec<_>>()))
    }

    /// A train of grains in one hand: their rate (per second), the variation of the intervals relative to their mean, and by how
    /// much the level falls between them (dB). A grain begins where the level rises above the middle of its range.
    fn train(of: &[[f32; 2]], hand: usize) -> [f32; 3] {
        let level = &levels(&of.iter().map(|x| x[hand]).collect::<Vec<_>>(), 12)[..of.len() / 48];
        let mut sorted = level.to_vec();
        sorted.sort_by(f32::total_cmp);
        let [low, high] = [sorted[level.len() / 10], sorted[9 * level.len() / 10]];
        let at: Vec<usize> = (1..level.len()).filter(|&i| level[i] >= high - 8.0 && level[i - 1] < high - 8.0).collect();
        let gaps: Vec<f32> = at.windows(2).map(|w| (w[1] - w[0]) as f32).collect();
        let mean = gaps.iter().sum::<f32>() / gaps.len() as f32;
        [1000.0 / mean, (gaps.iter().map(|g| (g - mean).powi(2)).sum::<f32>() / gaps.len() as f32).sqrt() / mean, high - low]
    }

    /// A drift is a short scrape as it begins, and silence after that: while it lasts, and as the tyres hold again.
    #[test]
    fn a_drift_is_felt_only_as_it_begins() {
        for (v, long) in [(8.0, 1.0), (20.0, 3.0), (35.0, 6.0)] {
            let mut road = Road::new(3);
            let all = skids(&mut road, long + 2.0, |t| if (0.5..0.5 + long).contains(&t) { drifts(On::Asphalt, v, 30.0) } else { both(rolls(On::Asphalt, v)) });
            // It is known after 0.15 s, and to be over after an interruption of 0.12 s.
            let of = |from: f32, to: f32| [0, 1].map(|hand| levels(&all.iter().map(|x| x[hand]).collect::<Vec<_>>(), 3)[(from * 1000.0) as usize..(to * 1000.0) as usize].iter().copied().fold(f32::MIN, f32::max));
            let (begins, lasts, ends, after) = (of(0.6, 1.0), of(1.15, 0.5 + long), of(0.5 + long + 0.05, 0.5 + long + 0.3), of(0.5 + long + 0.4, long + 1.9));
            println!("{v} m/s for {long} s: begins with {begins:.1?} dB, lasts with {lasts:.1?}, ends with {ends:.1?}, after it {after:.1?}");
            assert!((33.0..40.0).contains(&begins[1]) && lasts[1].max(lasts[0]) < 3.0 && ends[1].max(ends[0]) < 0.0 && after[1].max(after[0]) < 0.0, "{v}");
            // The scrape ends in the hand to whose side the vehicle slides.
            let first = begins_at(&all, 0.5);
            let [start, end] = [(first, first + 0.05), (first + 0.12, first + 0.25)].map(|(from, to)| of(from, to));
            assert!(start[0] > start[1] - 1.0 && end[1] > end[0] + 3.0, "{v}: {start:?} {end:?}");
            let over = all.iter().rposition(|x| x[0].abs().max(x[1].abs()) > 0.02).unwrap() as f32 / RATE;
            assert!(over < 1.1, "{over}");
        }
    }

    /// With the other setting it goes on until the tyres hold: weaker than the beginning, stronger with a wider angle, in separate scrapes, and on
    /// every kind of ground. Locked wheels are still only felt as they begin to skid.
    #[test]
    fn a_long_drift_is_felt_until_the_tyres_hold() {
        const LONG: Strong = Strong { ground: 0.0, bumps: 0.0, long: true, ..ALL };
        let goes = |on: On, v: f32, angle: f32, seconds: f32| {
            let all = skids_with(LONG, &mut Road::new(3), seconds + 2.0, None, |t| if (0.5..0.5 + seconds).contains(&t) { drifts(on, v, angle) } else { both(rolls(on, v)) });
            let hands = [0, 1].map(|hand| levels(&all.iter().map(|x| x[hand]).collect::<Vec<_>>(), 3));
            let loud: Vec<f32> = (0..hands[0].len()).map(|i| hands[0][i].max(hands[1][i])).collect();
            let most = |from: f32, to: f32| loud[(from * 1000.0) as usize..(to * 1000.0) as usize].iter().copied().fold(f32::MIN, f32::max);
            // The beginning; the highest level in each third of a second of the rest; the share of the time in which it is felt; and what is left after it.
            let each: Vec<f32> = (0..((seconds - 0.6) * 3.0) as usize).map(|i| most(1.05 + i as f32 / 3.0, 1.05 + (i + 1) as f32 / 3.0)).collect();
            let during = &loud[1050..((0.5 + seconds) * 1000.0) as usize];
            let felt = during.iter().filter(|db| **db > 20.0).count() as f32 / during.len() as f32;
            (most(0.6, 0.95), each, felt, most(0.5 + seconds + 0.3, seconds + 1.9))
        };
        let mean = |of: &[f32]| of.iter().sum::<f32>() / of.len() as f32;
        let mut before = 0.0;
        for (v, angle) in [(12.0, 17.0), (15.0, 30.0), (20.0, 55.0)] {
            let (begins, each, felt, after) = goes(On::Asphalt, v, angle, 4.0);
            println!("{v} m/s, {angle} degrees: begins with {begins:.1} dB, goes on with {each:.1?}, felt for {:.0}% of the time", 100.0 * felt);
            assert!(each.iter().all(|db| (24.0..37.0).contains(db)) && begins > mean(&each) + 1.5 && mean(&each) > before + 1.0 && (0.2..0.85).contains(&felt) && after < 0.0, "{v} {angle}: {begins} {each:?} {felt} {after}");
            before = mean(&each);
        }
        // It fades during a long one, and does not end.
        let (_, each, ..) = goes(On::Asphalt, 15.0, 35.0, 12.0);
        assert!((2.0..6.0).contains(&(mean(&each[..5]) - mean(&each[25..]))) && each[25..].iter().all(|db| *db > 20.0), "{each:.1?}");
        for on in LOOSE {
            let (_, each, _, after) = goes(on, 15.0, 35.0, 3.0);
            println!("{on:?}: goes on with {each:.1?}");
            assert!((26.0..31.0).contains(&mean(&each)) && after < 0.0, "{on:?}: {each:?} {after}");
        }
        let locked = Rolls { locked: [1; 2], rear: Rear { goes: [0.0, 14.0], slides: 1.35, slip: 14.0 }, ..both(Side { tread: 0.0, slip: 14.0, ..rolls(On::Asphalt, 14.0) }) };
        let all = skids_with(LONG, &mut Road::new(3), 3.0, None, |_| locked);
        assert!(top(&all[..48_000]) > 0.3 && top(&all[48_000..]) == 0.0);
    }

    /// Time of the first sample that is felt after this one (s).
    fn begins_at(all: &[[f32; 2]], after: f32) -> f32 {
        let from = (after * RATE) as usize;
        (from + all[from..].iter().position(|x| x[0].abs().max(x[1].abs()) > 0.03).unwrap()) as f32 / RATE
    }

    /// A drift that swings from side to side is one event, as the tyres have not held in between; and skids in a row get weaker.
    #[test]
    fn a_swinging_drift_is_one_event_and_a_row_of_skids_gets_weaker() {
        let swings = |t: f32| if t < 0.5 { both(rolls(On::Asphalt, 15.0)) } else { drifts(On::Asphalt, 15.0, if (t - 0.5) % 2.0 < 1.0 { 30.0 } else { -30.0 }) };
        let count = |all: &[[f32; 2]]| {
            let ms: Vec<f32> = all.chunks(48).map(|c| c.iter().flatten().fold(0.0f32, |t, x| t.max(x.abs()))).collect();
            (300..ms.len()).filter(|&i| ms[i] > 0.05 && ms[i - 300..i].iter().all(|x| *x <= 0.05)).count()
        };
        let all = skids(&mut Road::new(3), 4.4, swings);
        assert_eq!(count(&all), 1);
        let mut road = Road::new(3);
        road.habit.turn(true);
        let row = skids(&mut road, 13.5, |t| if t % 1.5 > 1.1 { drifts(On::Asphalt, 15.0, 30.0) } else { both(rolls(On::Asphalt, 15.0)) });
        let each: Vec<f32> = (0..8).map(|n| top(&row[(RATE * (1.1 + 1.5 * n as f32)) as usize..(RATE * (2.55 + 1.5 * n as f32)) as usize])).collect();
        assert!(each[2] > 0.6 * each[0] && (0.4..0.65).contains(&(each[7] / each[0])) && each.windows(2).skip(2).all(|w| w[1] < 1.1 * w[0]), "{each:.2?}");
    }

    /// On snow a drift and locked wheels are felt, but more softly than on a road.
    #[test]
    fn on_snow_only_a_real_slide_is_felt() {
        let covered = |cover: f32, mut now: Rolls| { now.sides.iter_mut().for_each(|side| side.cover = cover); now };
        let spins = Rolls { spins: [9.0, 1.5], rear: Rear { goes: [0.0, 9.0], slides: 1.5, slip: 9.0 }, ..both(rolls(On::Asphalt, 9.0)) };
        let locked = Rolls { locked: [1; 2], rear: Rear { goes: [0.0, 14.0], ..Rear::default() }, ..both(Side { slides: 1.0, ..rolls(On::Asphalt, 14.0) }) };
        for (name, now) in [("a drift", drifts(On::Asphalt, 15.0, 35.0)), ("locked wheels", locked)] {
            let [bare, snow] = [0.0, 1.0].map(|cover| slip(|_| covered(cover, now))[1]);
            assert!(snow > 22.0 && (1.0..5.5).contains(&(bare - snow)), "{name}: {bare} {snow}");
        }
        for cover in [0.0, 0.2, 1.0] {
            assert_eq!(top(&skids(&mut Road::new(3), 3.0, |_| covered(cover, spins))), 0.0, "spinning wheels, {cover}");
        }
    }

    /// The angle from which on a vehicle slides sideways, and how the level grows with the speed at which the tyres slide.
    #[test]
    fn a_drift_is_felt_from_an_angle_on_and_grows_with_its_speed() {
        let of = |v: f32, angle: f32| slip(|_| drifts(On::Asphalt, v, angle));
        let near = [(6.0, 16.0), (15.0, 20.0), (15.0, 35.0), (20.0, 60.0)].map(|(v, angle)| of(v, angle)[1]);
        println!("{near:.1?} dB");
        assert!(near.windows(2).all(|w| w[1] > w[0] + 0.3) && near[0] > 32.0 && near[3] < 40.0, "{near:?}");
        // It ends in the hand to whose side the vehicle slides.
        let [left, right] = [35.0, -35.0].map(|angle| { let all = skids(&mut Road::new(3), 1.0, |_| drifts(On::Asphalt, 15.0, angle)); let from = begins_at(&all, 0.0) + 0.12; most(&all[(from * RATE) as usize..]) });
        assert!(left[1] > left[0] + 3.0 && right[0] > right[1] + 3.0, "{left:?} {right:?}");
        // The slip of a curve; too slow; reversing; and an angle at which the wheels hold.
        for now in [drifts(On::Asphalt, 25.0, 13.0), drifts(On::Asphalt, 3.8, 40.0), drifts(On::Asphalt, 9.0, 165.0), drifts(On::Asphalt, 9.0, -150.0)] {
            assert_eq!(top(&skids(&mut Road::new(3), 3.0, |_| now)), 0.0, "{:?}", now.rear);
        }
        let holds = Rolls { rear: Rear { slides: 0.95, ..drifts(On::Asphalt, 12.0, 20.0).rear }, ..drifts(On::Asphalt, 12.0, 20.0) };
        assert_eq!(top(&skids(&mut Road::new(3), 3.0, |_| holds)), 0.0);
    }

    /// The angle from which on a skid is felt is configurable.
    #[test]
    fn the_angle_of_a_drift_is_configurable() {
        let of = |angle: usize, degrees: f32| {
            let of = Strong { ground: 0.0, bumps: 0.0, angle, ..ALL };
            top(&skids_with(of, &mut Road::new(3), 2.0, None, |_| Rolls { rear: Rear { slides: 1.3, ..drifts(On::Asphalt, 15.0, degrees).rear }, ..drifts(On::Asphalt, 15.0, degrees) }))
        };
        let names: Vec<String> = ANGLES.iter().map(|angle| format!("{angle:.0} degrees")).collect();
        assert_eq!(crate::settings::CHOICES[crate::settings::HAPTICS_DRIFT].choices, names);
        for (angle, from) in ANGLES.into_iter().enumerate() {
            let [below, above] = [of(angle, from - 0.7), of(angle, from + 0.7)];
            assert!(below == 0.0 && above > 0.1, "{from}: {below:?} {above:?}");
        }
    }

    /// A fast curve in which the rear tyres hold is not a drift from 8 degrees on; the two smallest angles include it. With
    /// less grip than that it is one, until the angle falls below two thirds.
    #[test]
    fn a_curve_in_which_the_tyres_hold_is_felt_with_the_smallest_angles_only() {
        let goes = |angle: usize, degrees: f32, slides: f32, then: f32| {
            let now = |t: f32| { let now = drifts(On::Asphalt, 30.0, if t < 2.0 { degrees } else { then }); Rolls { rear: Rear { slides, ..now.rear }, ..now } };
            while_it(|road| road.skid.on, angle, 4.0, None, now).map_or([false; 2], |[_, last]| [true, last > 3.0])
        };
        let felt: Vec<bool> = (0..ANGLES.len()).map(|angle| goes(angle, 13.0, 0.75, 13.0)[0]).collect();
        assert_eq!(felt, [true, true, false, false, false, false, false, false, false]);
        assert_eq!((goes(2, 9.0, 0.9, 5.6), goes(2, 9.0, 0.9, 5.0), goes(2, 7.8, 2.0, 7.8)), ([true, true], [true, false], [false; 2]));
    }

    /// It begins after a moment, goes on until the vehicle is nearly straight again, and also when it has turned around.
    #[test]
    fn a_skid_needs_a_moment_and_has_a_hysteresis() {
        let begins = |does: &dyn Fn(f32) -> Rolls| while_it(|road| road.skid.on, ALL.angle, 3.0, None, does);
        let from = |t: f32, to: f32, angle: f32| move |now: f32| if (t..to).contains(&now) { drifts(On::Asphalt, 14.0, angle) } else { drifts(On::Asphalt, 14.0, 2.0) };
        assert_eq!(begins(&from(1.0, 1.12, 30.0)), None, "a kerb or a bump");
        let [starts, ends] = begins(&from(1.0, 2.0, 30.0)).unwrap();
        assert!((1.13..1.35).contains(&starts) && (2.0..2.35).contains(&ends), "{starts} {ends}");
        // 12 degrees are not enough for a beginning, but it goes on with them.
        assert_eq!(begins(&from(1.0, 2.0, 12.5)), None);
        let [_, ends] = begins(&|t| if t < 1.0 { drifts(On::Asphalt, 14.0, 30.0) } else { drifts(On::Asphalt, 14.0, if t < 2.0 { 12.5 } else { 5.0 }) }).unwrap();
        assert!((2.0..2.35).contains(&ends), "{ends}");
        // It turns around once within two seconds, and then rolls backwards.
        let [starts, ends] = begins(&|t| drifts(On::Asphalt, 14.0, (90.0 * t).min(180.0))).unwrap();
        assert!((0.25..0.45).contains(&starts) && (1.8..2.2).contains(&ends), "{starts} {ends}");
        // In the air there is nothing.
        let [_, ends] = begins(&|t| Rolls { flies: u32::from(t > 1.0), ..drifts(On::Asphalt, 14.0, 30.0) }).unwrap();
        assert!(ends < 1.3, "{ends}");
    }

    #[test]
    fn snow_and_ice_are_softer_and_unpaved_ground_yields_to_locked_wheels() {
        let of = |on: On, cover: f32, press: f32| {
            let mut now = drifts(on, 15.0, 35.0);
            now.sides.iter_mut().for_each(|side| (side.cover, side.press) = (cover, press));
            slip(|_| now)[1]
        };
        let [tarmac, trodden, fresh, ice] = [of(On::Asphalt, 0.0, 0.0), of(On::Asphalt, 1.0, 0.0), of(On::Asphalt, 1.0, 1.0), of(On::Ice, 0.0, 0.0)];
        println!("tarmac {tarmac:.1} dB, compacted snow {trodden:.1}, fresh snow {fresh:.1}, ice {ice:.1}");
        assert!((0.8..4.0).contains(&(tarmac - trodden)) && (1.5..5.5).contains(&(tarmac - fresh)) && (3.0..7.0).contains(&(tarmac - ice)));
        // Snow is the same above unpaved ground; and wheels that a brake locks or that spin are not felt on that ground.
        assert!((of(On::Grass, 1.0, 1.0) - fresh).abs() < 0.8);
        for on in LOOSE {
            let along = rolls(on, 12.0);
            let locks = Rolls { locked: [1; 2], rear: Rear { goes: [0.0, 12.0], slides: 1.35, slip: 12.0 }, ..both(Side { tread: 0.0, slip: 12.0, ..along }) };
            let spins = Rolls { rear: Rear { goes: [0.0, 0.2], slides: 5.9, slip: 14.0 }, ..both(Side { slides: 1.0, slip: 14.0, ..rolls(on, 0.2) }) };
            assert!([locks, spins].iter().all(|now| top(&skids(&mut Road::new(3), 3.0, |_| *now)) == 0.0), "{on:?}");
        }
    }

    /// A slide on grass, earth, sand, gravel and mud has softer contacts than on a road, and is not stronger.
    #[test]
    fn a_drift_on_unpaved_ground_is_softer() {
        let of = |on: On| (slip(|_| drifts(on, 15.0, 35.0))[1], top(&skids(&mut Road::new(3), 1.0, |_| drifts(on, 15.0, 35.0))));
        let (road, high) = of(On::Asphalt);
        for on in LOOSE {
            let (own, peak) = of(on);
            println!("{on:?}: {own:.1} dB (road {road:.1}), peak {:.2} of that on a road", peak / high);
            assert!((-3.0..0.5).contains(&(own - road)) && (0.4..0.8).contains(&(peak / high)), "{on:?}: {own} {road}, {peak} {high}");
        }
        // With the wheels of one side on a road it is as strong as on that.
        let [left, right] = slip(|_| { let mut now = drifts(On::Asphalt, 15.0, 35.0); now.sides[1].on = On::Grass as u32; now });
        assert!((left.max(right) - road).abs() < 1.5, "{left:?} {right:?} {road}");
        // Plain driving is not a slide.
        assert!(LOOSE.iter().all(|&on| top(&skids(&mut Road::new(3), 3.0, |_| both(rolls(on, 25.0)))) == 0.0));
    }

    /// Straight on: wheels that a brake locks, in both hands or on their side. Not while the ABS pulses; nor wheels that spin on the
    /// spot.
    #[test]
    fn locked_wheels_skid_too() {
        let locks = |v: f32, locked: [u32; 2]| Rolls { locked, ..both(Side { tread: 0.0, slip: v, ..rolls(On::Asphalt, v) }) };
        let locks = |v: f32, locked: [u32; 2]| Rolls { rear: Rear { goes: [0.0, v], slides: 1.35, slip: v }, ..locks(v, locked) };
        let [slow, fast] = [6.0, 25.0].map(|v| slip(|_| locks(v, [1; 2])));
        println!("locked at 6 m/s: {slow:.1?} dB, at 25 m/s: {fast:.1?}");
        assert!([slow, fast].iter().all(|x| x[0] == x[1] && (33.0..40.0).contains(&x[0])) && fast[0] > slow[0] + 1.0, "{slow:?} {fast:?}");
        let [left, right] = slip(|_| locks(25.0, [0, 1]));
        assert!(right > left + 8.0, "{left:?} {right:?}");
        assert_eq!(top(&skids(&mut Road::new(3), 3.0, |_| locks(3.8, [1; 2]))), 0.0, "nearly at a standstill");
        assert_eq!(while_it(|road| road.skid.on, ALL.angle, 3.0, Some(12.0), |_| locks(25.0, [1; 2])), None);
        // Wheels that spin at `slip` m/s while the vehicle has this speed.
        let spins = |v: f32, slip: f32| Rolls { rear: Rear { goes: [0.0, v], slides: 5.9, slip }, ..both(Side { slides: 1.0, slip, ..rolls(On::Asphalt, v) }) };
        assert_eq!(top(&skids(&mut Road::new(3), 3.0, |_| spins(0.2, 14.0))), 0.0);
    }

    /// A vehicle that sets off at full throttle, its wheels being faster than itself by these values: time (s), speed of the
    /// vehicle, difference of the tread (m/s), and sliding relative to the limit of the grip.
    const LAUNCH: [[f32; 4]; 14] = [
        [0.0, 0.0, 0.0, 0.1], [0.07, 0.1, 14.8, 5.9], [0.22, 0.7, 18.0, 5.9], [0.36, 1.7, 15.8, 5.9], [0.51, 2.8, 12.4, 3.2], [0.65, 4.0, 9.8, 2.1], [0.79, 5.3, 7.6, 1.6],
        [0.94, 6.6, 5.7, 1.3], [1.09, 7.9, 4.5, 1.27], [1.24, 9.1, 4.8, 1.2], [1.40, 10.3, 4.7, 1.07], [1.48, 11.0, 3.3, 0.96], [1.55, 11.6, 2.1, 0.59], [1.8, 13.3, 1.9, 0.46],
    ];
    fn launch(on: On, t: f32) -> Rolls {
        let i = LAUNCH.iter().rposition(|x| x[0] <= t).unwrap_or(0).min(LAUNCH.len() - 2);
        let x = part((t - LAUNCH[i][0]) / (LAUNCH[i + 1][0] - LAUNCH[i][0]));
        let [v, faster, gives] = [1, 2, 3].map(|k| mix([LAUNCH[i][k], LAUNCH[i + 1][k]], x));
        Rolls { spins: [faster, gives], rear: Rear { goes: [0.0, v], slides: gives, slip: faster }, ..both(rolls(on, v)) }
    }

    /// It is told in snow only, from the beginning until the tyres grip, and never felt.
    #[test]
    fn setting_off_with_spinning_wheels_is_reported_in_snow_until_they_grip() {
        let of = |cover: f32, pulses: Option<f32>, does: &dyn Fn(f32) -> Rolls| while_it(Road::burns, ALL.angle, 3.0, pulses, |t| { let mut now = does(t); now.sides.iter_mut().for_each(|side| side.cover = cover); now });
        let [from, to] = of(1.0, None, &|t| launch(On::Asphalt, t)).unwrap();
        assert!((0.08..0.21).contains(&from) && (1.45..1.85).contains(&to), "{from} {to}");
        assert_eq!([0.0, 0.2].map(|cover| of(cover, None, &|t| launch(On::Asphalt, t))), [None; 2]);
        assert_eq!(top(&skids(&mut Road::new(3), 3.0, |t| launch(On::Asphalt, t))), 0.0);
        // The grip of a normal start and after a change of gear; a moment; and while the ABS pulses.
        let faster = |v: f32, faster: f32, gives: f32| Rolls { spins: [faster, gives], rear: Rear { goes: [0.0, v], slides: gives, slip: faster }, ..both(rolls(On::Asphalt, v)) };
        let moment = |t: f32| if t % 0.6 < 0.18 { faster(9.0, 5.0, 1.4) } else { faster(9.0, 2.4, 0.6) };
        assert_eq!([of(1.0, None, &|t| faster(5.0 * t, 3.4, 0.8)), of(1.0, None, &moment), of(1.0, None, &|_| faster(24.5, 9.0, 1.5)), of(1.0, Some(12.0), &|_| faster(9.0, 9.0, 1.5))], [None; 4]);
        // Front wheels that spin at a higher speed.
        assert!(of(1.0, None, &|_| faster(16.0, 9.0, 1.2)).is_some_and(|[from, to]| from < 0.4 && to > 2.9));
        // A vehicle that does not set off: a burnout.
        let stays = Rolls { spins: [14.0, 5.9], rear: Rear { goes: [0.0, 0.2], slides: 5.9, slip: 14.0 }, ..both(Side { slides: 1.0, slip: 14.0, ..rolls(On::Asphalt, 0.2) }) };
        let [from, to] = of(1.0, None, &|_| stays).unwrap();
        assert!(from < 0.2 && (0.5..0.8).contains(&to), "{from} {to}");
    }

    /// The sum of a burnout and of this engine, and the engine's part (left hand), at the actuators, from two seconds after it began on.
    pub(crate) fn burnout(revving: &mut super::super::revving::Revving, engine: Runs) -> (Vec<[f32; 2]>, Vec<f32>) {
        let (mut road, mut all, mut alone) = (Road::new(3), vec![], vec![]);
        let now = Rolls { rear: Rear { goes: [0.0, 0.2], slides: 5.9, slip: 14.0 }, runs: engine, ..both(Side { slides: 1.0, slip: 14.0, ..rolls(On::Asphalt, 0.2) }) };
        for i in 0..600 {
            if i % 3 == 0 {
                road.tells(&now);
                revving.tells(now.runs, 0.2);
            }
            road.turn(0.0, None, ALL);
            revving.turn(1.0, road.burns(), 1.0, 1.1);
            let mut block = [[0.0f32; 2]; 480];
            revving.add(&mut block);
            alone.extend(block.iter().map(|x| x[0] * LOUDER));
            road.add(&mut block);
            all.extend(block.iter().map(|x| x.map(|x| x * LOUDER)));
        }
        (all.split_off(96_000), alone.split_off(96_000))
    }

    /// A wheel that is blocked by damage may remain so for minutes: it is felt as it begins to be dragged along, and then no more.
    #[test]
    fn a_wheel_that_is_dragged_along_is_felt_as_it_begins() {
        let drags = |v: f32| Rolls { stuck: [1, 0], rear: drifts(On::Asphalt, v, 0.0).rear, ..both(Side { tread: 0.0, slides: 0.75, slip: v, ..rolls(On::Asphalt, v) }) };
        let all = skids(&mut Road::new(3), 26.0, |t| if (12.0..20.0).contains(&t) { both(rolls(On::Asphalt, 12.0)) } else { drags(12.0) });
        // Without the blow of the wheel as it jams.
        let of = |from: f32, to: f32| most(&all[(from * RATE) as usize..(to * RATE) as usize]);
        let [first, later, again] = [of(0.29, 0.8), of(1.0, 12.0), of(20.29, 20.8)];
        assert!([first, again].iter().all(|x| x[0] > 27.0 && x[0] > x[1] + 8.0) && later.iter().all(|db| *db < 0.0), "{first:?} {later:?} {again:?}");
        // One that jams for a quarter of a second at a time is felt by these blows only.
        let mut road = Road::new(3);
        skids(&mut road, 6.0, |t| if t % 1.0 < 0.25 { drags(12.0) } else { both(rolls(On::Asphalt, 12.0)) });
        assert!(road.told.jams >= 5 && road.told.slid == [0.0; CAUSES.len()], "{:?}", road.told.slid);
    }

    #[test]
    fn the_strength_of_the_skids_is_that_of_the_option() {
        let of = |strong: f32| slip_at(strong, |_| drifts(On::Asphalt, 15.0, 35.0))[1];
        let [whole, half] = [1.0, 0.5].map(of);
        println!("option at 100%: {whole:.1} dB, at 50%: {half:.1} dB");
        assert!((5.0..7.0).contains(&(whole - half)) && top(&skids_at(0.0, &mut Road::new(3), 1.0, None, |_| drifts(On::Asphalt, 15.0, 35.0))) == 0.0);
    }

    /// A stationary car whose front wheels are turned at this speed (rad/s, positive: to the right).
    fn turns(on: On, fast: f32) -> Rolls {
        Rolls { steers: fast, ..both(rolls(on, 0.0)) }
    }

    /// `seconds` of output with the option for the suspension at this strength, and those for the ground and for sliding off.
    fn rubs(strong: f32, seconds: f32, does: impl Fn(f32) -> Rolls) -> Vec<[f32; 2]> {
        skids_with(Strong { ground: 0.0, slides: 0.0, abs: 0.0, bumps: strong, ..ALL }, &mut Road::new(3), seconds, None, does)
    }

    /// The faster the wheels are turned, the denser the grains; the hand on the side to which they turn feels more of it.
    #[test]
    fn tyres_that_are_turned_at_a_standstill_rub() {
        for (fast, [from, to]) in [(0.25, [8.0, 11.0]), (0.8, [12.0, 16.0]), (1.6, [17.5, 21.0]), (4.0, [17.5, 21.0])] {
            let mut road = Road::new(3);
            let all = &skids_with(Strong { ground: 0.0, slides: 0.0, abs: 0.0, ..ALL }, &mut road, 12.0, None, |_| turns(On::Asphalt, fast))[24_000..];
            let ([left, right], [_, varies, falls]) = (judder(all), train(all, 1));
            let rate = road.told.rubbed.1 as f32 / road.told.rubbed.0;
            let low = energy(&all.iter().map(|x| x[1]).collect::<Vec<_>>(), 40, 85);
            println!("{fast} rad/s: {:.1} dB, 90% {:.1}, the other hand {:.1}; {rate:.1} grains per second, +-{:.0}%, {falls:.1} dB between them; {low:.2} from 40 to 85 Hz", right[0], right[1], left[0], 100.0 * varies);
            assert!((20.0..23.3).contains(&right[0]) && right[1] < 25.0 && (1.2..3.8).contains(&(right[0] - left[0])), "{fast}: {left:?} {right:?}");
            assert!((from..to).contains(&rate) && varies > 0.2 && falls > 10.0 && low > 0.6, "{fast}: {rate} {varies} {falls} {low}");
            let [left, right] = judder(&rubs(1.0, 12.0, |_| turns(On::Asphalt, -fast))[24_000..]);
            assert!((1.2..3.8).contains(&(left[0] - right[0])), "{fast} to the left: {left:?} {right:?}");
        }
        assert_eq!(top(&rubs(1.0, 3.0, |_| turns(On::Asphalt, 0.1))), 0.0);
        let [whole, half] = [1.0, 0.5].map(|strong| judder(&rubs(strong, 8.0, |_| turns(On::Asphalt, 1.6)))[1][0]);
        assert!((5.0..7.0).contains(&(whole - half)) && top(&rubs(0.0, 3.0, |_| turns(On::Asphalt, 1.6))) == 0.0, "{whole} {half}");
    }

    /// A motorcycle has the level of a car, in both hands alike; a bicycle is lighter and has a higher pitch.
    #[test]
    fn the_front_tyre_of_a_bike_rubs_in_both_hands() {
        let of = |one: u32| {
            let all = &rubs(1.0, 12.0, |_| Rolls { one, ..turns(On::Asphalt, 1.0) })[24_000..];
            let own: Vec<f32> = all.iter().map(|x| x[0]).collect();
            (judder(all), energy(&own, 70, 110) / energy(&own, 40, 70))
        };
        let [(car, low), (motorcycle, same), (bicycle, high)] = [0, 1, BICYCLE].map(of);
        for of in [motorcycle, bicycle] {
            assert!((of[0][0] - of[1][0]).abs() < 0.2, "{of:?}");
        }
        assert!((motorcycle[1][0] - car[1][0]).abs() < 0.8 && (0.8..3.6).contains(&(motorcycle[1][0] - bicycle[1][0])), "{car:?} {motorcycle:?} {bicycle:?}");
        assert!(high > 1.5 * same.max(low), "{low} {same} {high}");
        // The ground counts for it as well.
        let meadow = &rubs(1.0, 12.0, |_| Rolls { one: 1, ..turns(On::Grass, 1.0) })[24_000..];
        assert!(judder(meadow)[0][0] < motorcycle[0][0] - 4.0);
    }

    /// As the wheels stop, no further grain comes, whether the stick is let go or they are at their end stop.
    #[test]
    fn it_is_silent_as_the_wheels_stop() {
        let all = rubs(1.0, 3.0, |t| turns(On::Asphalt, if (0.5..1.1).contains(&t) { 2.0 } else if (1.8..2.2).contains(&t) { -0.9 } else { 0.0 }));
        let felt = |from: f32, to: f32| all[(from * RATE) as usize..(to * RATE) as usize].iter().any(|x| *x != [0.0; 2]);
        // The latest report is up to 42 ms old, and the last grain lasts for 50 ms.
        assert!(!felt(0.0, 0.5) && felt(0.5, 0.62) && felt(0.98, 1.1) && !felt(1.2, 1.8) && felt(1.8, 2.05) && !felt(2.3, 3.0));
    }

    /// The ground decides what the turned tyres are like: a road holds them, everything else is weaker, and ice has nothing. A
    /// wheel in the air or without its tyre does not rub either.
    #[test]
    fn the_ground_decides_what_turned_tyres_are_like() {
        let of = |does: &dyn Fn(Rolls) -> Rolls| judder(&rubs(1.0, 6.0, |_| does(turns(On::Asphalt, 1.6)))[24_000..]).map(|hand| hand[0]);
        let on = |on: On| of(&|now| Rolls { sides: now.sides.map(|side| Side { on: on as u32, ..side }), ..now })[1];
        let snow = |cover: f32| of(&|now| Rolls { sides: now.sides.map(|side| Side { cover, ..side }), ..now })[1];
        let tarmac = on(On::Asphalt);
        for felt in [On::Cobbles, On::Wood, On::Metal].map(on) {
            assert!((-2.5..0.5).contains(&(felt - tarmac)), "{tarmac} {felt}");
        }
        let [gravel, earth, sand, mud, grass, ice] = [On::Gravel, On::Earth, On::Sand, On::Mud, On::Grass, On::Ice].map(on);
        println!("road {tarmac:.1}, gravel {gravel:.1}, earth {earth:.1}, sand {sand:.1}, mud {mud:.1}, grass {grass:.1}, snow {:.1}", snow(0.6));
        assert!((17.0..23.0).contains(&gravel) && [earth, sand, mud].iter().all(|felt| (13.0..19.0).contains(felt)) && (9.0..15.0).contains(&grass) && ice < 0.0);
        assert!((-1.5..0.0).contains(&(snow(0.2) - tarmac)) && [0.6, 1.0].map(snow).iter().all(|felt| (14.0..20.0).contains(felt)));
        // One front wheel that does not hold: the other hand has the effect alone.
        let each: [&dyn Fn(Rolls) -> Rolls; 3] = [
            &|mut now| { now.sides[1].on = On::Ice as u32; now }, &|mut now| { now.sides[1].touches = 0; now }, &|mut now| { now.flat[1] = RIM; now },
        ];
        for does in each {
            let [left, right] = of(does);
            assert!((18.0..23.0).contains(&left) && right < left - 8.0, "{left} {right}");
        }
        assert!(of(&|now| Rolls { sides: now.sides.map(|side| Side { touches: 0, ..side }), flies: 1, ..now }).iter().all(|felt| *felt < 0.0));
    }

    /// A strike of the underside is one short knock in both hands, and none beside a knock of a wheel that is as hard.
    #[test]
    fn the_underside_knocks_once() {
        use super::super::felt;
        let goes = |hard: f32, seed: u64| {
            let mut road = Road::new(seed);
            let mut all = vec![[0.0f32; 2]; 48_000];
            for (i, block) in all.chunks_mut(480).enumerate() {
                road.tells(&both(rolls(On::Asphalt, 30.0)));
                road.turn(0.0, None, Strong { ground: 0.0, ..ALL });
                if i == 50 || i == 54 { road.bottoms(hard) }
                road.add(block);
            }
            (all.iter().map(|x| x.map(|x| x * LOUDER)).collect::<Vec<_>>(), road.told.knocks)
        };
        for (hard, range) in [(0.0, 30.0..34.0), (0.5, 32.0..36.0), (1.0, 34.0..38.0)] {
            let mut sum = 0.0;
            for seed in 1..20 {
                let (all, many) = goes(hard, seed);
                let after = &all[24_000..];
                let ends = after.iter().rposition(|x| x[0].abs() > 0.02).unwrap() as f32 / 48.0;
                assert!(many == 1 && ends < 150.0, "{many} {ends} ms");
                sum += felt::over(&after.iter().map(|x| x[0]).collect::<Vec<_>>()) / 19.0;
            }
            println!("the underside at {hard}: {sum:.1} dB");
            assert!(range.contains(&sum), "{hard}: {sum}");
        }
    }

    /// In front of a wheel that a brake holds, sand piles up.
    #[test]
    fn a_braked_wheel_ploughs_through_sand() {
        let of = |tread: f32| drive(&mut Road::new(3), 25.0, 4.0, |_| None, |_| both(Side { tread, ..rolls(On::Sand, 18.0) }));
        let low = |of: &[[f32; 2]]| energy(&of[48_000..144_000].iter().map(|x| x[0]).collect::<Vec<_>>(), 60, 115);
        let [rolls, brakes] = [of(18.0), of(6.0)].map(|all| low(&all));
        assert!(brakes > 1.3 * rolls, "{brakes} {rolls}");
    }

    #[test]
    fn a_wheel_that_jams_is_one_hit_in_both_hands() {
        // The left wheel jams every 2 s for one second; at 12 m/s, without the sliding that follows.
        let mut road = Road::new(7);
        let all = runs(&mut road, 12.0, &[], |t, now| now.stuck = [u32::from(t % 2.0 >= 0.4 && t % 2.0 < 1.4), 0]);
        assert_eq!(road.told.jams, 6);
        let each: Vec<[f32; 2]> = (0..6).map(|n| within(&all, 398 + 2000 * n, 30)).collect();
        assert!((32.0..37.0).contains(&each[0][0]) && (4.5..7.5).contains(&(each[0][0] - each[0][1])), "{each:?}");
        assert!((4.0..8.0).contains(&(each[0][0] - each[5][0])) && each[5][0] > 26.0, "{each:?}");
        // Both at once are felt equally in both hands. A wheel that jams again within a second has no second hit.
        let mut road = Road::new(7);
        let all = runs(&mut road, 1.4, &[], |t, now| now.stuck = [u32::from((0.4..0.6).contains(&t) || t > 0.8); 2]);
        assert!(all.iter().all(|x| x[0] == x[1]) && road.told.jams == 1);
    }

    #[test]
    fn a_bump_is_one_knock_on_its_side() {
        let knock = |n: u32, wheel: usize, hard: f32| { let mut now = both(rolls(On::Asphalt, 12.0)); now.knocks[wheel] = n; now.hard[wheel] = hard; now };
        let mut road = Road::new(7);
        // The right front wheel at 1 s; the title's sound for it is only counted.
        let mut all = vec![[0.0f32; 2]; 96_000];
        for (i, block) in all.chunks_mut(480).enumerate() {
            if i % 4 == 0 { road.tells(&knock(u32::from(i >= 100), 1, 0.6)) }
            if i == 102 { road.hears() }
            road.turn(0.0, None, ALL);
            road.add(block);
        }
        let of = |from: usize, to: usize, hand: usize| all[from * 48..to * 48].iter().fold(0.0f32, |t, x| t.max(x[hand].abs())) * LOUDER;
        assert!(of(1000, 1015, 1) > 0.2 && of(1000, 1015, 1) > 2.5 * of(1000, 1015, 0) && of(1045, 1078, 1) < 0.06 && road.told.knocks == 1, "{}", of(1000, 1015, 1));
        assert!(of(1078, 1400, 1) < 0.02, "nothing follows it: {}", of(1078, 1400, 1));
        // The rear wheel 0.2 s later is a separate, weaker knock; a second report of the same wheel after 40 ms belongs
        // to the first.
        let mut road = Road::new(7);
        let mut tops = vec![];
        for i in 0..100 {
            let mut now = knock(u32::from(i >= 20) + u32::from(i >= 24), 0, 0.5);
            (now.knocks[2], now.hard[2]) = (u32::from(i >= 40), 0.5);
            if i % 4 == 0 { road.tells(&now) }
            road.turn(0.0, None, ALL);
            let mut block = [[0.0; 2]; 480];
            road.add(&mut block);
            tops.push(top(&block) * LOUDER);
        }
        assert!(road.told.knocks == 2 && tops[20] > 0.2 && tops[24] < 0.06 && (0.1..0.9 * tops[20]).contains(&tops[40]), "{} {} {}", tops[20], tops[24], tops[40]);
        // The counters of the first report do not count as knocks.
        let mut road = Road::new(7);
        road.tells(&knock(40, 0, 0.9));
        assert_eq!(road.told.knocks, 0);
    }

    /// A road on which small knocks get weaker in a row.
    fn with_habit(seed: u64) -> Road {
        let mut road = Road::new(seed);
        road.habit.turn(true);
        road
    }

    /// `many` bumps from 0.2 s on, one every `apart` game frames: force of the first and of the last ones (m/s²).
    fn bumps(road: &mut Road, hard: f32, many: u32, apart: u32) -> [f32; 2] {
        let all = drive(road, 25.0, 0.6 + 0.04 * (many * apart) as f32, |_| None, |t| {
            let n = ((t * 25.0 + 0.5) as u32).saturating_sub(4).div_ceil(apart).min(many);
            Rolls { knocks: [n, 0, 0, 0], hard: [hard; 4], ..both(rolls(On::Ice, 0.0)) }
        });
        [force(&all[..all.len().min(19_200)], 0), force(&all[all.len().saturating_sub(43_200)..], 0)]
    }

    #[test]
    fn the_harder_a_bump_the_heavier_and_only_light_ones_get_weaker_in_a_row() {
        let [soft, light, hard, hardest] = [0.05, 0.25, 0.6, 1.0].map(|hard| bumps(&mut Road::new(7), hard, 1, 1)[0]);
        // For comparison, the title's own springs reach 0.3 m/s², and the lightest contact in a crash 0.6.
        assert!((0.08..0.25).contains(&soft) && light > 1.2 * soft && hard > 1.8 * light && hardest > 1.3 * hard && hardest < 2.6, "{soft} {light} {hard} {hardest}");
        let row = |road: &mut Road, hard: f32| { let [first, later] = bumps(road, hard, 24, 5); later / first };
        let [hard, light] = [0.6, 0.3].map(|hard| row(&mut with_habit(7), hard));
        assert!(hard > 0.75 && light < 0.32 && row(&mut Road::new(7), 0.3) > 0.75, "{hard} {light}");
    }

    /// `seconds` at 12 m/s on a street, with the ground effect off. `does`: what the wheels run over at a time (s);
    /// `teeth`: times of the title's sounds for the ridges of a rumble strip (s).
    fn runs(road: &mut Road, seconds: f32, teeth: &[f32], does: impl Fn(f32, &mut Rolls)) -> Vec<[f32; 2]> {
        let mut all = vec![[0.0f32; 2]; (seconds * RATE) as usize];
        for (i, block) in all.chunks_mut(480).enumerate() {
            let t = i as f32 * 0.01;
            if i % 4 == 0 {
                let mut now = both(rolls(On::Asphalt, 12.0));
                does(t + 1e-4, &mut now);
                road.tells(&now);
            }
            road.turn(0.0, None, Strong { ground: 0.0, ..ALL });
            teeth.iter().filter(|at| (*at * 100.0).round() as usize == i).for_each(|_| road.tooth(0.0, 0.01));
            road.add(block);
        }
        all.iter().map(|x| x.map(|x| x * LOUDER)).collect()
    }

    /// A kerb is one hard hit in the hand of its side, whatever is behind it, and the harder the stronger; nothing follows it. The
    /// same knock elsewhere on unpaved ground is not rendered.
    #[test]
    fn a_kerb_is_one_hit_also_with_grass_behind_it() {
        let over = |corner: usize, hard: f32, on: On, kerb: u32| {
            runs(&mut Road::new(7), 1.4, &[], |t, now| {
                (now.knocks[corner], now.hard[corner], now.kerb[corner]) = (u32::from(t > 0.4), hard, kerb);
                now.sides[corner % 2].on = if t > 0.4 { on } else { On::Asphalt } as u32;
            })
        };
        for (corner, on) in [(0, On::Asphalt), (0, On::Grass), (1, On::Grass), (3, On::Earth)] {
            let (near, far) = (corner % 2, 1 - corner % 2);
            let all = over(corner, 1.0, on, 1);
            let (hit, then) = (within(&all, 400, 60), within(&all, 480, 400));
            let most = if corner < 2 { 47.5..50.0 } else { 44.5..47.5 };
            assert!(most.contains(&hit[near]) && (4.0..8.0).contains(&(hit[near] - hit[far])) && then[near] < 20.0, "{corner} {on:?}: {hit:?} {then:?}");
            let [slow, usual] = [0.3, 0.6].map(|hard| within(&over(corner, hard, on, 1), 400, 60)[near]);
            println!("{corner} {on:?}: {slow:.1} {usual:.1} {hit:.1?}");
            assert!((39.0..43.0).contains(&slow) && usual > slow + 0.5 && hit[near] > usual + 0.5, "{corner} {on:?}: {slow} {usual} {hit:?}");
        }
        assert!(within(&over(0, 1.0, On::Grass, 0), 400, 400)[0] < 10.0);
    }

    /// Maximum level within `long` ms from `from` on (ms), in each hand (dB above the perception threshold).
    fn within(of: &[[f32; 2]], from: usize, long: usize) -> [f32; 2] {
        [0, 1].map(|hand| levels(&of[from * 48..].iter().take(48 * (long + 40)).map(|x| x[hand]).collect::<Vec<_>>(), 3)[..long].iter().copied().fold(f32::MIN, f32::max))
    }

    #[test]
    fn a_grating_is_one_dry_knock_in_its_hand_and_then_one_of_the_wheel_behind() {
        let over = |corner: usize, high: f32, metal: u32| runs(&mut Road::new(7), 1.4, &[], |t, now| (now.over[corner], now.high[corner], now.metal[corner]) = (u32::from(t > 0.4), high, metal));
        // Only the front and the rear wheel, 2.7 m apart.
        let rest = |of: &[[f32; 2]]| [(0, 395), (440, 170), (670, 700)].map(|(from, long)| within(of, from, long)).as_flattened().iter().copied().fold(f32::MIN, f32::max);
        let mut was = 21.0;
        for high in [0.005, 0.012, 0.030] {
            let all = over(0, high, 0);
            let ([left, right], [behind, _]) = (within(&all, 398, 25), within(&all, 610, 50));
            // Between a footstep while sprinting (22 dB) and a clearly noticeable knock of a spring (28 to 32 dB).
            assert!(left > was + 1.0 && left > 25.0 && left < 31.0 && left - right > 12.0 && (2.5..6.0).contains(&(left - behind)) && rest(&all) < 0.0, "{high}: {left} {right} {behind} {}", rest(&all));
            was = left;
        }
        // The other side; a rear wheel alone, once and weaker; a metal plate is higher in frequency, a drop lower.
        assert!(within(&over(1, 0.012, 0), 398, 25)[1] > 25.0);
        let back = over(2, 0.012, 0);
        assert!((20.0..25.0).contains(&within(&back, 398, 25)[0]) && within(&back, 440, 700)[0] < 0.0);
        let low = |of: &[[f32; 2]]| energy(&of[19_200..20_640].iter().map(|x| x[0]).collect::<Vec<_>>(), 40, 130);
        let [plate, street, drop] = [over(0, 0.012, 1), over(0, 0.012, 0), over(0, -0.060, 0)].map(|all| low(&all));
        assert!(plate < 0.88 * street && drop > 1.2 * street, "{plate} {street} {drop}");
        // Both front wheels at once, or the single one of a motorcycle: one pulse, in both hands.
        for one in [0, 1] {
            let all = runs(&mut Road::new(7), 1.4, &[], |t, now| { (now.one, now.high) = (one, [0.012; 4]); let n = u32::from(t > 0.4); now.over = [n, n, 0, 0]; });
            assert!(all.iter().all(|x| x[0] == x[1]) && within(&all, 398, 25)[0] > 25.0 && within(&all, 610, 50)[0] > 20.0);
        }
    }

    /// The rear wheel is also reported separately, a little before or after the calculated time: this is a single knock
    /// and not two. At walking pace only that report is used.
    #[test]
    fn the_report_of_a_rear_wheel_is_not_felt_twice() {
        for late in [-0.04, 0.0, 0.05] {
            let mut road = Road::new(7);
            runs(&mut road, 1.4, &[], |t, now| { now.high = [0.012; 4]; now.over = [u32::from(t > 0.4), 0, u32::from(t > 0.4 + 0.225 + late), 0]; });
            assert_eq!(road.told.edges, 1, "{late}");
        }
        let mut road = Road::new(7);
        runs(&mut road, 3.0, &[], |t, now| { now.sides.iter_mut().for_each(|s| (s.tread, s.along) = (1.5, 1.5)); now.high = [0.012; 4]; now.over = [u32::from(t > 0.4), 0, u32::from(t > 2.2), 0]; });
        assert_eq!(road.told.edges, 2);
        // A spring compressed at the same moment replaces the edge; a weak compression just after it is part of it.
        for (knock, over, is) in [(0.4, 0.4, (0, 1)), (0.44, 0.4, (1, 0))] {
            let mut road = Road::new(7);
            runs(&mut road, 1.4, &[], |t, now| (now.knocks[0], now.hard[0], now.over[0], now.high[0]) = (u32::from(t > knock), 0.15, u32::from(t > over), 0.02));
            assert_eq!((road.told.edges, road.told.knocks), is);
        }
    }

    #[test]
    fn edges_in_a_long_row_become_weaker() {
        // Four edges per second for five seconds, none for as long as it takes, then one more.
        for (pause, less) in [(2.5, 9.0..14.0), (5.5, 3.0..10.0), (8.3, -1.0..1.5f32)] {
            let all = runs(&mut with_habit(7), 6.0 + pause, &[], |t, now| (now.over[0], now.high[0]) = ((t.min(5.0) * 4.0) as u32 + u32::from(t > 5.0 + pause), 0.012));
            let [first, later, again] = [200.0, 4200.0, 5000.0 + 1000.0 * pause].map(|from| within(&all, from as usize, 600)[0]);
            assert!(first > 25.0 && later < first - 9.0 && less.contains(&(first - again)), "{pause}: {first} {later} {again}");
        }
        // Without the option they stay as they are, and high ones always do.
        for (mut road, high) in [(Road::new(7), 0.012), (with_habit(7), 0.040), (with_habit(7), -0.035)] {
            let all = runs(&mut road, 6.0, &[], |t, now| (now.over[0], now.high[0]) = ((t * 4.0) as u32, high));
            let [first, later] = [200, 5200].map(|from| within(&all, from, 600)[0]);
            assert!((first - later).abs() < 2.0, "{high}: {first} {later}");
        }
    }

    /// A hard bump is felt as it is under the rear wheels, too, after any number of small knocks; and it leaves their row alone.
    #[test]
    fn the_wheels_behind_have_the_strength_of_those_in_front() {
        // Ten low edges, and a bump 12 s later: the front wheel at 17 s, the rear wheel 0.225 s after it.
        let edges = |t: f32| (t.min(4.95) * 2.0) as u32;
        let of = |road: &mut Road| {
            let all = runs(road, 19.0, &[], |t, now| {
                (now.over[0], now.high[0]) = (edges(t) + u32::from(t > 18.0), 0.012);
                now.knocks = [u32::from(t > 17.0), 0, u32::from(t > 17.24), 0];
                (now.hard[0], now.hard[2]) = (0.8, 0.45);
            });
            [16_900, 17_200, 17_950].map(|from| within(&all, from, 150)[0])
        };
        let [all, less] = [of(&mut Road::new(7)), of(&mut with_habit(7))];
        assert!(all[0] > 33.0 && all[1] > 24.0 && all.iter().zip(less).all(|(a, b)| (a - b).abs() < 2.0), "{all:?} {less:?}");
    }

    /// Several edges between the axles: each one is rendered once under the rear wheels.
    #[test]
    fn each_of_several_edges_comes_once_under_the_wheels_behind() {
        // 6 m/s: an edge each 1.2 m, the axles are 2.7 m apart. The rear wheel is reported a little early or late.
        for (mut road, off) in [(Road::new(7), 0.05), (Road::new(7), -0.05), (with_habit(7), 0.05), (with_habit(7), -0.05)] {
            let all = runs(&mut road, 4.0, &[], |t, now| {
                now.sides.iter_mut().for_each(|s| (s.tread, s.along) = (6.0, 6.0));
                let met = |after: f32| (0..5).filter(|n| t > 0.5 + 0.2 * *n as f32 + after).count() as u32;
                (now.over, now.high) = ([met(0.0), 0, met(0.45 + off), 0], [0.02; 4]);
            });
            let at = begins(&all, 0, 0.004, 40);
            assert!(road.told.edges == 5 && at.len() <= 10 && top(&all[48 * 2000..]) < 0.002, "{off}: {} {at:?}", road.told.edges);
        }
    }

    #[test]
    fn a_strip_is_one_tooth_after_another_in_the_hand_that_is_on_it() {
        // The right wheels are on the strip: twelve ridges per second; then so many that they cannot be distinguished.
        let run = |every: f32, beside: [u32; 2]| {
            let mut road = Road::new(7);
            let teeth: Vec<f32> = (0..).map(|n| 0.2 + n as f32 * every).take_while(|t| *t < 3.0).collect();
            let all = runs(&mut road, 3.2, &teeth, |_, now| now.beside = beside);
            (begins(&all, 1, 0.045, 18), [within(&all, 200, 2800), within(&all, 2000, 1000)], road.told.teeth)
        };
        let (at, [[left, right], later], n) = run(0.080, [0, 1]);
        assert!(n == 35 && at.len() == 35 && at.windows(2).all(|w| (74..86).contains(&(w[1] - w[0]))), "{n}: {at:?}");
        assert!((23.0..28.0).contains(&right) && right - left > 12.0 && (22.0..=right).contains(&later[1]), "{left} {right} {later:?}");
        let (at, ..) = run(0.030, [0, 1]);
        assert!(at.windows(2).all(|w| w[1] - w[0] > 50), "{at:?}");
        // The springs react to the same ridges, which adds nothing. A kerb in between is rendered.
        let mut road = Road::new(7);
        let teeth: Vec<f32> = (0..25).map(|n| 0.2 + n as f32 * 0.08).collect();
        runs(&mut road, 2.6, &teeth, |t, now| {
            let on = (t - 0.5).clamp(0.0, 1.6);
            (now.over[1], now.high[1], now.knocks[3], now.hard[3]) = ((on * 8.0) as u32, 0.01, (on * 3.0) as u32, 0.1);
            (now.knocks[1], now.hard[1]) = (u32::from(t > 1.5), 0.6);
        });
        assert_eq!((road.told.teeth, road.told.edges, road.told.knocks), (25, 0, 1));
        // All wheels are on the strip, or the side is unknown.
        let (_, [[left, right], _], _) = run(0.080, [0, 0]);
        assert!((left - right).abs() < 0.1);
    }

    /// A road at `v` m/s with these sides on a rumble strip from 1 s to 1 s + `long`.
    fn strip(v: f32, on: [u32; 2], long: f32, more: impl Fn(f32, &mut Rolls)) -> (Vec<[f32; 2]>, Road) {
        let mut road = Road::new(7);
        let all = runs(&mut road, 2.0 + long, &[], |t, now| {
            now.sides.iter_mut().for_each(|s| (s.tread, s.along) = (v, v));
            now.strip = if (1.0..1.0 + long).contains(&t) { on } else { [0; 2] };
            more(t, now);
        });
        (all, road)
    }

    #[test]
    fn a_rumble_strip_has_one_ridge_for_each_30_centimetres_in_the_hand_that_is_on_it() {
        // Separate knocks at low speed.
        let (all, _) = strip(5.0, [0, 1], 2.0, |_, _| ());
        let at = begins(&all, 1, 0.05, 14);
        assert!((32..=35).contains(&at.len()) && at.windows(2).all(|w| (48..72).contains(&(w[1] - w[0]))), "{}: {at:?}", at.len());
        // At any speed it is clearly felt in that hand only, begins at once, and ends with the strip.
        for (v, [least, most]) in [(1.5, [15.0, 28.5]), (5.0, [25.5, 28.5]), (10.0, [26.5, 30.5]), (25.0, [28.5, 31.5]), (40.0, [28.5, 31.5])] {
            let (all, road) = strip(v, [1, 0], 2.0, |_, _| ());
            let ([usual, high], [left, right]) = (strong(&all[48 * 1000..48 * 1500]), within(&all, 1000, 500));
            assert!((least..most).contains(&usual) && high < 32.0 && left > 25.0 && left - right > 12.0, "{v} m/s: {usual} {high} {left} {right}");
            assert!(top(&all) < 0.45 && (1.9..2.1).contains(&road.told.strips));
            let of = |from: usize, to: usize| all[48 * from..48 * to].iter().fold(0.0f32, |t, x| t.max(x[0].abs()));
            assert!(of(1000, 1045) > 0.1 && of(3070, 3900) < 0.03, "{v} m/s: {} {}", of(1000, 1045), of(3070, 3900));
        }
        // Not while the vehicle stands on it.
        assert_eq!(strip(0.0, [1, 1], 2.0, |_, _| ()).1.told.top, 0.0);
        // The growl has the rate of the ridges: 20 m/s is 67 per second.
        let (all, _) = strip(20.0, [1, 0], 3.0, |_, _| ());
        let own: Vec<f32> = all[48 * 1200..48 * 3800].iter().map(|x| x[0]).collect();
        let of = |hz: f32| { let (a, b) = own.iter().enumerate().fold((0.0f32, 0.0f32), |(a, b), (i, x)| { let (s, c) = (TAU * hz * i as f32 / RATE).sin_cos(); (a + x * s, b + x * c) }); a.hypot(b) };
        let [on_it, beside] = [[64.0f32, 72.0], [44.0, 56.0]].map(|[from, to]| (0..=40).map(|i| of(from + (to - from) * i as f32 / 40.0)).fold(0.0, f32::max));
        assert!(on_it > 3.0 * beside, "{on_it} {beside}");
    }

    /// The median level in the left hand in the middle between two of these times (ms; dB over 3 ms).
    fn quiet(all: &[[f32; 2]], at: &[usize]) -> f32 {
        let of = levels(&all.iter().map(|x| x[0]).collect::<Vec<_>>(), 3);
        let mut between: Vec<f32> = at.windows(2).map(|w| of[w[0] + (w[1] - w[0]) * 3 / 4]).collect();
        between.sort_by(f32::total_cmp);
        between[between.len() / 2]
    }

    /// The deck of a bridge: finer and weaker than a rumble strip, in both hands, and weaker still on a long one.
    #[test]
    fn a_metal_grating_is_a_fine_trill_in_both_hands() {
        for v in [5.0, 21.0, 52.0] {
            let (all, _) = strip(v, [GRATED; 2], 2.0, |_, _| ());
            let ([usual, high], [left, right]) = (strong(&all[48 * 1000..48 * 1500]), within(&all, 1000, 500));
            let at = begins(&all, 0, 0.05, 8);
            println!("{v} m/s: {usual:.1} and {high:.1} dB, left {left:.1}, right {right:.1}, {} contacts, {:.1} dB between them", at.len(), quiet(&all, &at));
            assert!((26.0..31.0).contains(&usual) && high < 32.0 && (left - right).abs() < 1.0 && (60..90).contains(&at.len()) && quiet(&all, &at) < usual - 8.0, "{v} m/s: {usual} {high}");
        }
        let (all, _) = strip(25.0, [GRATED; 2], 4.0, |_, _| ());
        let [first, last] = [within(&all, 1050, 300)[0], within(&all, 2400, 2000)[0]];
        assert!((8.0..13.0).contains(&(first - last)), "{first} {last}");
    }

    #[test]
    fn a_strip_across_the_road_is_in_both_hands_and_edges_add_nothing_to_it() {
        let (all, road) = strip(10.0, [RIDGED; 2], 1.5, |t, now| {
            // The springs move as well, and so do small edges; a kerb in between is hard.
            let on = (t - 1.1).clamp(0.0, 1.2);
            (now.over[1], now.high[1], now.knocks[3], now.hard[3]) = ((on * 8.0) as u32, 0.02, (on * 5.0) as u32, 0.35);
            (now.knocks[1], now.hard[1]) = (u32::from(t > 1.8), 0.8);
        });
        let [left, right] = within(&all, 1100, 600);
        assert!((left - right).abs() < 1.0 && (road.told.edges, road.told.knocks) == (0, 1), "{left} {right}");
        // Its beginning is an event, and the rest of a long one is not.
        let (all, _) = strip(25.0, [RIDGED, 0], 4.0, |_, _| ());
        let [first, last] = [within(&all, 1050, 300)[0], within(&all, 2400, 2000)[0]];
        assert!((8.0..13.0).contains(&(first - last)), "{first} {last}");
    }

    /// The tracks of a railway at this speed (m/s; by the time in s), with these sides on the sleepers from 1 s on.
    fn tracks(v: impl Fn(f32) -> f32, on: [u32; 2], seconds: f32, more: impl Fn(f32, &mut Rolls)) -> (Vec<[f32; 2]>, Road) {
        let mut road = Road::new(11);
        let all = runs(&mut road, seconds, &[], |t, now| {
            now.sides.iter_mut().for_each(|s| (s.tread, s.along, s.on) = (v(t), v(t), On::Wood as u32));
            (now.ties, now.tracks) = if t >= 1.0 { (on, 1) } else { ([0; 2], 0) };
            more(t, now);
        });
        (all, road)
    }

    /// Time of each knock (s) in this hand.
    fn beats(all: &[[f32; 2]], hand: usize) -> Vec<f32> {
        begins(all, hand, 0.06, 20).into_iter().map(|ms| ms as f32 / 1000.0).collect()
    }

    #[test]
    fn sleepers_are_an_even_rhythm_of_at_most_twelve_knocks_a_second() {
        for (v, every) in [(1.5, 1.0), (3.0, 1.0), (6.6, 1.0), (7.0, 2.0), (10.0, 2.0), (14.0, 3.0), (20.0, 4.0), (28.0, 5.0), (36.0, 6.0f32)] {
            let (all, road) = tracks(|_| v, [1; 2], 5.0, |_, _| ());
            let (at, gap) = (beats(&all, 0), every * SLEEPER / v);
            let gaps: Vec<f32> = at.windows(2).map(|w| w[1] - w[0]).collect();
            assert!(gap > 0.08 && (at.len() as f32 - (4.0 - CROSSED[0] / v) / gap).abs() <= 1.0 && gaps.iter().all(|g| (g - gap).abs() < 0.004), "{v} m/s, {gap}: {gaps:.3?}");
            assert!((road.told.ties as usize).abs_diff(at.len()) <= 1, "{v}: {} {}", road.told.ties, at.len());
            // Wood: 35 to 38 dB in both hands, short, and silence between two knocks.
            let [left, right] = within(&all, 1100, 3800);
            assert!((34.5..38.6).contains(&left) && (left - right).abs() < 0.5, "{v} m/s: {left} {right}");
            let [low, wood] = parts(&all[48 * 1100..48 * 4900].iter().map(|x| x[0]).collect::<Vec<_>>(), [[5, 75], [80, 160]]);
            assert!(low < 0.14 && wood > 0.6, "{v} m/s: {low} {wood}");
            let quiet = all[48 * 1200..48 * 4900].chunks(48).filter(|c| c.iter().all(|x| x[0].abs() < 0.02)).count() as f32 / 3700.0;
            assert!(quiet > 0.7, "{v} m/s: {quiet}");
        }
        assert!(beats(&tracks(|_| 0.8, [1; 2], 5.0, |_, _| ()).0, 0).is_empty());
        // If small knocks get weaker in a row, the rhythm is slower, and little of it is left after eight of them.
        for (v, every) in [(3.0, 1.0), (7.0, 2.0), (20.0, 6.0), (36.0, 11.0f32)] {
            let mut road = with_habit(11);
            let all = runs(&mut road, 5.0, &[], |t, now| {
                now.sides.iter_mut().for_each(|s| (s.tread, s.along, s.on) = (v, v, On::Wood as u32));
                (now.ties, now.tracks) = if t >= 1.0 { ([1; 2], 1) } else { ([0; 2], 0) };
            });
            let (gap, at) = (every * SLEEPER / v, begins(&all, 0, 0.004, 20));
            assert!(gap > 0.15 && at.len() > 12 && at.windows(2).all(|w| (w[1] as f32 - w[0] as f32 - 1000.0 * gap).abs() < 8.0), "{v}: {gap} {at:?}");
            let each = at[..10].iter().map(|at| within(&all, at - 5, 40)[0]).collect::<Vec<_>>();
            assert!(each[..3].iter().all(|high| *high > 34.0) && each[9] < 27.5 && each[2..8].windows(2).all(|w| (0.8..4.5).contains(&(w[0] - w[1]))), "{v}: {each:.1?}");
        }
    }

    #[test]
    fn the_rhythm_of_sleepers_changes_only_when_it_has_to() {
        // From 5 to 25 m/s and back: with each change the knocks become slower, and in between faster.
        let (all, _) = tracks(|t| if t < 11.0 { 5.0 + 2.0 * (t - 1.0).max(0.0) } else { 25.0 - 2.0 * (t - 11.0) }, [1; 2], 21.0, |_, _| ());
        let gaps: Vec<f32> = beats(&all, 0).windows(2).map(|w| w[1] - w[0]).collect();
        let jumps = gaps.windows(2).filter(|w| w[1] > 1.15 * w[0] || w[1] < 0.85 * w[0]).count();
        assert!(gaps.iter().all(|g| *g > 0.075 && *g < 0.21) && (6..=9).contains(&jumps), "{jumps}: {gaps:.3?}");
        // At a speed that varies a little around such a limit it does not alternate.
        let (all, _) = tracks(|t| 7.0 + 0.4 * (3.0 * t).sin(), [1; 2], 9.0, |_, _| ());
        let gaps: Vec<f32> = beats(&all, 0).windows(2).map(|w| w[1] - w[0]).collect();
        assert!(gaps.windows(2).filter(|w| w[1] > 1.3 * w[0] || w[1] < 0.7 * w[0]).count() <= 1, "{gaps:.3?}");
    }

    #[test]
    fn sleepers_are_a_little_stronger_on_the_side_of_the_wheels() {
        let [left, right] = within(&tracks(|_| 8.0, [0, 1], 4.0, |_, _| ()).0, 1100, 2800);
        assert!((2.0..5.0).contains(&(right - left)), "{left} {right}");
    }

    /// A vehicle that crosses the tracks has the knocks of the rails only, at any speed; one that drives along them and
    /// touches a rail has the rhythm again after it.
    #[test]
    fn a_vehicle_that_crosses_the_tracks_has_no_sleepers() {
        for v in [3.0, 6.0, 12.0, 25.0] {
            // The front axle meets the first sleeper at 1 s, the rails 0.5 m and 2 m later, and the rear axle 2.7 m after it.
            let way = move |t: f32| v * (t - 1.0);
            let (_, road) = tracks(|_| v, [1; 2], 4.0, |t, now| {
                let met = |after: f32| u32::from(way(t) > 0.5 + after) + u32::from(way(t) > 2.0 + after);
                now.rails = [met(0.0), met(0.0), met(2.7), met(2.7)];
                if way(t) > 7.2 { (now.ties, now.tracks) = ([0; 2], 0) }
            });
            assert!(road.told.ties == 0 && road.told.rails == 4, "{v}: {} {}", road.told.ties, road.told.rails);
        }
        let (all, road) = tracks(|_| 6.0, [1; 2], 5.0, |t, now| now.rails[1] = u32::from(t > 3.0));
        let at = beats(&all, 0);
        assert!(road.told.rails == 1 && at.iter().filter(|t| (3.05..3.32).contains(*t)).count() == 0 && at.iter().filter(|t| **t > 3.4).count() > 12, "{at:?}");
    }

    /// A road at `v` m/s with standing water, by the value of [`Side::wet`] for each side at a time (s).
    fn puddle(v: f32, seconds: f32, wet: impl Fn(f32) -> [u32; 2]) -> (Vec<[f32; 2]>, Road) {
        let mut road = Road::new(9);
        let all = runs(&mut road, seconds, &[], |t, now| {
            let wet = wet(t);
            now.sides.iter_mut().zip(wet).for_each(|(s, wet)| (s.tread, s.along, s.wet) = (v, v, wet));
        });
        (all, road)
    }

    #[test]
    fn a_puddle_is_one_soft_push_in_the_hand_of_its_side_with_a_short_spray() {
        let long = |from: f32, to: f32, on: [u32; 2]| move |t: f32| if (from..to).contains(&t) { on } else { [0; 2] };
        let mut before = 0.0;
        for (v, [least, most]) in [(5.0, [27.0, 31.0]), (12.0, [29.0, 33.5]), (20.0, [31.5, 36.0]), (35.0, [31.5, 36.0])] {
            // The right wheels are in it for 0.6 s.
            let (all, road) = puddle(v, 2.0, long(1.0, 1.6, [0, FRONT]));
            let [left, right] = within(&all, 990, 100);
            assert!((least..most).contains(&right) && right - left > 11.0 && right > before - 1.5 && road.told.pools == 1, "{v} m/s: {left} {right}");
            before = right;
            // It is broad and has no click; the spray is lighter and over long before the water is.
            let own: Vec<f32> = all[48 * 1000..48 * 1040].iter().map(|x| x[1]).collect();
            assert!(energy(&own, 150, 800) < 0.12, "{}", energy(&own, 150, 800));
            assert!(within(&all, 1130, 100)[1] < right - 5.0 && top(&all[48 * 1290..]) < 0.004, "{v} m/s");
        }
        // Both sides at once; and in a small one the push is shorter.
        let [large, small] = [1.5, 1.04].map(|to| puddle(12.0, 2.0, long(1.0, to, [FRONT; 2])).0);
        let ([left, right], [more, less]) = (within(&large, 990, 100), [&large, &small].map(|of| rms(&of[48 * 1000..48 * 1300], 0)));
        assert!((left - right).abs() < 1.0 && more > 1.15 * less, "{left} {right}, {more} {less}");
        // Slowly through water, or not in it.
        assert_eq!((puddle(3.0, 2.0, long(1.0, 1.6, [FRONT; 2])).1.told.pools, puddle(20.0, 2.0, |_| [0; 2]).1.told.pools), (0, 0));
    }

    #[test]
    fn the_wheels_behind_are_felt_in_a_puddle_only_if_the_front_ones_were_not_in_it() {
        // 10 m/s, 2.7 m between the axles: 1 m of water under the front wheel and then under the rear one.
        let both = |t: f32| if (1.0..1.1).contains(&t) { [FRONT, 0] } else if (1.27..1.37).contains(&t) { [REAR, 0] } else { [0; 2] };
        assert_eq!(puddle(10.0, 2.0, both).1.told.pools, 1);
        let rear = |t: f32| if (1.27..1.37).contains(&t) { [REAR, 0] } else { [0; 2] };
        assert_eq!(puddle(10.0, 2.0, rear).1.told.pools, 1);
        // Two puddles, and a flooded road.
        assert_eq!(puddle(10.0, 3.0, |t| if (0.5..0.7).contains(&(t % 1.0)) { [FRONT; 2] } else { [0; 2] }).1.told.pools, 3);
        assert_eq!(puddle(10.0, 5.0, |t| if t > 1.0 { [FRONT; 2] } else { [0; 2] }).1.told.pools, 1);
    }

    #[test]
    fn a_fast_crossing_of_a_railway_is_four_firm_knocks_in_both_hands() {
        // 20 m/s: the left front wheel meets the first rail at 0.52 s. What is reported during the crossing adds nothing.
        let mut road = Road::new(7);
        let all = runs(&mut road, 2.0, &[], |t, now| {
            now.sides.iter_mut().for_each(|s| (s.tread, s.along) = (20.0, 20.0));
            (now.rails, now.tracks) = (if t < 0.52 { [0; 4] } else if t < 0.62 { [1, 0, 0, 0] } else { [2, 1, 2, 1] }, (t > 0.5).into());
            (now.over[0], now.high[0], now.knocks[1], now.hard[1]) = ((t * 9.0) as u32 * u32::from(t > 0.5), 0.04, (t * 5.0) as u32 * u32::from(t > 0.5), 0.6);
        });
        let at = begins(&all, 0, 0.12, 25);
        // Both rails under the front axle, then both under the rear one, 2.7 m behind it.
        assert_eq!((at.len(), road.told.rails, road.told.edges, road.told.knocks), (4, 4, 0, 0), "{at:?}");
        assert!(at.iter().zip([520, 595, 655, 730]).all(|(is, to)| is.abs_diff(to) <= 6), "{at:?}");
        let each = [0, 75, 135, 210].map(|after| within(&all, 515 + after, 40));
        assert!(each.iter().all(|[left, right]| (left - right).abs() < 0.5), "{each:?}");
        assert!((35.0..38.5).contains(&each[0][0]) && (35.0..38.5).contains(&each[1][0]) && (1.5..4.5).contains(&(each[0][0] - each[2][0])), "{each:?}");
        assert!(top(&all) < 0.95, "{}", top(&all));
        // The next railway is another crossing.
        assert!(road.crosses < 0.0 && road.rail > BEFORE);
        // Right after a hard knock the first rail is left out if small ones are kept apart, but not the others.
        let mut road = with_habit(7);
        let all = runs(&mut road, 2.0, &[], |t, now| {
            now.sides.iter_mut().for_each(|s| (s.tread, s.along) = (12.0, 12.0));
            (now.knocks[0], now.hard[0], now.rails) = (u32::from(t > 0.40), 0.9, [u32::from(t > 0.52), 0, 0, 0]);
        });
        let at = begins(&all, 0, 0.12, 25);
        assert!(road.told.rails >= 1 && at.iter().any(|ms| (560..900).contains(ms)), "{} {at:?}", road.told.rails);
        // If small knocks are kept apart, it is the first and the last one of these. Crossings in a row are weaker from the fourth one on.
        let mut road = with_habit(7);
        let all = runs(&mut road, 14.0, &[], |t, now| {
            now.sides.iter_mut().for_each(|s| (s.tread, s.along) = (20.0, 20.0));
            (now.rails, now.tracks) = ([(t * 0.5 + 0.5) as u32; 4], u32::from((t + 1.2) % 2.0 < 0.5));
        });
        let at = begins(&all, 0, 0.12, 25);
        assert!(at.len() >= 6 && at[..6].iter().zip([1000, 1210, 3000, 3210, 5000, 5210]).all(|(is, to)| is.abs_diff(to) <= 45), "{at:?}");
        let each = [900, 2900, 4900, 6900, 8900].map(|from| within(&all, from, 300)[0]);
        assert!(each[..3].iter().all(|high| (each[0] - high).abs() < 1.0) && (1.0..4.0).contains(&(each[0] - each[3])) && (3.5..6.0).contains(&(each[0] - each[4])), "{each:?}");
    }

    #[test]
    fn at_low_speed_and_along_the_tracks_each_contact_with_a_rail_is_one_knock_on_its_side() {
        let count = |v: f32, rails: &dyn Fn(f32) -> [u32; 4]| {
            let mut road = with_habit(7);
            let all = runs(&mut road, 3.0, &[], |t, now| {
                now.sides.iter_mut().for_each(|s| (s.tread, s.along) = (v, v));
                (now.rails, now.tracks) = (rails(t), 1);
            });
            (road.told.rails, all)
        };
        // 3 m/s: both front wheels at 0.5 s, the second rail 0.5 s later, then the rear axle.
        let (n, all) = count(3.0, &|t| { let of = |from: f32| u32::from(t > from) + u32::from(t > from + 0.5); [of(0.5), of(0.5), of(1.4), of(1.4)] });
        let ([left, right], rear) = (within(&all, 480, 80), within(&all, 1400, 80)[0]);
        assert!(n == 4 && (left - right).abs() < 0.5 && (33.0..37.5).contains(&left) && rear < left - 1.0, "{n} {left} {right} {rear}");
        // Along the tracks at 20 m/s: the right front wheel gets onto the rail again and again.
        let (n, all) = count(20.0, &|t| [0, (t * 2.0) as u32, 0, 0]);
        let [left, right] = within(&all, 1480, 100);
        assert!((5..=9).contains(&n) && right - left > 12.0 && right > 34.0, "{n} {left} {right}");
        // Not while it stands.
        assert_eq!(count(0.0, &|t| [(t * 2.0) as u32; 4]).0, 0);
        // Wheels that touch the rails ten times a second do not hammer: little is left after the first ones.
        let (n, all) = count(20.0, &|t| [(t * 10.0) as u32, 0, (t * 10.0 + 0.5) as u32, 0]);
        assert!((10..=20).contains(&n) && within(&all, 2200, 700)[0] < within(&all, 0, 600)[0] - 9.0, "{n}");
    }

    #[test]
    fn in_the_air_there_is_nothing_and_then_it_is_down() {
        let jumps = |fast: f32, long: f32| {
            let mut road = Road::new(7);
            let flies = |t: f32| (1.0..1.0 + long).contains(&t);
            let all = falling(&mut road, 25.0, 3.0, |t| if t > 1.0 { fast } else { 0.0 }, |_| None, |t| Rolls { flies: flies(t).into(), ..both(Side { touches: u32::from(!flies(t)), ..rolls(On::Gravel, 15.0) }) });
            let of = |from: f32, to: f32| &all[(from * RATE) as usize..(to * RATE) as usize];
            (top(of(1.10, 1.0 + long)), force(of(1.0 + long, 1.35 + long), 0), road.told.lands)
        };
        let [hop, jump, deep] = [jumps(1.5, 0.3), jumps(6.0, 0.8), jumps(12.0, 1.6)];
        // Comparable to a light crash, a medium one and one of the hardest.
        assert!([hop, jump, deep].iter().all(|j| (j.0, j.2) == (0.0, 1)));
        assert!((0.6..1.5).contains(&hop.1) && jump.1 > 1.6 * hop.1 && deep.1 > 1.3 * jump.1 && deep.1 < 6.5, "{hop:?} {jump:?} {deep:?}");
        assert_eq!(jumps(1.0, 0.15).2, 0, "over a crest it is no flight");
        // The title's sound comes first: the landing is rendered at that moment, and once.
        let mut road = Road::new(7);
        let now = Rolls { flies: 1, ..both(Side { touches: 0, ..rolls(On::Asphalt, 15.0) }) };
        let mut first = None;
        for i in 0..80 {
            if i % 4 == 0 { road.tells(&if i < 52 { now } else { both(rolls(On::Asphalt, 15.0)) }) }
            if i == 50 { road.hears() }
            // The springs and a jolt from below belong to the same landing.
            if i == 54 { road.sits(0.4) }
            road.turn(5.0, None, ALL);
            let mut block = [[0.0; 2]; 480];
            road.add(&mut block);
            first = first.or((top(&block) > 0.01).then_some(i));
        }
        assert_eq!((first, road.told.lands, road.told.knocks), (Some(50), 1, 0));
    }

    #[test]
    fn the_brakes_pulse_as_the_pedal_does() {
        for hz in [13.0, 9.0] {
            let all = drive(&mut Road::new(3), 25.0, 5.5, |t| (t < 4.5).then_some(hz), |t| both(rolls(On::Asphalt, 24.0 - 4.0 * t)));
            // As many as on L2 within four seconds, regardless of the block length.
            let many = 4.0 * hz as f32;
            for hand in [0, 1] {
                let beats = begins(&all[24_000..216_000], hand, 0.13, 18).len() as f32;
                assert!((beats - many).abs() <= 1.0, "{hz}, hand {hand}: {beats}");
            }
            // Distinct pulses: strong, with silence in between.
            let ms = levels(&all[24_000..216_000].iter().map(|x| x[0]).collect::<Vec<_>>(), 3);
            let mut lows: Vec<f32> = ms.chunks_exact(1000 / hz as usize).map(|c| c.iter().copied().fold(f32::MAX, f32::min)).collect();
            lows.sort_by(f32::total_cmp);
            assert!(strong(&all[24_000..216_000])[0] > 24.0 && lows[lows.len() / 2] < 8.0, "{hz}: {}", lows[lows.len() / 2]);
            assert!(top(&all) < 0.32 && top(&all[216_000 + 9600..]) < 0.11, "and are over at once");
        }
    }

    #[test]
    fn it_wears_off_and_comes_back_with_any_change() {
        let all = drive(&mut Road::new(3), 25.0, 24.0, |_| None, |t| both(rolls(On::Sand, if t < 18.0 { 15.0 } else { 18.0 })));
        let of = |from: usize, to: usize| rms(&all[from * 48_000..to * 48_000], 0);
        assert!(of(12, 18) < 0.88 * of(1, 4) && of(12, 18) > 0.65 * of(1, 4) && of(19, 22) > 1.15 * of(12, 18), "{} {} {}", of(1, 4), of(12, 18), of(19, 22));
    }

    #[test]
    fn effects_end_in_the_games_menu_and_invalid_values_are_ignored() {
        let mut road = Road::new(3);
        let mut now = both(rolls(On::Gravel, 15.0));
        now.knocks = [7; 4];
        let mut all = vec![[0.0f32; 2]; 96_000];
        for (i, block) in all.chunks_mut(480).enumerate() {
            if i % 4 == 0 && i < 100 { road.tells(&now) }
            road.turn(0.0, None, ALL);
            road.add(block);
        }
        assert!(top(&all[24_000..48_000]) > 0.0 && top(&all[48_000 + 15_000..]) == 0.0);
        // After the menu, knocks from the meantime are outdated.
        now.knocks = [9; 4];
        road.tells(&now);
        assert_eq!(road.told.knocks, 0);
        let odd = f32::NAN;
        let side = Side { tread: odd, along: f32::INFINITY, slides: odd, slip: odd, on: 77, cover: odd, press: odd, touches: 9, wet: 9 };
        let rear = Rear { goes: [odd; 2], slides: odd, slip: odd };
        let all = falling(&mut Road::new(3), 25.0, 3.0, |_| odd, |_| None, |t| Rolls { sides: [side; 2], rear, spins: [odd; 2], steers: odd, locked: [1; 2], strip: [1; 2], rails: [(t * 8.0) as u32; 4], tracks: 1, ties: [1; 2], loose: 1, runs: Runs::default(), knocks: [(t * 10.0) as u32; 4], hard: [odd; 4], kerb: [1; 4], over: [(t * 9.0) as u32; 4], high: [odd; 4], metal: [7; 4], flat: [9; 4], turns: [odd; 4], stuck: [(t * 7.0) as u32; 2], beside: [5, 0], flies: u32::from(t > 1.0 && t < 2.0), long: odd, one: 0 });
        assert!(all.iter().flatten().all(|x| x.is_finite()) && top(&all) <= HIGHEST);
    }

    #[test]
    fn each_strength_is_for_itself() {
        let all = |on: On, strong: Strong| {
            let mut road = Road::new(3);
            let mut out = vec![[0.0f32; 2]; 96_000];
            for (i, block) in out.chunks_mut(480).enumerate() {
                let mut now = drifts(on, 12.0, 30.0);
                now.knocks[0] = u32::from(i > 100);
                now.hard[0] = 1.0;
                if i % 4 == 0 { road.tells(&now) }
                road.turn(0.0, (i > 150).then_some(13.0), strong);
                road.add(block);
            }
            top(&out)
        };
        let none = Strong::default();
        assert_eq!(all(On::Gravel, none), 0.0);
        assert!([Strong { slides: 1.0, ..none }, Strong { bumps: 1.0, ..none }].map(|s| all(On::Asphalt, s)).iter().all(|x| *x > 0.0));
        assert!(all(On::Gravel, Strong { ground: 1.0, ..none }) > 0.0 && all(On::Asphalt, Strong { ground: 1.0, ..none }) == 0.0);
        // On unpaved ground there are no knocks of the springs.
        assert!([On::Grass, On::Earth, On::Sand, On::Gravel, On::Mud].iter().all(|on| all(*on, Strong { bumps: 1.0, ..none }) == 0.0));
        assert!(all(On::Asphalt, Strong { bumps: 3.0, ground: 3.0, slides: 3.0, abs: 3.0, ..ALL }) * LOUDER <= HIGHEST);
    }
}
