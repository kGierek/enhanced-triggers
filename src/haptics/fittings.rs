//! Effects of the fittings of a vehicle and of the doors of buildings: the front light switch, the stalk of the turn
//! signals and their relay, the bonnet and boot lids, the windows, a folding roof, the handbrake. src/fittings.rs,
//! src/handbrake.rs and src/building_doors.rs detect the events. Each event becomes a short click or an impact of two or three parts: a
//! switch, a lid that meets its seal and locks, a pane that reaches its end. The movement in between has no effect.
//!
//! The title presents an event 70 ms or more after the script detects it (small.rs), and the effects are delayed
//! accordingly. For a lid the title plays a haptic sound of its own, which is weak and has no impact: the effect is
//! aligned with the loudest moment of that sound.
//!
//! An ordinary door has the title's own haptic sound of it, or, if there is none, the effect of its event. A door that is
//! kicked is different: the title gives the controller copies of up to eight sounds at once, for up to a second. They
//! are muted ([`kicked`]), and the kick is one blow. If the door gives way, its event says so ([`Stop::Breaks`]); if it
//! holds, there is only its sound ([`Fittings::knocks`]).
//!
//! The relay ticks for as long as the turn signals are on. To keep a repeated effect unobtrusive, only its first ticks
//! are at full level, and other effects are not attenuated by it.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};

use super::grain::{Grains, Shape, Shape::*};
use super::heard::{Begun, Reader, What};
use super::rain::RATE;
use super::push::{Push, Pushes};
use super::things::{Sort, Things};
use super::{LOUDER, RING, scenes};

/// Hand in which an effect is played.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Side {
    Both,
    Left,
    Right,
}

impl Side {
    pub(crate) fn of(left: bool, right: bool) -> Self {
        match (left, right) {
            (true, false) => Self::Left,
            (false, true) => Self::Right,
            _ => Self::Both,
        }
    }

    pub(super) fn at(number: u8) -> Self {
        [Self::Both, Self::Left, Self::Right, Self::Both][usize::from(number & 3)]
    }

    pub(super) fn place(self) -> f32 {
        [0.0, -1.0, 1.0][self as usize]
    }
}

/// What the front lights are switched to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Beam {
    Off,
    /// Automatic: the title switches the lights on when it gets dark.
    Auto,
    Dipped,
    Full,
    /// Full beam switched off.
    Back,
}
const BEAMS: [Beam; 5] = [Beam::Off, Beam::Auto, Beam::Dipped, Beam::Full, Beam::Back];

/// Event of a lid.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Swing {
    Opens,
    /// It reaches its upper end.
    Up,
    Shuts,
}
const SWINGS: [Swing; 3] = [Swing::Opens, Swing::Up, Swing::Shuts];

/// Event of a window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Pane {
    /// The pane starts to move, which is when its switch is operated.
    Goes,
    /// The pane is fully up, in its rubber seal, or fully down, in the door.
    Up,
    Down,
}
const PANES: [Pane; 3] = [Pane::Goes, Pane::Up, Pane::Down];

/// Event of a folding roof.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Fold {
    /// It starts to move: the latches release.
    Begins,
    /// It is stowed, and the lid over it is shut.
    Down,
    /// It is closed, and locked at the windscreen.
    Up,
}
const FOLDS: [Fold; 3] = [Fold::Begins, Fold::Down, Fold::Up];

/// Event of the handbrake.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Lever {
    /// Pulled: over the teeth of its ratchet up to its stop.
    Pulled,
    /// Pulled again directly after it was let go: only the stop.
    Again,
    Released,
}
const LEVERS: [Lever; 3] = [Lever::Pulled, Lever::Again, Lever::Released];

/// Type of a building's door, by its movement, size and weight (assigned in building_doors.rs).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Leaf {
    /// On hinges, up to the size of a room door.
    Hinged,
    /// Sliding sideways, such as the glass door of a terrace.
    Sliding,
    /// A gate, a shutter or a garage door.
    Heavy,
}
const LEAVES: [Leaf; 3] = [Leaf::Hinged, Leaf::Sliding, Leaf::Heavy];

/// Event of a building's door.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Stop {
    /// The latch releases.
    Opens,
    /// It meets its frame.
    Shuts,
    /// It reaches the end of its travel, or an obstacle.
    Ends,
    /// It was locked and is kicked open.
    Breaks,
}
const STOPS: [Stop; 4] = [Stop::Opens, Stop::Shuts, Stop::Ends, Stop::Breaks];

/// The events that have an effect. Proximity, distance covered and number of ticks are given in steps up to [`MOST`].
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Does {
    Lamps(Beam),
    /// The covers of the lamps have reached an end position, open or shut.
    Hides,
    /// The stalk of the turn signals or the button of the hazard lights; true: switched on.
    Stalk(Side, bool),
    /// The relay of the turn signals; true: the lamps are lit, false: they go dark. The number counts the ticks since
    /// the signals were switched on, from 0.
    Relay(Side, bool, u8),
    /// The boot (`boot`) or the bonnet, with its proximity and the size of the vehicle: 0 small, 1 car, 2 van, 3 lorry.
    Lid { boot: bool, does: Swing, near: u8, size: u8 },
    Window(Side, Pane),
    Roof(Fold),
    /// A part of the roof has come to rest; the number is the distance it has covered.
    Lands(u8),
    Handbrake(Lever),
    /// A door of a building: the nearer hand, and its speed and proximity, both in steps up to [`STEPS`].
    Door { leaf: Leaf, does: Stop, side: Side, fast: u8, near: u8 },
}
use Does::*;
pub(crate) const MOST: u8 = 15;
pub(crate) const STEPS: u8 = 7;

/// Number of groups with a setting of their own, in the order of [`NAMES`] (settings.rs). The doors of buildings are an
/// additional group, with the strength of the kind "Doors".
pub(crate) const FITTINGS: usize = 4;
pub(super) const SHARES: usize = FITTINGS + 1;
const NAMES: [&str; SHARES] = ["lights", "lids", "windows and roof", "handbrake", "doors of buildings"];

/// Strength of each group, as configured.
pub(super) fn shares() -> [f32; SHARES] {
    let [lights, lids, windows, handbrake] = crate::settings::haptics_fittings();
    [lights, lids, windows, handbrake, crate::settings::haptics_shares()[super::Kind::Doors as usize]]
}

impl Does {
    /// Encodes the event as a number from 1 to 65535: the event in the low byte, its parameters in the high one.
    fn number(self) -> u64 {
        let of = |which: u64, more: u8| which | u64::from(more) << 8;
        match self {
            Lamps(to) => of(1, to as u8),
            Hides => of(2, 0),
            Stalk(side, on) => of(3, side as u8 | u8::from(on) << 2),
            Relay(side, lit, nth) => of(4, side as u8 | u8::from(lit) << 2 | nth.min(MOST) << 3),
            Lid { boot, does, near, size } => of(5 + u64::from(boot), does as u8 | near.min(MOST) << 2 | size.min(3) << 6),
            Window(side, pane) => of(7, side as u8 | (pane as u8) << 2),
            Roof(does) => of(8, does as u8),
            Lands(far) => of(9, far.min(MOST)),
            Handbrake(does) => of(22, does as u8),
            Door { leaf, does, side, fast, near } => of(10 + leaf as u64 * 4 + does as u64, side as u8 | fast.min(STEPS) << 2 | near.min(STEPS) << 5),
        }
    }

    fn of(number: u64) -> Option<Self> {
        let more = (number >> 8) as u8;
        let (side, low, high) = (Side::at(more), usize::from(more & 3), usize::from(more >> 2 & 3));
        Some(match number & 0xFF {
            1 => Lamps(*BEAMS.get(usize::from(more))?),
            2 => Hides,
            3 => Stalk(side, more >> 2 & 1 != 0),
            4 => Relay(side, more >> 2 & 1 != 0, more >> 3 & MOST),
            which @ (5 | 6) => Lid { boot: which == 6, does: *SWINGS.get(low)?, near: more >> 2 & MOST, size: more >> 6 },
            7 => Window(side, *PANES.get(high)?),
            8 => Roof(*FOLDS.get(usize::from(more))?),
            9 => Lands(more & MOST),
            which @ 10..=21 => {
                let which = usize::from(which as u8 - 10);
                Door { leaf: LEAVES[which / 4], does: STOPS[which % 4], side, fast: more >> 2 & STEPS, near: more >> 5 }
            }
            22 => Handbrake(*LEVERS.get(usize::from(more))?),
            _ => return None,
        })
    }

    /// Group of the event, an index into [`NAMES`].
    fn whose(self) -> usize {
        match self {
            Lamps(_) | Hides | Stalk(..) | Relay(..) => 0,
            Lid { .. } => 1,
            Window(..) | Roof(_) | Lands(_) => 2,
            Handbrake(_) => 3,
            Door { .. } => 4,
        }
    }

    /// Whether the event replaces `last` as long as the effect of that has not started. One use of a switch may change
    /// several lamps, in different frames of the title, and is one click.
    fn replaces(self, last: Self) -> bool {
        match (self, last) {
            (Lamps(_), Lamps(_)) | (Hides, Hides) | (Stalk(..), Stalk(..)) => true,
            (Window(_, now), Window(_, then)) => now == then,
            _ => false,
        }
    }
}

/// Events passed from the script to the audio thread: the encoded event in the low 16 bits, above them the frame of the
/// title's mixer (`Ring::got`) at which it occurred; 0: empty.
static WAITS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

/// The current frame of the title's mixer.
pub(crate) fn now() -> u64 {
    RING.got()
}

/// Reports an event that occurs now. It is dropped if no slot is free.
pub(crate) fn does(what: Does) {
    does_at(what, now());
}

/// The same for an event at an earlier frame of the mixer (see [`now`]).
pub(crate) fn does_at(what: Does, at: u64) {
    let is = what.number() | at << 16;
    let put = |to: &AtomicU64| to.compare_exchange(0, is, Release, Relaxed).is_ok();
    let _ = WAITS.iter().any(put);
}

/// Takes one of the waiting events, with the frame at which it occurred.
fn next() -> Option<(Does, u64)> {
    WAITS.iter().map(|w| if w.load(Relaxed) != 0 { w.swap(0, Acquire) } else { 0 }).find_map(|n| Some((Does::of(n)?, n >> 16)))
}

/// Takes all waiting events.
#[cfg(test)]
pub(crate) fn told() -> Vec<Does> {
    std::iter::from_fn(next).map(|t| t.0).collect()
}

// Times in frames of the title's mixer (48 kHz).
/// Delay from the detection of an event by the script to its effect (70 ms, see small.rs).
const LATE: u64 = 3360;
/// The title's haptic sounds of vehicle doors, which include those of the lids. A sound belongs to a lid's event if it
/// begins at most `BEFORE` earlier (a hinge may creak during the movement) or `AFTER` later. The effect is played at
/// the peak of the sound, unless that is more than `LATELY` before the event. While the peak is not known, it is
/// expected `STRIKES` after the beginning.
const DOORS: What = What::Bank(40);
const BEFORE: u64 = 9600;
const LATELY: u64 = 2880;
const AFTER: u64 = 6000;
const STRIKES: u64 = 5300;
/// Additional delay of a lid without such a sound; and the longest delay of a lid after its event.
const NONE: u64 = 1440;
const LATEST: u64 = 7200;

/// A switch or a latch: frequencies of its high-frequency click and of the low-frequency pulse after it (Hz), and the
/// level of the click (share of the actuators' range at 100 %). With the controller held during play, a single click is
/// noticeable from 25 dB above the perception threshold on (felt.rs) and a repeated one from 21 dB on; a single click
/// of 19 dB is not noticed, one of 27 dB clearly is. The levels below are chosen accordingly.
type Click = ([f32; 2], f32);
/// Level of the low-frequency pulse relative to the click, and its delay (s).
const WEIGHT: f32 = 0.42;
const LATER: f32 = 0.0035;

/// Front light switch, in the order of [`BEAMS`]: off, automatic, dipped. Lower and weaker when switched off.
const KNOB: [Click; 3] = [([152.0, 98.0], 0.175), ([184.0, 116.0], 0.219), ([208.0, 130.0], 0.270)];
/// Full beam: two clicks, the second one `CLACK` seconds after the first. When it is switched off, their order is
/// reversed.
const FULL: [Click; 2] = [([226.0, 142.0], 0.282), ([178.0, 112.0], 0.240)];
const CLACK: f32 = 0.043;
/// Lamp covers reaching their end position: one weak pulse (Hz, level).
const STOP: (f32, f32) = (118.0, 0.106);
/// Stalk of the turn signals: switched off, switched on.
const STALK: [Click; 2] = [([162.0, 102.0], 0.180), ([198.0, 124.0], 0.257)];
/// Relay of the turn signals: lamps going dark, lamps lit. `SNAPS`: delay of the low-frequency pulse (s).
const RELAY: [Click; 2] = [([180.0, 130.0], 0.225), ([218.0, 150.0], 0.300)];
const SNAPS: f32 = 0.0022;

/// Closing of a lid: the impact on the seal (Hz, level, shape); the click of the lock, `later` seconds after it; and
/// `after`, the ringing of a light lid or the settling of a heavy one (delay in s, Hz, level, shape).
struct Falls {
    seal: (f32, f32, Shape),
    later: f32,
    lock: Click,
    after: (f32, f32, f32, Shape),
}
/// Bonnet and boot. `SIZES`: factors of level and frequency for a small vehicle, a car, a van and a lorry.
const SHUTS: [Falls; 2] = [
    Falls { seal: (88.0, 0.185, Round), later: 0.016, lock: ([228.0, 142.0], 0.200), after: (0.030, 236.0, 0.075, Long) },
    Falls { seal: (68.0, 0.300, Round), later: 0.023, lock: ([204.0, 128.0], 0.225), after: (0.062, 74.0, 0.125, Round) },
];
const SIZES: [(f32, f32); 4] = [(0.86, 1.07), (1.0, 1.0), (1.14, 0.93), (1.32, 0.84)];
/// Bonnet and boot: the release of the lock; and the stop at the upper end: a click, and a push towards the player (level).
const OPENS: [Click; 2] = [([222.0, 138.0], 0.219), ([206.0, 128.0], 0.209)];
const UP: [(Click, f32); 2] = [(([196.0, 122.0], 0.160), 0.09), (([172.0, 108.0], 0.150), 0.115)];

/// Switch of a window; and the end of the pane's movement, at the top and at the bottom: a soft pulse and a weaker
/// click (Hz, level).
const WINDOW: Click = ([192.0, 120.0], 0.230);
const LANDS: [[(f32, f32); 2]; 2] = [[(104.0, 0.113), (176.0, 0.068)], [(76.0, 0.128), (132.0, 0.050)]];

/// Handbrake. Pulled: the pawl on the teeth of the ratchet, `TOOTH` seconds apart (Hz; level of the first and of the last
/// click), then the stop `ENDS` seconds after the start: a knock (Hz, level), and the lever pushes the shell backwards
/// (level). Let go: one knock, and a smaller push forwards. The left hand receives `REST` of the level of the right one (6 dB
/// less). The press of the button itself moves the controller, so that weaker effects are not noticed.
const TEETH: [f32; 5] = [194.0, 203.0, 212.0, 220.0, 228.0];
const TOOTH: f32 = 0.024;
const CATCHES: [f32; 2] = [0.300, 0.430];
const ENDS: f32 = 0.118;
const ITS_STOP: (f32, f32) = (150.0, 0.420);
const LETS_GO: Click = ([176.0, 108.0], 0.440);
const SHOVES: [f32; 2] = [0.40, -0.28];
const REST: f32 = 0.5;

/// Latches of a roof: two clicks `APART` seconds apart, the first one mainly in the left hand, the second one mainly in
/// the right hand. `ASIDE`: their lateral position, from 0 (both hands) to 1 (see `hands` in grain.rs).
const LATCHES: Click = ([214.0, 134.0], 0.277);
const APART: f32 = 0.078;
const ASIDE: f32 = 0.55;
/// A part of the roof coming to rest: a low-frequency pulse and a click just before it (Hz; level after the shortest
/// and after the longest travel).
const JOINT: [(f32, [f32; 2]); 2] = [(112.0, [0.107, 0.210]), (186.0, [0.080, 0.115])];
/// The roof fully down and fully up: the impact (Hz, level), and the clicks of the locks (delay in s, lateral position,
/// level), whose frequencies are `LOCK`.
const AWAY: ((f32, f32), &[(f32, f32, f32)]) = ((62.0, 0.300), &[(0.046, 0.0, 0.240)]);
const OVER: ((f32, f32), &[(f32, f32, f32)]) = ((74.0, 0.200), &[(0.105, -ASIDE, 0.290), (0.182, ASIDE, 0.310)]);
const LOCK: [f32; 2] = [205.0, 128.0];

/// A door that meets its frame or its stop: a short click (`edge`) and, `later` seconds after it, a low-frequency pulse
/// (`dull`). Each has a frequency (Hz) and a level at the lowest and at the highest speed.
struct Knock {
    edge: (f32, [f32; 2]),
    later: f32,
    dull: (f32, Shape, [f32; 2]),
}
/// By [`Leaf`]: meeting the frame, and reaching the end of the travel or an obstacle.
const KNOCKS: [[Knock; 2]; 3] = [
    [
        Knock { edge: (150.0, [0.030, 0.060]), later: 0.0015, dull: (86.0, Round, [0.060, 0.112]) },
        Knock { edge: (142.0, [0.050, 0.100]), later: 0.0015, dull: (80.0, Round, [0.100, 0.180]) },
    ],
    [
        Knock { edge: (250.0, [0.112, 0.172]), later: 0.0010, dull: (96.0, Round, [0.121, 0.187]) },
        Knock { edge: (250.0, [0.112, 0.172]), later: 0.0010, dull: (90.0, Round, [0.119, 0.190]) },
    ],
    [
        Knock { edge: (168.0, [0.110, 0.180]), later: 0.0020, dull: (64.0, Thud, [0.105, 0.212]) },
        Knock { edge: (150.0, [0.090, 0.150]), later: 0.0020, dull: (62.0, Thud, [0.138, 0.208]) },
    ],
];
/// Release of the latch, by [`Leaf`]. `PUSHED`: an additional pulse for the weight of a door that is pushed open, in
/// proportion to its speed (Hz, level at the highest speed).
const LATCH: [Click; 3] = [([198.0, 126.0], 0.185), ([198.0, 126.0], 0.185), ([158.0, 100.0], 0.180)];
const PUSHED: (f32, f32) = (92.0, 0.088);
/// Click of the lock and its delay after the door has met its frame (s), by [`Leaf`]. The lock of a sliding door is not
/// perceptible.
const SNAP: [Option<(f32, Click)>; 3] = [Some((0.008, ([226.0, 142.0], 0.260))), None, Some((0.026, ([176.0, 112.0], 0.150)))];
/// The title's own haptic sounds of building doors. If one has begun less than `SINCE` before the event, or since then,
/// the event has no effect here.
const TITLES: [What; 2] = [What::Bank(255), What::Bank(450)];
const SINCE: u64 = 4800;

/// A kick against a door, in both hands: a push towards the player (level), and two dull clicks: delay after the peak of the
/// push (s), frequency (Hz) and level. A weaker blow has a part of the push, and at least `LIGHT` of the clicks.
const KICK: (f32, [(f32, f32, f32); 2]) = (0.72, [(-0.001, 152.0, 0.36), (0.006, 118.0, 0.26)]);
const LIGHT: f32 = 0.50;
/// The lock and the frame of a door that is kicked open: three clicks after that, in the same form.
const BREAKS: [(f32, f32, f32); 3] = [(0.013, 216.0, 0.34), (0.026, 178.0, 0.28), (0.043, 242.0, 0.22)];

/// All sounds of building doors that the title gives to the controller: [`TITLES`]; glass doors with a bar; and the debris of one
/// that breaks. The motor of a shutter, which it gives as well, is always replaced by a contact as the shutter starts to move.
const OF_DOORS: [What; 4] = [TITLES[0], TITLES[1], What::Bank(1610), What::Bank(257)];
const SHUTTER: What = What::Bank(444);
/// Minimum loudness of an impact in them for things.rs. Range of loudness from which the strength of a kick results. A sound
/// without an event is a kick from the second value of `KICKS` on, and from the first one on if a locked door is in reach: those
/// of ordinary doors reach 0.18. The part of a kick that a shutter has at most: the player does not touch it.
const FOUND: [f32; 2] = [0.03, 0.06];
const HEARD: [f32; 2] = [0.05, 0.36];
const KICKS: [f32; 2] = [0.12, 0.30];
const STARTS: f32 = 0.10;
/// Time after an event of a door in which its sounds are no kick, and time after a report of a locked door in which it counts
/// (frames).
const SWINGS_FOR: u64 = 72_000;
const LOCKED_FOR: u64 = 9600;
/// Time after a contact in which there is no other one, unless its sound is `LOUDER_BY` times as loud (frames).
const RESTS: u64 = 14_400;
const LOUDER_BY: f32 = 1.5;
/// A shutter has stopped if nothing has been heard of it for this long (frames).
const RATTLES_ON: u64 = 72_000;
/// Time for which the title's sounds are muted after a kick (1.2 s, in frames), and the least strength of one, as a part.
const QUIET_FOR: u64 = 57_600;
const LEAST: f32 = 0.5;

/// Whether the effects of building doors are enabled: on foot, with this feel, and not in a cutscene with haptics.
static OURS: AtomicBool = AtomicBool::new(false);
/// Time of the last kick against a door, and of the last report of a locked one in reach (frames of the ring); 0: none.
static KICKED: AtomicU64 = AtomicU64::new(0);
static LOCKED: AtomicU64 = AtomicU64::new(0);

/// From building_doors.rs: a locked door is in reach.
pub(crate) fn locked() {
    LOCKED.store(RING.got().max(1), Relaxed);
}

/// For ahead.rs: the sounds that are analysed.
pub(super) fn sort(what: What) -> Option<Sort> {
    (TITLES.contains(&what) || what == SHUTTER).then_some(Sort::Thing)
}

pub(super) fn listens() -> bool {
    OURS.load(Relaxed)
}

/// Whether a kick takes the place of the title's sounds of doors now (level.rs).
pub(super) fn kicked() -> bool {
    let at = KICKED.load(Relaxed);
    at != 0 && listens() && RING.got() < at + QUIET_FOR
}

/// Whether effects from here replace the title's own copy of a sound that begins now (level.rs).
pub(super) fn instead(what: What) -> bool {
    what == SHUTTER && listens() || OF_DOORS.contains(&what) && kicked()
}

/// Random variation of the effects (±): frequency and level.
const UNLIKE: f32 = 0.05;
const STRONGER: f32 = 0.10;

/// An event has no effect if other effects are stronger than a multiple of its level: the first factor applies to the
/// level of [`WINDOW`] and is used for switches, windows, lamp covers and the handbrake, the second one to that of the
/// relay. The click of a switch is expected as feedback, a relay tick is negligible beside an impact. Lids, roofs and
/// doors of buildings always have their effect.
const COVERS: [f32; 2] = [2.5, 1.3];
/// Time constant with which the level of other effects decays between their waves and after their end (s).
const FORGETS: f32 = 0.030;

/// An event, and the frame of the title's mixer at which it occurred.
#[derive(Clone, Copy)]
struct Told {
    what: Does,
    at: u64,
}
/// Maximum number of events that wait for their effect; further ones are dropped.
const KEPT: usize = 8;

/// Diagnostic output (`measure::ON`): an event, and up to four haptic sounds of the title around it: offset (frames),
/// sound, index of the waveform in its bank, level.
type Beside = (Does, [Option<(i64, What, u16, f32)>; 4]);
/// The range before and after the event that is searched for them (frames).
const ABOUT: [u64; 2] = [2400, 14_400];

/// Creates the effects on the audio thread.
pub(super) struct Fittings {
    grains: Grains,
    /// The relay has separate grains, as other effects are not attenuated by it.
    ticks: Grains,
    /// Clicks that form one effect with a push, of which the sum is limited: the handbrake, and a door that is kicked. Letting
    /// the handbrake go ends its ratchet, and no other effect.
    firm: Grains,
    shoves: Pushes,
    heard: Reader,
    told: [Option<Told>; KEPT],
    /// The latest sounds of [`DOORS`].
    doors: [Option<Begun>; 6],
    /// When the latest sounds of [`TITLES`] began.
    buildings: [u64; 4],
    /// Impacts in the sounds of building doors; the time of the last event of a door, and the time and the loudness of the last
    /// contact without an event (frames of the ring; 0: none).
    things: Things,
    swung: u64,
    knock: (u64, f32),
    /// Time of the last impact in the sound of a shutter (0: none).
    shutter: u64,
    /// Current level of all other effects; and how long the effects started here still last (frames).
    felt: f32,
    left: usize,
    /// For the regular status line: number of effects per group, and of events without an effect beside stronger ones.
    came: [u32; SHARES],
    covered: u32,
    /// Number of events left to the title's own sounds of building doors, and of contacts of doors without an event.
    titles: u32,
    only: u32,
    /// Diagnostic output (`measure::ON`): the latest haptic sounds of the title, the events still to be compared with
    /// them, and the results.
    sounds: [Option<Begun>; 24],
    looks: [Option<Told>; KEPT],
    beside: [Option<Beside>; 12],
}

impl Fittings {
    pub(super) fn new(seed: u64) -> Self {
        // Events from the time before the output was started are discarded.
        while next().is_some() {}
        Self {
            grains: Grains::new(seed), ticks: Grains::new(seed.rotate_left(17)), firm: Grains::new(seed.rotate_left(31)), shoves: Pushes::new(), heard: Reader::new(), told: [None; KEPT], doors: [None; 6], buildings: [0; 4], things: Things::of(sort, FOUND), swung: 0, knock: (0, 0.0), shutter: 0, felt: 0.0, left: 0,
            came: [0; SHARES], covered: 0, titles: 0, only: 0, sounds: [None; 24], looks: [None; KEPT], beside: [None; 12],
        }
    }

    /// Called before each block, which contains the title's mix from its frame `from` on: starts the effects that are
    /// due in it. `block`: the title's mix; `beside`: level of the other effects of the mod in the player's hands;
    /// `shares`: strength of each group. None: no effects of this module (another feel than "clear", or a cutscene).
    pub(super) fn hears(&mut self, from: u64, block: &[[f32; 2]], beside: f32, shares: Option<[f32; SHARES]>) {
        let top = block.as_flattened().iter().fold(0.0f32, |top, x| top.max(x.abs()));
        self.felt = (top * LOUDER).max(beside).max(self.felt * (-(block.len() as f32) / (FORGETS * RATE)).exp());
        for sound in self.heard.by_ref() {
            if sound.what == DOORS {
                self.doors.rotate_right(1);
                self.doors[0] = Some(sound);
            }
            if TITLES.contains(&sound.what) {
                self.buildings.rotate_right(1);
                self.buildings[0] = sound.at;
            }
            if super::measure::ON {
                self.sounds.rotate_right(1);
                self.sounds[0] = Some(sound);
            }
        }
        while let Some((what, at)) = next() {
            // The group is switched off, or this module has no effects at present.
            if shares.is_none_or(|s| s[what.whose()] <= 0.0) {
                continue;
            }
            if let Door { does, .. } = what {
                self.swung = self.swung.max(at);
                if does == Stop::Breaks {
                    KICKED.store(at.max(1), Relaxed);
                }
            }
            self.told.iter_mut().filter(|t| t.is_some_and(|t| what.replaces(t.what))).for_each(|t| *t = None);
            if let Some(to) = self.told.iter_mut().find(|t| t.is_none()) {
                *to = Some(Told { what, at });
            }
            if super::measure::ON && !matches!(what, Relay(..)) && let Some(to) = self.looks.iter_mut().find(|t| t.is_none()) {
                *to = Some(Told { what, at });
            }
        }
        if super::measure::ON {
            self.looks_about();
        }
        self.knocks(from, block.len(), if crate::title::driving() { 0.0 } else { shares.map_or(0.0, |s| s[SHARES - 1]) });
        let until = from + block.len() as u64;
        for i in 0..KEPT {
            let Some(t) = self.told[i] else { continue };
            // Effects are started `AHEAD` early, so that order.rs can attenuate others in time. Not those of a lid, as
            // the peak of the title's sound is not known in advance.
            let (due, ahead) = (self.due(&t), if matches!(t.what, Lid { .. }) { 0 } else { super::order::AHEAD as u64 });
            if due < until + ahead {
                self.told[i] = None;
                self.begin(&t, due.saturating_sub(from) as f32 / RATE, shares.map_or(0.0, |s| s[t.what.whose()]));
            }
        }
        self.left = self.left.saturating_sub(block.len());
    }

    /// Frame at which the effect is due: [`LATE`] after the event; for a lid, the peak of the title's sound. That of the
    /// handbrake follows the press of the button without delay, as the clicks on L2 do.
    fn due(&self, t: &Told) -> u64 {
        if matches!(t.what, Handbrake(_)) {
            return t.at;
        }
        if !matches!(t.what, Lid { .. }) {
            return t.at + LATE;
        }
        let its = self.doors.iter().flatten().filter(|s| (t.at.saturating_sub(BEFORE)..t.at + AFTER).contains(&s.at));
        let moments = its.map(|s| (loud(s), s.struck().unwrap_or(s.at + STRIKES))).filter(|m| m.1 + LATELY >= t.at);
        // The loudest sound decides.
        moments.max_by(|a, b| a.0.total_cmp(&b.0)).map_or(t.at + LATE + NONE, |m| m.1.min(t.at + LATEST))
    }

    /// Diagnostic output (`measure::ON`): finds the title's haptic sounds around each event, once that range is over.
    fn looks_about(&mut self) {
        for look in &mut self.looks {
            let Some(Told { what, at }) = look.take_if(|t| RING.got() > t.at + ABOUT[1]) else { continue };
            let mut own = [None; 4];
            let near = |s: &&Begun| (at.saturating_sub(ABOUT[0])..at + ABOUT[1]).contains(&s.at);
            for s in self.sounds.iter().flatten().filter(near) {
                let is = (s.at as i64 - at as i64, s.what, s.wave, loud(s));
                // Keeps the four loudest ones.
                let how = |o: &Option<(i64, What, u16, f32)>| o.map_or(-1.0, |o| o.3);
                if let Some(to) = own.iter_mut().min_by(|a, b| how(a).total_cmp(&how(b))).filter(|o| how(o) < is.3) {
                    *to = Some(is);
                }
            }
            self.beside.rotate_right(1);
            self.beside[0] = Some((what, own));
        }
    }

    /// Starts the effect of an event in `after` seconds, with `share` times its level at 100 %.
    fn begin(&mut self, t: &Told, after: f32, share: f32) {
        let what = t.what;
        // A relay tick during another effect of this module would only blur it and is omitted.
        if !(share > 0.0) || matches!(what, Relay(..)) && self.left > 0 {
            return;
        }
        if matches!(what, Door { does, .. } if does != Stop::Breaks) && self.buildings.iter().any(|at| at + SINCE >= t.at) {
            self.titles += 1;
            return;
        }
        let covers = match what {
            Relay(_, lit, _) => RELAY[usize::from(lit)].1 * COVERS[1],
            Lid { .. } | Roof(_) | Lands(_) | Door { .. } => f32::INFINITY,
            _ => WINDOW.1 * COVERS[0],
        };
        if self.felt > covers * share.max(1.0) {
            self.covered += 1;
            return;
        }
        self.came[what.whose()] += 1;
        let long = match what {
            Lamps(to) => self.lamps(to, after, share),
            Hides => {
                self.one(after, STOP.0, Round, STOP.1 * share, 0.0);
                0.014
            }
            Stalk(side, on) => self.click(after, STALK[usize::from(on)], share, side.place()),
            Relay(side, lit, _) => {
                let ([crack, weight], loud) = RELAY[usize::from(lit)];
                let (hz, loud) = (self.ticks.unlike(0.02), loud * share * self.ticks.unlike(0.05));
                self.ticks.strike(after, (crack * hz, Crisp, loud), (weight * hz, Crisp, WEIGHT * loud), SNAPS, side.place());
                0.0
            }
            Lid { boot, does, near, size } => self.lid(usize::from(boot), does, SIZES[usize::from(size & 3)], after, share * f32::from(near) / f32::from(MOST)),
            Window(side, Pane::Goes) => self.click(after, WINDOW, share, side.place()),
            Window(side, pane) => {
                let [soft, edge] = LANDS[usize::from(pane == Pane::Down)];
                self.one(after, soft.0, Round, soft.1 * share, side.place());
                self.one(after + 0.002, edge.0, Crisp, edge.1 * share, side.place());
                0.020
            }
            Roof(does) => self.roof(does, after, share),
            Lands(far) => {
                let by = f32::from(far) / f32::from(MOST);
                let [dull, edge] = JOINT.map(|(hz, [least, most])| (hz * (1.12 - 0.24 * by), (least + (most - least) * by) * share));
                self.one(after, edge.0, Crisp, edge.1, 0.0);
                self.one(after + 0.003, dull.0, Round, dull.1, 0.0);
                0.018
            }
            Handbrake(does) => self.lever(does, after, share),
            Door { leaf, does, side, fast, near } => {
                let [fast, near] = [fast, near].map(|x| f32::from(x.min(STEPS)) / f32::from(STEPS));
                self.door(leaf as usize, does, side.place(), fast, after, share * near)
            }
        };
        if long > 0.0 {
            self.left = self.left.max(((after + long) * RATE) as usize);
        }
    }

    /// One pulse, with random variation.
    fn one(&mut self, after: f32, hz: f32, shape: Shape, loud: f32, side: f32) {
        let (hz, loud) = (hz * self.grains.unlike(UNLIKE), loud * self.grains.unlike(STRONGER));
        self.grains.hit(after, hz, shape, loud, side);
    }

    /// The click of a switch or a latch. Returns its duration (s).
    fn click(&mut self, after: f32, ([crack, weight], loud): Click, by: f32, side: f32) -> f32 {
        let (hz, loud) = (self.grains.unlike(UNLIKE), loud * by * self.grains.unlike(STRONGER));
        self.grains.strike(after, (crack * hz, Crisp, loud), (weight * hz, Crisp, WEIGHT * loud), LATER, side);
        0.018
    }

    /// The front lights, in the left hand: the switch, or the two clicks of the full beam. Returns the duration (s).
    fn lamps(&mut self, to: Beam, after: f32, share: f32) -> f32 {
        let left = Side::Left.place();
        match to {
            Beam::Off | Beam::Auto | Beam::Dipped => self.click(after, KNOB[to as usize], share, left),
            Beam::Full | Beam::Back => {
                let [first, second] = if to == Beam::Full { [0, 1] } else { [1, 0] };
                // Weaker when switched off.
                let by = share * if to == Beam::Full { 1.0 } else { 0.82 };
                self.click(after, FULL[first], by, left);
                CLACK + self.click(after + CLACK, FULL[second], 0.92 * by, left)
            }
        }
    }

    /// A lid. `large` and `high`: factors of level and frequency by the size of the vehicle; `by`: level. Returns the
    /// duration (s).
    fn lid(&mut self, which: usize, does: Swing, (large, high): (f32, f32), after: f32, by: f32) -> f32 {
        match does {
            Swing::Opens => {
                let ([crack, weight], loud) = OPENS[which];
                self.click(after, ([crack * high, weight * high], loud), by, 0.0)
            }
            Swing::Up => {
                let (([crack, weight], loud), push) = UP[which];
                let peak = after.max(Push::Sharp.lead() as f32 / RATE);
                self.shoves.put(Push::Sharp, (peak * RATE) as i32, [push * large * by; 2]);
                peak - after + self.click(peak, ([crack * high, weight * high], loud * large), by, 0.0)
            }
            Swing::Shuts => {
                let Falls { seal, later, lock: ([crack, weight], loud), after: (then, hz, less, shape) } = &SHUTS[which];
                let by = by * large;
                self.one(after, seal.0 * high, seal.2, seal.1 * by, 0.0);
                self.click(after + later / high, ([crack * high, weight * high], *loud), by, 0.0);
                self.one(after + then / high, hz * high, *shape, less * by, 0.0);
                0.085
            }
        }
    }

    /// The handbrake. A movement ends the previous one. Returns the duration (s).
    fn lever(&mut self, does: Lever, after: f32, share: f32) -> f32 {
        let (grains, side) = (&mut self.firm, super::grain::side(REST));
        grains.call_off();
        let (hz, loud) = (grains.unlike(UNLIKE), share * grains.unlike(STRONGER));
        let shoves = &mut self.shoves;
        shoves.call_off();
        let mut shove = |at: f32, level: f32| shoves.put(Push::Sharp, ((at * RATE) as i32).max(Push::Sharp.lead()), [REST * level * loud, level * loud]);
        if does == Lever::Released {
            shove(after, SHOVES[1]);
            let ([crack, weight], level) = LETS_GO;
            grains.strike(after, (crack * hz, Crisp, level * loud), (weight * hz, Crisp, WEIGHT * level * loud), LATER, side);
            return 0.030;
        }
        let mut ends = after;
        if does == Lever::Pulled {
            let (last, [first, most]) = ((TEETH.len() - 1) as f32, CATCHES);
            for (n, tooth) in TEETH.into_iter().enumerate() {
                let level = first + (most - first) * n as f32 / last;
                let level = level * loud * grains.unlike(0.04);
                grains.hit(after + n as f32 * TOOTH, tooth * hz, Crisp, level, side);
            }
            ends += ENDS;
        }
        grains.click(ends - 0.001, ITS_STOP.0 * hz, ITS_STOP.1 * loud, side, true);
        shove(ends, SHOVES[0]);
        ends - after + 0.030
    }

    /// A door of a building. `fast`: speed, from 0 to 1. Returns the duration (s).
    fn door(&mut self, which: usize, does: Stop, side: f32, fast: f32, after: f32, by: f32) -> f32 {
        let knock = match does {
            Stop::Breaks => return self.kick(after, 1.0, true, by),
            Stop::Opens => {
                if fast > 0.0 {
                    self.one(after + 0.002, PUSHED.0, Round, PUSHED.1 * fast * by, side);
                }
                return self.click(after, LATCH[which], by, side);
            }
            Stop::Shuts => &KNOCKS[which][0],
            Stop::Ends => &KNOCKS[which][1],
        };
        let (hz, loud) = (self.grains.unlike(UNLIKE), by * self.grains.unlike(STRONGER));
        let level = |[slow, quick]: [f32; 2]| loud * (slow + (quick - slow) * fast);
        let (edge, dull) = ((knock.edge.0 * hz, Crisp, level(knock.edge.1)), (knock.dull.0 * hz, knock.dull.1, level(knock.dull.2)));
        self.grains.strike(after, edge, dull, knock.later, side);
        match SNAP[which].filter(|_| does == Stop::Shuts) {
            Some((later, lock)) => later + self.click(after + later, lock, by, side),
            None => 0.022,
        }
    }

    /// A blow against a door, with `part` of the strength of a kick, from 0 to 1. `breaks`: the door gives way. Returns the
    /// duration (s).
    fn kick(&mut self, after: f32, part: f32, breaks: bool, by: f32) -> f32 {
        let (push, dull) = KICK;
        let (hz, by, peak) = (self.firm.unlike(UNLIKE), by * self.firm.unlike(0.5 * STRONGER), after.max(Push::Sharp.lead() as f32 / RATE));
        self.shoves.put(Push::Sharp, (peak * RATE) as i32, [(push * part * by).min(1.0); 2]);
        for (later, high, level) in dull {
            self.firm.click(peak + later, high * hz, level * (LIGHT + (1.0 - LIGHT) * part) * by, 0.0, true);
        }
        for (later, high, level) in BREAKS.into_iter().filter(|_| breaks) {
            self.firm.click(peak + later, high * hz, level * by, 0.0, true);
        }
        peak - after + if breaks { 0.050 } else { 0.018 }
    }

    /// Impacts in the title's sounds of building doors: a kick against a door that holds, and a shutter that starts to move. All
    /// others are left to the title and to the events.
    fn knocks(&mut self, from: u64, frames: usize, share: f32) {
        let on = share > 0.0;
        if OURS.swap(on, Relaxed) != on {
            self.things.forget();
            self.knock = (0, 0.0);
        }
        if !on {
            return;
        }
        let sooner = scenes::sooner();
        self.things.looks();
        while let Some(t) = self.things.next(from + frames as u64 + sooner) {
            let (at, loud, now) = (t.at.saturating_sub(sooner), t.loud[0].max(t.loud[1]), RING.got());
            let locked = LOCKED.load(Relaxed);
            let near = locked != 0 && now < locked + LOCKED_FOR;
            let kick = t.what != SHUTTER && loud >= KICKS[usize::from(!near)] && (self.swung == 0 || at >= self.swung + SWINGS_FOR);
            let same = self.knock.0 != 0 && at < self.knock.0 + RESTS && loud < LOUDER_BY * self.knock.1;
            // A shutter that runs rattles: only its first impact is a contact.
            let runs = t.what == SHUTTER && self.shutter != 0 && at < self.shutter + RATTLES_ON;
            if t.what == SHUTTER && loud >= HEARD[0] {
                self.shutter = at.max(1);
            }
            let felt = t.players && !same && (kick || t.what == SHUTTER && !runs && loud >= HEARD[0]);
            if super::measure::ON && t.players {
                tracing::info!("TEST doors: heard {:?} no {}, {loud:.3} at {:.0} Hz, a locked door in reach {near}: {}", t.what, t.wave, t.hz, if !felt { "left to the title" } else if kick { "a kick" } else { "a shutter" });
            }
            if !felt {
                continue;
            }
            self.knock = (at, loud);
            let part = ((loud - HEARD[0]) / (HEARD[1] - HEARD[0])).min(1.0);
            let part = if kick { part.max(LEAST) } else { part.min(STARTS) };
            if kick {
                KICKED.store(now.max(1), Relaxed);
            }
            let long = self.kick(at.saturating_sub(from) as f32 / RATE, part, false, share);
            self.left = self.left.max((long * RATE) as usize);
            self.only += 1;
        }
    }

    fn roof(&mut self, does: Fold, after: f32, share: f32) -> f32 {
        let ((thud, loud), locks) = match does {
            Fold::Begins => {
                self.click(after, LATCHES, share, -ASIDE);
                return APART + self.click(after + APART, LATCHES, 0.9 * share, ASIDE);
            }
            Fold::Down => AWAY,
            Fold::Up => OVER,
        };
        self.one(after, thud, if does == Fold::Down { Thud } else { Round }, loud * share, 0.0);
        for (then, side, loud) in locks {
            self.click(after + then, (LOCK, *loud), share, *side);
        }
        locks.last().map_or(0.0, |l| l.0) + 0.020
    }

    /// Adds the effects to a part of the block. Returns the level of those that start soon (for order.rs), without the
    /// relay's.
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.grains.add(to, 1.0 / LOUDER);
        self.ticks.add(to, 1.0 / LOUDER);
        let lever = super::canopy::blend(&mut self.shoves, &mut self.firm, to);
        (self.grains.soon(super::order::AHEAD) / LOUDER).max(lever)
    }

    /// For the regular status line: what has occurred since the last call. None if nothing has.
    pub(super) fn told(&mut self) -> Option<String> {
        let (came, covered, titles) = (std::mem::take(&mut self.came), std::mem::take(&mut self.covered), std::mem::take(&mut self.titles));
        let each: Vec<String> = came.iter().zip(NAMES).filter(|(n, _)| **n > 0).map(|(n, name)| format!("{name} {n}x")).collect();
        let not = (covered > 0).then(|| format!("{covered} not, beside something stronger"));
        let not = not.into_iter().chain((titles > 0).then(|| format!("{titles} left to the game's own sound")));
        let only = std::mem::take(&mut self.only);
        let not = not.chain((only > 0).then(|| format!("{only} kicks and shutters by their sound")));
        let beside: Vec<String> = std::mem::take(&mut self.beside).iter().rev().flatten().map(|(what, own)| {
            let own: Vec<String> = own.iter().flatten().map(|(later, of, wave, loud)| format!("{of:?} no {wave} {:+} ms {loud:.3}", later / 48)).collect();
            format!("{what:?} with {}", if own.is_empty() { "nothing of the game's".to_owned() } else { own.join(" and ") })
        }).collect();
        let all: Vec<String> = each.into_iter().chain(not).chain(beside).collect();
        (!all.is_empty()).then(|| format!("fittings: {}", all.join(", ")))
    }
}

/// Current peak level of one of the title's sounds, in the louder channel.
fn loud(of: &Begun) -> f32 {
    of.loud().into_iter().fold(0.0, f32::max)
}

#[cfg(test)]
mod tests {
    use super::super::{FRAME, felt, heard, kinds::Kind};
    use super::*;

    const ALL: Option<[f32; SHARES]> = Some([1.0; SHARES]);
    /// First of the source numbers that are reserved for this module.
    const ID: u16 = 3300;
    /// Distance of the rendered block behind the title's mixer, in blocks of [`FRAME`].
    const LAG: usize = 3;

    /// The title's mixer and the audio thread behind it; the guard gives exclusive use of the mixer.
    struct Pad {
        fittings: Fittings,
        _one: std::sync::MutexGuard<'static, ()>,
    }

    impl Pad {
        fn new() -> Self {
            let one = super::super::tests::one();
            // The mixer has been running for some time.
            (0..400).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
            Self { fittings: Fittings::new(5), _one: one }
        }

        /// Renders this number of blocks, at the level that the actuators receive. `title`: level of the title's mix in
        /// each block. `own`: the title's sounds of vehicle doors, each with the block in which it begins, the number
        /// of blocks until its peak, and its level.
        fn with(&mut self, frames: usize, shares: Option<[f32; SHARES]>, title: impl Fn(usize) -> f32, own: &[(usize, usize, f32)]) -> Vec<[f32; 2]> {
            let mut all = Vec::new();
            for n in 0..frames {
                for (id, &(begins, strikes, loud)) in (ID..).zip(own) {
                    if (begins..begins + 30).contains(&n) {
                        heard::plays(id, DOORS, u32::from(id - ID), [loud; 2], RING.got(), || (Kind::Doors, 200.0));
                    }
                    if n == begins + strikes {
                        heard::strikes(id, RING.got());
                    }
                }
                RING.push(&[0.0; FRAME], &[0.0; FRAME]);
                self.fittings.hears(RING.got() - (LAG * FRAME) as u64, &[[title(n) / LOUDER; 2]; FRAME], 0.0, shares);
                let mut block = [[0.0; 2]; FRAME];
                block.chunks_mut(128).for_each(|piece| _ = self.fittings.add(piece));
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
            }
            all
        }

        /// The same for one event that occurs now, without anything else.
        fn feels(&mut self, what: Does) -> Vec<[f32; 2]> {
            does(what);
            self.with(70, ALL, |_| 0.0, &[])
        }

        /// Number of effects per group since the last call, without the diagnostic output.
        fn came(&mut self) -> String {
            let told = self.fittings.told().unwrap_or_default();
            told.trim_start_matches("fittings: ").split(", ").filter(|part| part.ends_with('x') && !part.contains('{')).collect::<Vec<_>>().join(", ")
        }

        /// Mean strength of an effect in the left and in the right hand (dB above the perception threshold).
        fn strong(&mut self, what: Does) -> [f32; 2] {
            let mut each = [0.0; 2];
            for _ in 0..12 {
                let of = self.feels(what);
                each.iter_mut().enumerate().for_each(|(i, each)| *each += felt::over(&hand(&of, i)) / 12.0);
            }
            each
        }
    }

    /// The title's own sounds of doors are no longer muted.
    impl Drop for Pad {
        fn drop(&mut self) {
            OURS.store(false, Relaxed);
        }
    }

    fn hand(of: &[[f32; 2]], i: usize) -> Vec<f32> {
        of.iter().map(|x| x[i]).collect()
    }

    fn top(of: &[f32]) -> f32 {
        of.iter().fold(0.0, |top, x| top.max(x.abs()))
    }

    /// Start and end of a signal (ms), on the clock of the title's mixer.
    fn from_to(of: &[f32]) -> [f32; 2] {
        let there = |x: &f32| x.abs() > 0.001;
        [of.iter().position(there), of.iter().rposition(there)].map(|i| i.map_or(f32::NAN, |i| i as f32 / 48.0) - (LAG - 1) as f32 * 256.0 / 48.0)
    }

    const fn lid(boot: bool, does: Swing) -> Does {
        Lid { boot, does, near: MOST, size: 1 }
    }

    #[test]
    fn every_event_is_transferred_unchanged() {
        let _pad = Pad::new();
        let sides = [Side::Both, Side::Left, Side::Right];
        let mut all: Vec<Does> = BEAMS.map(Lamps).into_iter().chain([Hides]).chain(FOLDS.map(Roof)).chain([0, 7, MOST].map(Lands)).chain(LEVERS.map(Handbrake)).collect();
        for side in sides {
            all.extend([false, true].map(|on| Stalk(side, on)).into_iter().chain([(false, 0), (true, 9), (true, MOST)].map(|(lit, nth)| Relay(side, lit, nth))));
            all.extend(PANES.map(|pane| Window(side, pane)));
        }
        for (boot, near, size) in [(false, 0, 0), (true, MOST, 3), (true, 8, 1)] {
            all.extend(SWINGS.map(|does| Lid { boot, does, near, size }));
        }
        for (leaf, does) in LEAVES.into_iter().flat_map(|leaf| STOPS.map(|does| (leaf, does))) {
            all.extend([(Side::Both, 0, 0), (Side::Left, 3, STEPS), (Side::Right, STEPS, 5)].map(|(side, fast, near)| Door { leaf, does, side, fast, near }));
        }
        for what in &all {
            assert!((1..1 << 16).contains(&what.number()) && Does::of(what.number()) == Some(*what), "{what:?}");
            assert!(what.whose() < SHARES);
        }
        let numbers: std::collections::HashSet<u64> = all.iter().map(|w| w.number()).collect();
        assert_eq!(numbers.len(), all.len(), "each has its own");
        assert_eq!([0, 0xFF, 0x201].map(Does::of), [None, None, Some(Lamps(Beam::Dipped))]);
        assert!([0x501, 0x305, 0xF07, 0x908, 0x316, 0x017].map(Does::of) == [None; 6], "what there is not");
        // More events than slots: the rest is dropped, and the slots are free again afterwards.
        (0..12).for_each(|_| does(Hides));
        assert_eq!(told().len(), WAITS.len());
        does(Lamps(Beam::Full));
        assert_eq!(told(), [Lamps(Beam::Full)]);
        assert_eq!([(true, true), (true, false), (false, true), (false, false)].map(|(l, r)| Side::of(l, r)), [Side::Both, Side::Left, Side::Right, Side::Both]);
    }

    /// Levels in dB above the perception threshold (felt.rs): 25 and more for single effects, 20 or 21 for a relay
    /// after its first ticks. For comparison: the weapon wheel has 27, a magazine change 31, a car door shut from
    /// outside 37.
    #[test]
    fn each_is_as_strong_as_it_is_meant() {
        let mut pad = Pad::new();
        let mut far = vec![];
        for (what, is) in [
            (Lamps(Beam::Off), 26.0),
            (Lamps(Beam::Auto), 27.0),
            (Lamps(Beam::Dipped), 28.0),
            (Lamps(Beam::Full), 28.0),
            (Lamps(Beam::Back), 26.3),
            (Hides, 25.3),
            (Stalk(Side::Left, true), 28.0),
            (Stalk(Side::Left, false), 26.0),
            (Relay(Side::Left, true, 0), 27.0),
            (Relay(Side::Left, false, 1), 26.0),
            (Relay(Side::Left, true, MOST), 27.0),
            (Relay(Side::Left, false, MOST), 26.0),
            (lid(false, Swing::Opens), 26.0),
            (lid(true, Swing::Opens), 26.0),
            (lid(false, Swing::Up), 27.0),
            (lid(true, Swing::Up), 29.0),
            (lid(false, Swing::Shuts), 31.0),
            (lid(true, Swing::Shuts), 34.8),
            (Window(Side::Left, Pane::Goes), 27.0),
            (Window(Side::Left, Pane::Up), 28.0),
            (Window(Side::Left, Pane::Down), 28.0),
            (Roof(Fold::Begins), 28.0),
            (Lands(0), 25.4),
            (Lands(MOST), 31.5),
            (Roof(Fold::Down), 35.8),
            (Roof(Fold::Up), 31.8),
        ] {
            let [left, right] = pad.strong(what);
            println!("{what:?}: {left:.1} dB left, {right:.1} right");
            if (left - is).abs() > 0.6 {
                far.push(format!("{what:?}: {left:.1}, not {is}"));
            }
            // An effect in one hand is weak in the other one.
            let one = matches!(what, Lamps(_) | Stalk(..) | Relay(..) | Window(..));
            assert!(if one { right < left - 9.0 } else { (right - left).abs() < 3.0 }, "{what:?}: {left:.1} {right:.1}");
        }
        assert!(far.is_empty(), "{}", far.join("; "));
    }

    fn door(leaf: Leaf, does: Stop, fast: u8) -> Does {
        Door { leaf, does, side: Side::Right, fast, near: STEPS }
    }

    /// Levels of building doors in the nearer hand (dB above the perception threshold) at the lowest and at the highest
    /// speed: 25 and more for each event, more for a heavier or a faster door, and little in the other hand.
    #[test]
    fn a_door_of_a_building_is_as_strong_as_its_weight_and_speed() {
        let mut pad = Pad::new();
        let mut far = vec![];
        for (leaf, does, is) in [
            (Leaf::Hinged, Stop::Opens, [25.0, 27.5]),
            (Leaf::Hinged, Stop::Shuts, [28.0, 30.0]),
            (Leaf::Hinged, Stop::Ends, [25.5, 30.0]),
            (Leaf::Sliding, Stop::Shuts, [27.0, 31.0]),
            (Leaf::Sliding, Stop::Ends, [27.0, 31.0]),
            (Leaf::Heavy, Stop::Opens, [26.0, 28.0]),
            (Leaf::Heavy, Stop::Shuts, [29.0, 33.0]),
            (Leaf::Heavy, Stop::Ends, [28.0, 32.0]),
        ] {
            for (fast, is) in [0, STEPS].into_iter().zip(is) {
                let [left, right] = pad.strong(door(leaf, does, fast));
                println!("{leaf:?} {does:?} at {fast}: {right:.1} dB, {left:.1} in the other hand");
                if (right - is).abs() > 0.6 {
                    far.push(format!("{leaf:?} {does:?} at {fast}: {right:.1}, not {is}"));
                }
                assert!(left < right - 9.0);
            }
        }
        // One that is kicked in: the same in both hands.
        let [left, right] = pad.strong(door(Leaf::Hinged, Stop::Breaks, STEPS));
        println!("a door that breaks: {left:.1} and {right:.1} dB");
        assert!((44.0..47.0).contains(&left) && (left - right).abs() < 0.5);
        assert!(far.is_empty(), "{}", far.join("; "));
    }

    /// One short contact at [`LATE`] after the event. The lock follows the frame within 10 ms, that of a gate within 30
    /// ms.
    #[test]
    fn a_door_of_a_building_is_one_short_contact() {
        let mut pad = Pad::new();
        for (leaf, does, long) in [
            (Leaf::Hinged, Stop::Opens, 10.0..20.0),
            (Leaf::Hinged, Stop::Shuts, 15.0..30.0),
            (Leaf::Hinged, Stop::Ends, 15.0..30.0),
            (Leaf::Sliding, Stop::Shuts, 14.0..26.0),
            (Leaf::Sliding, Stop::Ends, 14.0..26.0),
            (Leaf::Heavy, Stop::Shuts, 30.0..55.0),
            (Leaf::Heavy, Stop::Ends, 30.0..55.0),
        ] {
            for fast in [0, 4, STEPS] {
                let of = hand(&pad.feels(door(leaf, does, fast)), 1);
                let [from, to] = from_to(&of);
                assert!((from - LATE as f32 / 48.0).abs() < 1.5 && long.contains(&(to - from)), "{leaf:?} {does:?}: {from} to {to} ms");
            }
        }
        // An event at an earlier frame of the title's mixer.
        does_at(door(Leaf::Sliding, Stop::Shuts, 3), now() - 1600);
        let [from, _] = from_to(&hand(&pad.with(70, ALL, |_| 0.0, &[]), 1));
        assert!((from - (LATE - 1600) as f32 / 48.0).abs() < 1.5, "{from} ms");
        // By proximity: the lowest step in use has 7 dB less than the highest.
        let mut near = |near| pad.strong(Door { leaf: Leaf::Sliding, does: Stop::Ends, side: Side::Left, fast: 3, near })[0];
        let [here, away] = [near(STEPS), near(3)];
        assert!((here - away - 7.4).abs() < 0.6 && away > 20.5, "{here} {away}");
    }

    /// No effect where the title plays its own sound of the door.
    #[test]
    fn a_door_of_a_building_is_left_to_the_titles_own_sound() {
        let mut pad = Pad::new();
        let what = door(Leaf::Hinged, Stop::Shuts, 3);
        for (i, (bank, later, ours)) in [(255, -7200i64, true), (255, -2400, false), (450, 1500, false), (40, 0, true), (450, 9000, true)].into_iter().enumerate() {
            does(what);
            let at = now() as i64 + later;
            let plays = || heard::plays(ID + 40 + i as u16, What::Bank(bank), 1, [0.1; 2], at as u64, || (Kind::Doors, 200.0));
            let mut of = Vec::new();
            for n in 0..70 {
                if n as i64 == (later.max(0) + 255) / 256 {
                    plays();
                }
                of.extend(pad.with(1, ALL, |_| 0.0, &[]));
            }
            assert_eq!(top(&hand(&of, 1)) > 0.05, ours, "{bank} {later}");
            assert_eq!(pad.fittings.told().unwrap().contains("1 left to the game's own sound"), !ours, "{bank} {later}");
        }
    }

    /// Sounds of building doors: when each begins (s), its bank and its loudness; `event`: an event at a time (s); `near`: a locked
    /// door is in reach. Returns the signal at the actuators, the number of contacts without an event, and the first and the last
    /// time at which the title's copies are muted (s).
    fn sounds(all: &[(f32, u32, f32)], event: Option<(f32, Does)>, near: bool) -> (Vec<[f32; 2]>, u32, Option<[f32; 2]>) {
        use super::super::ahead::{self, tests::{Player, title}};
        use super::super::things::tests::{THINGS, sound};
        let _title = title();
        super::super::latency::reset(60.0);
        [&KICKED, &LOCKED].iter().for_each(|x| x.store(0, Relaxed));
        let mut fittings = Fittings::new(5);
        for _ in 0..400 {
            ahead::frame([0, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
        }
        let mut plays: Vec<_> = all.iter().enumerate().map(|(i, (at, bank, loud))| (*at, Player::one(20 + i as u16, What::Bank(*bank), sound(0.4, |t, d| THINGS[2].1(t, d))), *loud)).collect();
        let (from, mut fed, mut event, mut out, mut muted) = (RING.got(), RING.got(), event, Vec::new(), None);
        while RING.got() < from + 115_200 {
            let t = (RING.got() - from) as f32 / RATE;
            if near {
                locked();
            }
            if let Some((_, what)) = event.take_if(|e| t >= e.0) {
                does(what);
            }
            for (i, (begins, player, loud)) in plays.iter_mut().enumerate() {
                if t >= *begins && player.frame([*loud; 2]) {
                    ahead::on_pad(20 + i as u16);
                }
            }
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            while fed + 912 <= RING.got() {
                let mut block = [[0.0; 2]; 480];
                fittings.hears(fed, &block, 0.0, ALL);
                fittings.add(&mut block);
                out.extend(block.map(|x| x.map(|x| x * LOUDER)));
                fed += 480;
            }
            let is: Vec<bool> = OF_DOORS.iter().map(|what| instead(*what)).collect();
            assert!(is.iter().all(|x| *x == kicked()) && instead(SHUTTER) == (fed > from));
            if kicked() {
                muted = Some([muted.map_or(t, |m: [f32; 2]| m[0]), t]);
            }
        }
        fittings.hears(fed, &[[0.0; 2]; 480], 0.0, None);
        ahead::frame([0, 0, 0], true);
        assert!(!instead(SHUTTER) && !kicked() && out.iter().flatten().all(|x| x.abs() < 1.0));
        (out, fittings.only, muted)
    }

    /// The title's sounds of a door are muted only from a kick on, for 1.2 s, and the kick is one blow. Those of an ordinary door,
    /// also of a locked one that is tried, are played by the title, and have no contact here.
    #[test]
    fn a_door_that_is_kicked_has_one_blow_and_an_ordinary_one_its_own_sounds() {
        let is = |all: &[(f32, u32, f32)], event, near| {
            let (out, only, muted) = sounds(all, event, near);
            let there: Vec<usize> = (0..out.len()).filter(|i| out[*i][0].abs().max(out[*i][1].abs()) > 0.005).collect();
            let [from, to] = [there.first(), there.last()].map(|i| i.map_or(f32::NAN, |i| *i as f32 / 48.0));
            (if there.is_empty() { 0.0 } else { felt::best(&out) }, from, to - from, only, muted)
        };
        let of = |loud: f32| [(0.500, 450, 0.06), (0.516, 450, loud), (0.516, 255, 0.13), (0.516, 257, 0.16), (0.70, 450, 0.10), (0.82, 255, 0.03)];
        let long = |muted: Option<[f32; 2]>, from: f32| muted.is_some_and(|m| (m[0] - from).abs() < 0.04 && (1.15..1.25).contains(&(m[1] - m[0])));
        // A door that holds: loud, or not so loud with a locked door in reach.
        for (name, loud, near, level) in [("a loud kick", 0.75, false, 43.0..46.5), ("a kick", 0.20, true, 36.0..42.0)] {
            let kick = is(&of(loud), None, near);
            println!("{name}: {kick:.1?}");
            assert!(level.contains(&kick.0) && (480.0..530.0).contains(&kick.1) && kick.2 < 60.0 && kick.3 == 1 && long(kick.4, 0.52));
        }
        // It breaks: the event comes before the sounds.
        let breaks = is(&of(0.75), Some((0.44, door(Leaf::Hinged, Stop::Breaks, STEPS))), true);
        println!("a kick that breaks it: {breaks:.1?}");
        assert!((44.0..47.0).contains(&breaks.0) && (470.0..520.0).contains(&breaks.1) && breaks.2 < 80.0 && breaks.3 == 0 && long(breaks.4, 0.44));
        // Opened by hand or by walking through it.
        for fast in [0, STEPS] {
            let opens = is(&[(0.52, 450, 0.17), (0.54, 1610, 0.30), (0.75, 1610, 0.30)], Some((0.44, door(Leaf::Hinged, Stop::Opens, fast))), false);
            println!("opened: {opens:.1?}");
            assert!((24.0..28.5).contains(&opens.0) && opens.2 < 20.0 && opens.3 == 0 && opens.4.is_none());
        }
        // Without an event: the sound of any door, and the handle of a locked one.
        assert!([(0.17, false), (0.09, true)].iter().all(|(loud, near)| { let is = is(&[(0.5, 450, *loud)], None, *near); is.0 == 0.0 && is.3 == 0 && is.4.is_none() }));
        // A shutter that starts to move.
        let shutter = is(&[(0.5, 444, 0.23)], None, false);
        assert!((26.0..32.0).contains(&shutter.0) && shutter.2 < 45.0 && shutter.3 == 1 && shutter.4.is_none());
    }

    /// One short click for the switch, two for the full beam, and no two of them identical.
    #[test]
    fn the_front_lights_are_one_short_click_each_and_no_two_are_alike() {
        let mut pad = Pad::new();
        let long = |pad: &mut Pad, what| {
            let of = hand(&pad.feels(what), 0);
            let [from, to] = from_to(&of);
            assert!((from - LATE as f32 / 48.0).abs() < 1.5, "{what:?}: after {from} ms");
            to - from
        };
        for _ in 0..12 {
            for to in [Beam::Off, Beam::Auto, Beam::Dipped] {
                assert!((7.0..19.0).contains(&long(&mut pad, Lamps(to))), "{to:?}");
            }
            for to in [Beam::Full, Beam::Back] {
                let long = long(&mut pad, Lamps(to));
                assert!((48.0..62.0).contains(&long), "{to:?}: {long} ms");
            }
        }
        let mut tops = std::collections::HashSet::new();
        for _ in 0..30 {
            tops.insert(top(&hand(&pad.feels(Lamps(Beam::Dipped)), 0)).to_bits());
        }
        assert!(tops.len() > 26);
    }

    /// Two events of one switch, in different frames of the title, give one click, timed by the later one.
    #[test]
    fn a_switch_for_several_lamps_clicks_once() {
        let mut pad = Pad::new();
        for (first, then) in [(Stalk(Side::Left, true), Stalk(Side::Both, true)), (Lamps(Beam::Dipped), Lamps(Beam::Full)), (Window(Side::Left, Pane::Goes), Window(Side::Both, Pane::Goes))] {
            does(first);
            let mut of = pad.with(6, ALL, |_| 0.0, &[]);
            does(then);
            of.extend(pad.with(40, ALL, |_| 0.0, &[]));
            assert_eq!(pad.came(), format!("{} 1x", NAMES[then.whose()]));
            assert!((from_to(&hand(&of, 0))[0] - (LATE as f32 / 48.0 + 32.0)).abs() < 1.5, "{first:?}, {then:?}: by the last one");
        }
        // The end of a pane's movement does not replace the click of its switch.
        does(Window(Side::Left, Pane::Goes));
        does(Window(Side::Left, Pane::Up));
        pad.with(40, ALL, |_| 0.0, &[]);
        assert_eq!(pad.came(), "windows and roof 2x");
    }

    /// In the hand of its side, stronger when the lamps are lit than when they go dark, for as long as the signal is on.
    #[test]
    fn the_relay_ticks_in_its_hand_as_long_as_it_blinks() {
        let mut pad = Pad::new();
        let mut each = vec![];
        for nth in 0..=MOST {
            let of = pad.feels(Relay(Side::Right, nth % 2 == 1, nth));
            let [left, right] = [0, 1].map(|i| hand(&of, i));
            let [from, to] = from_to(&right);
            assert!(top(&left) < 0.3 * top(&right) && (from - LATE as f32 / 48.0).abs() < 1.0 && to - from < 12.5, "{nth}: {from} to {to} ms");
            each.push(top(&right));
        }
        assert!(each[1] > 1.1 * each[0] && each[3] > 0.9 * each[1], "the first two beats: {each:.3?}");
        assert!(each[7] > 0.85 * each[1] && each[15] > 0.85 * each[1], "{each:.3?}");
        // Other effects are not attenuated by the relay, but by the click of a switch.
        does(Relay(Side::Both, true, 0));
        let mut most = 0.0f32;
        for _ in 0..40 {
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            pad.fittings.hears(RING.got() - (LAG * FRAME) as u64, &[[0.0; 2]; FRAME], 0.0, ALL);
            most = most.max(pad.fittings.add(&mut [[0.0; 2]; FRAME]));
        }
        assert_eq!(most, 0.0);
        does(Stalk(Side::Both, true));
        for _ in 0..40 {
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            pad.fittings.hears(RING.got() - (LAG * FRAME) as u64, &[[0.0; 2]; FRAME], 0.0, ALL);
            most = most.max(pad.fittings.add(&mut [[0.0; 2]; FRAME]));
        }
        assert!(most * LOUDER > 0.05, "{most}");
    }

    /// The handbrake: five clicks of a ratchet, rising a little, and a stop that is 8 dB stronger and pushes the shell; one
    /// knock as it is let go. In the right hand, 6 dB weaker in the left one. Levels as in the test above.
    #[test]
    fn the_handbrake_is_a_ratchet_with_a_stop() {
        let mut pad = Pad::new();
        const TIMES: usize = 24;
        // The mean of the five clicks and of the stop.
        let mut mean = [0.0f32; 6];
        for _ in 0..TIMES {
            let of = pad.feels(Handbrake(Lever::Pulled));
            let [left, right] = [0, 1].map(|i| hand(&of, i));
            let [from, to] = from_to(&right);
            assert!(from.abs() < 1.5 && (125.0..165.0).contains(&(to - from)), "{from} to {to} ms");
            // Highest level around the time of each click and of the stop (ms), and the lowest one between the clicks.
            let level = |of: &[f32], at: f32| {
                let start = from + (LAG - 1) as f32 * 256.0 / 48.0 + at;
                felt::levels(of, 3)[start as usize..(start + 14.0) as usize].iter().copied().fold(f32::MIN, f32::max)
            };
            let each: [f32; 6] = std::array::from_fn(|n| level(&right, if n < 5 { n as f32 * 24.0 } else { 118.0 }));
            mean.iter_mut().zip(each).for_each(|(mean, is)| *mean += is / TIMES as f32);
            assert!(each[5] > each[..5].iter().copied().fold(f32::MIN, f32::max) + 2.0, "{each:.1?}");
            assert!((level(&left, 118.0) - each[5] + 6.0).abs() < 1.0);
        }
        println!("clicks {:.1?}, stop {:.1} dB", &mean[..5], mean[5]);
        assert!(mean[..5].iter().all(|l| (28.5..33.5).contains(l)) && mean[4] > mean[0] + 0.8 && (38.0..42.5).contains(&mean[5]), "{mean:.1?}");
        for (what, is, long) in [(Lever::Again, 42.0, 25.0..50.0), (Lever::Released, 36.5, 25.0..50.0)] {
            let [left, right] = pad.strong(Handbrake(what));
            let [from, to] = from_to(&hand(&pad.feels(Handbrake(what)), 1));
            println!("{what:?}: {left:.1} dB left, {right:.1} right, {:.1} ms", to - from);
            assert!((right - is).abs() < 2.0 && (right - left - 6.0).abs() < 1.0 && long.contains(&(to - from)), "{what:?}: {left:.1}, {right:.1} dB, {from} to {to} ms");
        }
        // Let go after 60 ms: the rest of the ratchet is left out.
        does(Handbrake(Lever::Pulled));
        let mut of = pad.with(11, ALL, |_| 0.0, &[]);
        does(Handbrake(Lever::Released));
        of.extend(pad.with(40, ALL, |_| 0.0, &[]));
        let [from, to] = from_to(&hand(&of, 1));
        assert!((68.0..95.0).contains(&(to - from)), "{from} to {to} ms");
        // Switched off: nothing.
        does(Handbrake(Lever::Pulled));
        let mut shares = [1.0; SHARES];
        shares[Handbrake(Lever::Pulled).whose()] = 0.0;
        assert_eq!(top(pad.with(40, Some(shares), |_| 0.0, &[]).as_flattened()), 0.0);
    }

    /// First the seal, then the lock. The bonnet is lighter than the boot, the tailgate of a lorry heavier.
    #[test]
    fn a_lid_falls_into_its_seal_and_then_its_lock_snaps() {
        let mut pad = Pad::new();
        for boot in [false, true] {
            for _ in 0..12 {
                let of = hand(&pad.feels(lid(boot, Swing::Shuts)), 0);
                let [from, to] = from_to(&of);
                assert!((from - (LATE + NONE) as f32 / 48.0).abs() < 1.5 && (36.0..105.0).contains(&(to - from)), "{boot}: {from} to {to} ms");
                // The steepest change from sample to sample distinguishes the lock from the seal.
                let first = ((from + (LAG - 1) as f32 * 256.0 / 48.0) * 48.0) as usize;
                let edge = |ms: std::ops::Range<usize>| of[first + ms.start * 48..first + ms.end * 48].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
                let lock = if boot { 22..32 } else { 15..25 };
                assert!(edge(lock) > 1.3 * edge(0..10), "{boot}");
            }
        }
        let mut strong = |boot, size| pad.strong(Lid { boot, does: Swing::Shuts, near: MOST, size })[0];
        let [bonnet, boot, small, lorry] = [strong(false, 1), strong(true, 1), strong(true, 0), strong(true, 3)];
        assert!(boot > bonnet + 1.5 && small < boot - 0.7 && lorry > boot + 1.0, "{bonnet} {boot} {small} {lorry}");
        // A lid at some distance.
        let mut near = |near| pad.strong(Lid { boot: true, does: Swing::Shuts, near, size: 1 })[0];
        let [here, there, away] = [near(MOST), near(6), near(0)];
        assert!(there < here - 6.0 && there > 12.0 && away < -50.0, "{here} {there} {away}");
    }

    /// The effect starts at the peak of the title's own sound, or shortly after [`LATE`] if there is none.
    #[test]
    fn a_lid_comes_with_the_titles_own() {
        let mut pad = Pad::new();
        let ms = |frames: usize| frames as f32 * 256.0 / 48.0;
        for (begins, strikes) in [(4, 3), (8, 6), (15, 2), (0, 11)] {
            does(lid(true, Swing::Shuts));
            let is = from_to(&hand(&pad.with(70, ALL, |_| 0.0, &[(begins, strikes, 0.1)]), 0))[0];
            assert!((is - ms(begins + strikes)).abs() < 1.5, "{begins}, {strikes}: at {is} ms");
            assert_eq!(pad.came(), "lids 1x");
            pad.with(80, ALL, |_| 0.0, &[]);
        }
        // A creak that peaks long before the event is ignored. A quiet sound just before it may start the effect early,
        // but not late.
        for others in [(2, 4, 0.3), (18, 1, 0.02)] {
            pad.with(20, ALL, |_| 0.0, &[others]);
            does(lid(true, Swing::Shuts));
            let is = from_to(&hand(&pad.with(70, ALL, |_| 0.0, &[(300, 0, 0.0), (6, 4, 0.12)]), 0))[0];
            assert!((is - ms(10)).abs() < 1.5 || others.2 < 0.1 && is < ms(10) + 1.5, "{others:?}: at {is} ms");
            pad.with(120, ALL, |_| 0.0, &[]);
        }
        // The event is detected after the peak: the effect starts at once.
        pad.with(12, ALL, |_| 0.0, &[(0, 5, 0.1)]);
        does(lid(false, Swing::Shuts));
        let is = from_to(&hand(&pad.with(40, ALL, |_| 0.0, &[]), 0))[0];
        assert!(is < 1.0, "{is} ms");
        pad.with(120, ALL, |_| 0.0, &[]);
        // A sound whose peak is not detected, beginning early and late; and a lid without a sound, long after that of
        // another one.
        for (begins, is_at) in [(0, STRIKES as f32 / 48.0), (17, LATEST as f32 / 48.0)] {
            does(lid(false, Swing::Shuts));
            let is = from_to(&hand(&pad.with(70, ALL, |_| 0.0, &[(begins, 60, 0.1)]), 0))[0];
            assert!((is - is_at).abs() < 1.5, "{is} ms, not {is_at}");
            pad.with(120, ALL, |_| 0.0, &[]);
        }
        let is = from_to(&hand(&pad.feels(lid(false, Swing::Opens)), 0))[0];
        assert!((is - (LATE + NONE) as f32 / 48.0).abs() < 1.5, "{is} ms");
    }

    /// The diagnostic output names the loudest sounds of the title around an event, and no others.
    #[test]
    fn the_log_names_the_titles_sounds_around_an_event() {
        let mut pad = Pad::new();
        let what = Window(Side::Left, Pane::Up);
        let mut reader = Reader::new();
        let at = RING.got();
        for (i, (later, loud)) in [(-9000i64, 0.9f32), (-240, 0.05), (480, 0.2), (960, 0.01), (1440, 0.02), (2400, 0.3), (15_000, 0.8)].into_iter().enumerate() {
            heard::plays(ID + 20 + i as u16, What::Bank(900 + i as u32), 3, [loud; 2], (at as i64 + later) as u64, || (Kind::Other, 200.0));
        }
        pad.fittings.sounds.iter_mut().zip(&mut reader).for_each(|(to, s)| *to = Some(s));
        pad.fittings.looks[2] = Some(Told { what, at });
        pad.fittings.looks_about();
        assert_eq!(pad.fittings.told(), None, "not over yet");
        (0..60).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
        pad.fittings.looks_about();
        let told = pad.fittings.told().unwrap();
        assert!(told.starts_with("fittings: Window(Left, Up) with "), "{told}");
        assert!(["Bank(902) no 3 +10 ms 0.200", "Bank(905) no 3 +50 ms 0.300", "Bank(901) no 3 -5 ms 0.050", "Bank(904) no 3 +30 ms 0.020"].iter().all(|s| told.contains(s)), "{told}");
        assert!(!told.contains("900") && !told.contains("906") && !told.contains("903"), "{told}");
        pad.fittings.looks[0] = Some(Told { what: Hides, at: 1 });
        pad.fittings.looks_about();
        assert_eq!(pad.fittings.told().unwrap(), "fittings: Hides with nothing of the game's");
    }

    /// First two latches; then the parts that come to rest, stronger after a longer travel; and at the end an impact
    /// and the locks.
    #[test]
    fn a_roof_is_latches_joints_and_a_lid_and_nothing_between() {
        let mut pad = Pad::new();
        for _ in 0..12 {
            let of = pad.feels(Roof(Fold::Begins));
            let first = (from_to(&hand(&of, 0))[0] * 48.0) as usize + (LAG - 1) * FRAME;
            let part = |ms: std::ops::Range<usize>| [0, 1].map(|i| top(&hand(&of[first + 48 * ms.start..first + 48 * ms.end], i)));
            let ([one, far], [away, other], between) = (part(0..30), part(60..110), part(32..56));
            assert!(one > 1.5 * far && other > 1.5 * away && between[0].max(between[1]) < 0.002, "one after the other: {one} {far}, {away} {other}");
        }
        let far: Vec<f32> = [0, 5, 10, MOST].iter().map(|f| pad.strong(Lands(*f))[0]).collect();
        assert!(far.windows(2).all(|w| w[1] > w[0] + 0.8), "{far:.1?}");
        let of = hand(&pad.feels(Roof(Fold::Up)), 0);
        let [from, to] = from_to(&of);
        assert!((185.0..230.0).contains(&(to - from)), "{from} to {to} ms");
        // Nothing between the impact and the locks.
        let first = ((from + (LAG - 1) as f32 * 256.0 / 48.0) * 48.0) as usize;
        assert!(top(&of[first + 40 * 48..first + 98 * 48]) < 0.002);
    }

    #[test]
    fn each_event_follows_its_own_strength_and_can_be_disabled() {
        let mut pad = Pad::new();
        let each = [Stalk(Side::Left, true), lid(true, Swing::Shuts), Window(Side::Left, Pane::Up), Handbrake(Lever::Pulled), Door { leaf: Leaf::Sliding, does: Stop::Ends, side: Side::Left, fast: 3, near: STEPS }];
        for (i, what) in each.into_iter().enumerate() {
            let mut felt = |shares: Option<[f32; SHARES]>| { does(what); top(&hand(&pad.with(70, shares, |_| 0.0, &[]), 0)) };
            let mut only = [0.0; SHARES];
            only[i] = 1.0;
            let (usual, twice, off, older) = (felt(Some(only)), felt(Some([2.0; SHARES])), felt(Some(only.map(|x| 1.0 - x))), felt(None));
            assert!(usual > 0.05 && twice > 1.5 * usual && off == 0.0 && older == 0.0, "{what:?}: {usual} {twice} {off} {older}");
        }
        assert_eq!(told(), [], "nothing waits for the feel to change");
    }

    /// A switch has no effect beside a gunshot, a relay tick none beside an impact; a lid always has its effect.
    #[test]
    fn what_is_small_is_not_there_beside_something_stronger() {
        let mut pad = Pad::new();
        for (what, title, comes) in [
            (Stalk(Side::Left, true), 0.25, true),
            (Stalk(Side::Left, true), 0.7, false),
            (Relay(Side::Left, true, 0), 0.10, true),
            (Relay(Side::Left, true, 0), 0.4, false),
            (lid(true, Swing::Shuts), 1.0, true),
            (Lands(4), 1.0, true),
        ] {
            does(what);
            assert_eq!(top(&hand(&pad.with(70, ALL, |_| title, &[]), 0)) > 0.0, comes, "{what:?} beside {title}");
        }
        // No relay tick during another effect of this module.
        pad.fittings.told();
        does(lid(true, Swing::Shuts));
        pad.with(12, ALL, |_| 0.0, &[]);
        does(Relay(Side::Left, true, 0));
        pad.with(70, ALL, |_| 0.0, &[]);
        assert_eq!(pad.came(), "lids 1x");
    }
}
