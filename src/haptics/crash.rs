//! Crashes. The title uses one sound for every crash: a single tone with falling pitch over a third of a second, which
//! reaches the limiter each time. The effect of the mod depends on the severity and on the object:
//!
//! - Metal (another vehicle, a fence) deforms: a sharp click with a low, heavy pulse, then irregular low pulses for up
//!   to half a second with bright clicks on top of them, and some falling debris.
//! - A wall, a rock or a tree does not yield: the entire impact at once, up to two rebounds, then silence.
//!
//! What follows the blow is rendered from the title's own sounds of the impact, if they are usable (debris.rs), and only
//! generated otherwise.
//!
//! Both start with the same kind of edge at 140 to 190 Hz, which is noticed in both hands at any speed from 2 m/s on.
//!
//! The strong components lie between 52 and 72 Hz, the only range in which the actuators produce much force (grain.rs).
//! They are not perceived as a boom because of the form of the effect: a sharp onset, irregular intervals, and
//! variation from one crash to the next.
//!
//! A crash is detected from two sources:
//!
//! - The script (src/wheels.rs) reports sudden changes of the vehicle's velocity, and whether it touched something.
//!   This report comes at once and is a good measure of the severity.
//! - The title's own crash sound as it begins (heard.rs). It has only a few levels of loudness, and follows the change
//!   of velocity by up to 60 ms, in rare cases by 120 ms.
//!
//! A change of velocity with confirmed contact is rendered as an impact, and the sound that follows it does not count as
//! another one. The title plays its loud crash sound about 90 ms after the contact. An impact that is felt noticeably earlier
//! than it is heard is not perceived as the crash, so it is delayed until both arrive together ([`waits`]). By then the whole
//! change of velocity is known as well. Otherwise the sound triggers the effect, after a short wait for the script's report. If that report arrives even later and shows a much harder impact
//! than assumed, a second one is added.
//!
//! Neither source is sufficient for side contact with another vehicle or for roadside objects that are knocked over:
//! the velocity hardly changes, and the title plays its faintest sound. Every new contact (src/touch.rs) and every
//! crash sound at speed that belongs to none therefore produces one distinct impact. The still fainter sounds of an object that
//! tumbles on after it was struck are ignored. Sliding along an object is rendered by haptics/scrape.rs, not as a series of
//! impacts.
//!
//! A jolt from below loads the springs and is left to road.rs, which renders a landing, and on unpaved ground only a hard
//! one. If the title plays its loud crash sound for such a jolt, or if a contact at a side begins with it, the body of
//! the vehicle was struck as well. This is rendered as an impact on any ground.

use super::LOUDER;
use super::grain::{Grains, Shape::*};
use super::rain::{RATE, mix};
use super::tyres::Burst;

/// Number of the title's crash sound (`What::Piece` in heard.rs).
pub(super) const PIECE: u32 = 0x328D_33CF;
/// The title uses the same sound as a hum for sliding tyres. A crash has its full level in the mixer's first frame
/// (measured: 0.023 to 0.98), the hum starts at 0.001; sounds below this level are ignored.
pub(super) const HUMS: f32 = 0.02;

/// Level of the low-frequency pulse for the lightest contact and for the hardest impact (1 = full scale). Above 1 the
/// pulse becomes fuller, not higher (see [`Grains::blend`]).
const HEAVY: [f32; 2] = [0.32, 1.60];
/// Times (s): how long a sound waits for the script's report (one block), the maximum age of a report that is matched
/// with a sound, and how long after the impact a report may still arrive. The first one is real time, all others in this
/// module are game time: in slow motion the same impact is spread over more of the former.
const WAITS: f32 = 0.0095;
const FRESH: f32 = 0.080;
const LATE: f32 = 0.090;
/// Time from a contact until the title's loud crash sound begins (74 to 106 ms in 80% of the contacts with vehicles, measured),
/// until this sound is heard after that, and the longest delay of an impact (s).
const SOUNDS: f32 = 0.087;
const IS_HEARD: f32 = 0.025;
const DELAYS: f32 = 0.070;
/// By how much longer the first impact with an object that breaks off waits for its sound (s): that comes up to 130 ms after the contact.
const LATER: f32 = 0.030;
/// Speed of the game's time from which on impacts are delayed: in slow motion, contact and sound are too far apart.
const PACE: f32 = 0.8;

/// Delay with which an impact that is seen is output, so that it is felt together with its sound (s).
pub(super) fn waits() -> f32 {
    (SOUNDS + IS_HEARD - 0.001 * super::latency::output_ms()).clamp(0.0, DELAYS)
}

/// An impact that has been seen and is rendered after this time (s).
#[derive(Clone, Copy)]
struct Due {
    after: f32,
    hard: f32,
    side: f32,
    met: Met,
    /// Whether it is a new contact, and whether a jolt came with it.
    new: bool,
    jolted: bool,
}

/// Factors for a severity that is derived from the sound alone: without a jolt, and shortly after a jolt that has
/// already been rendered.
const BY_EAR: f32 = 0.78;
const ECHO: f32 = 0.45;
/// An impact with something after its blow: its severity, and the end of the blow (s). debris.rs renders what follows from
/// the title's own sound, if there is one ([`Crash::gives_way`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Follows {
    pub(super) hard: f32,
    pub(super) over: f32,
    /// Its side (-1 to 1).
    pub(super) side: f32,
}
/// An impact is repeated if its severity turns out to be higher by this factor than the one rendered.
const HARDER: f32 = 1.3;
/// Minimum severity of a jolt with confirmed contact that is rendered without waiting for the sound: about 1.2 m/s,
/// more than braking changes between two frames. Then: the time within which the title's sound counts as part of the
/// impact (s), and the factor by which it has to be harder to add another one.
const SURE: f32 = 0.12;
const ITS_OWN: f32 = 0.180;
const FAR: f32 = 1.6;
/// Severity by ear from which the title's sound is that of the vehicle's body. Its levels are either below 0.15 (objects
/// that are knocked over, contact at a side) or above 0.5 (measured).
const BODILY: f32 = 0.30;
/// Severity by ear of a collision, which is always the maximum (measured). A sound between the two that comes without a
/// contact and without a jolt is that of the underside, which strikes the road on a bump: it is rendered as a knock of
/// the road ([`Crash::bottoms`]).
const COLLIDES: f32 = 0.90;
/// Level of the title's sound from which on it is that of an object that is struck: 0.056 to 0.10, at any speed (measured). As
/// the object tumbles over the road and under the vehicle, the title plays the same sound at 0.034 to 0.050. These are no
/// impacts. Where contacts are not reported at all, the object could be one that is struck slowly: the fainter sounds are then
/// ignored only for a time after an impact (s).
const STRUCK: f32 = 0.053;
const LITTERS: f32 = 0.8;
/// Time after an impact within which sounds of the vehicle's body belong to it (s), for the lightest and for the hardest one.
const SETTLES: [f32; 2] = [0.5, 2.0];
/// Severity from which on the title's own sounds of debris are rendered after an impact, and for how long (s).
const SHEDS: (f32, f32) = (0.45, 0.7);
/// Delay of the low-frequency pulse after the click of a bursting tyre and after the rebounds (s). The click is over by
/// then: it is an edge of its own, and the limiter does not reduce it together with the pulse.
const AFTER: f32 = 0.009;
/// Every impact starts with the same kind of edge: two oscillations at 150 to 185 Hz. Level of the edge for the lightest
/// and for the hardest impact; delay of the blow (s), so that the limiter does not reduce the edge together with it; and
/// the share of `side` that is used: the other hand receives 4 dB less at most.
const EDGE: [f32; 2] = [0.26, 0.95];
const LOW: f32 = 0.010;
pub(super) const ASIDE: f32 = 0.45;
/// The blow, which carries the weight of the impact: at the resonance of the actuators, where the same signal moves the
/// shell 2.7 times as much, and stopped at once (`Punch` and `Slam` in grain.rs). What follows it is weaker and starts
/// after a pause, so that it is debris and not another impact. Severity from which on there is one (below it a contact is a
/// knock), from which on it is the longer one, from which on a second one follows (the bumper, then the body), and from
/// which on both are long ones.
const PUNCHES: f32 = 0.10;
const SLAMS: f32 = 0.36;
const TWICE: f32 = 0.60;
const WHOLLY: f32 = 0.80;
/// Frequency of the blow (Hz) for an object that breaks off, and for the lightest and the hardest impact on one that
/// does not; and the factor for a contact at the side.
const THIN: f32 = 68.0;
const BODY: [f32; 2] = [63.0, 57.0];
const BESIDE: f32 = 0.86;
/// The second one: range of the pause before it (s), its frequency relative to the first one, and the range of its level.
const SECOND: ([f32; 2], f32, [f32; 2]) = ([0.008, 0.030], 0.95, [0.72, 1.0]);
/// Pause between the last blow and what follows it (s).
const DIP: f32 = 0.014;
/// The crunch after the blow: the severity from which on there is one; its duration (s) and level at that severity and
/// from 0.35 above it on; the range of its frequencies (Hz); and the oscillations between two pulses.
const CRUNCHES: f32 = 0.20;
const CRUNCH_LONG: [f32; 2] = [0.10, 0.32];
const CRUNCH: [f32; 2] = [0.18, 0.48];
/// Range of the severity over which these two rise.
const CRUNCH_OVER: f32 = 0.55;
const CRUNCH_HZ: [f32; 2] = [104.0, 150.0];
const CRUNCH_NEXT: f32 = 2.6;
/// Level of the sheet metal that deforms after the blow, relative to the impact.
const SHEET: f32 = 0.50;
/// Objects that break off, such as posts, hardly slow the vehicle: level of such an impact relative to one with an object that
/// holds, up to this severity, and the severity from which on there is no difference.
const SNAPS: (f32, f32, f32) = (0.42, 0.62, 0.90);
/// Speed (m/s) above which an unknown object that is struck lightly is one of these.
const SPEEDS: f32 = 6.0;
/// Such an object is one of a row if the last impact with the full level was less than this time ago (s of real time), and so is
/// any other contact without a jolt. Each of them is one short blow with its edge, at these levels in the hands whatever the
/// severity, and in time with the title's sound.
const IN_A_ROW: f32 = 0.40;
const EACH: [f32; 2] = [0.28, 0.225];
/// Level of an impact with an object of plastic, relative to others: it has hardly any weight, and what is felt of it is its sound
/// (contacts.rs).
const PLASTIC: f32 = 0.45;
/// Below this time (s) they would merge into a hum: the ones in between are edges alone, the weaker the sooner they follow.
const APART: f32 = 0.085;
/// Time after an impact (s) within which a new contact belongs to it unless it is harder: the script reports it up to 30 ms after
/// the title's sound. Of several posts in a row, the next one may be touched soon after the sound of the last one.
const BEFORE: f32 = 0.07;
/// Time after the sound of an impact that has already been rendered (s) within which another faint one belongs to it: parts of the
/// same object.
const PARTS: f32 = 0.055;
/// Time constant with which the number and the severity of recent impacts decay (s); and the number above which further
/// ones are rendered as scraping ([`Crash::rasps`]).
const ROW: f32 = 0.45;
const RASPS: f32 = 1.9;
/// Contact that lasts longer than this (s) counts as sliding, and faint sounds are then part of it. For a jolt during
/// such contact: the minimum severity, and the minimum time since the last impact (s), to count as a new impact.
const RUBS: f32 = 0.15;
const PUSHES: f32 = 0.05;
const AGAIN: f32 = 0.30;
/// Below this speed (m/s) the vehicle may rest against something, or push it or be pushed along slowly. Contact is then lost and
/// found again repeatedly, each time with a sound of the title, but it is one impact. A jolt during the contact counts only if it
/// is a clear one ([`SURE`]), and a sound without a new contact and without a jolt only if nothing has been touched for this time
/// (s), and with this severity at most.
const WALKS: f32 = 3.0;
const RESTS: f32 = 0.30;
const LEANS: f32 = 0.28;

/// Severity (0 to 1) from the level of the title's sound.
pub(super) fn by_ear(loud: f32) -> f32 {
    ((loud - 0.035) / 0.915).clamp(0.0, 1.0).powf(0.75)
}

/// Severity from the change of velocity (m/s): 0 up to 0.6 m/s, which cannot be distinguished from a bump in the road;
/// 1 from 14 m/s on, as against a wall.
fn by_speed(change: f32) -> f32 {
    ((change - 0.6) / 13.4).clamp(0.0, 1.0).powf(0.7)
}

/// Severity from both. The jolt has the greater weight: an object that flies off with a loud sound hardly slows the
/// vehicle, and a soft one that stops it is almost silent.
fn by_both(ear: f32, speed: f32) -> f32 {
    (0.25 * ear + 0.75 * speed).max(0.85 * speed)
}

/// Maximum severity of a sound without a jolt while the script reports the jolts of this vehicle: a hard impact would have
/// changed its velocity.
const UNSEEN: f32 = 0.40;

/// Severity from the jolt alone: the average result of [`by_both`] for jolts of this size.
fn by_sight(speed: f32) -> f32 {
    0.09 + 0.91 * speed
}

/// Severity by ear of the title's usual sound for an object that is knocked over, at a level of 0.06.
const POST: f32 = 0.067;

/// Minimum severity of an impact at the speed `fast` (m/s) that is heard but hardly slows the vehicle: a post, a sign,
/// a bin, a young tree. The title plays the same two sounds for all of these, at levels of 0.05 to 0.10.
fn by_pace(fast: f32, ear: f32) -> f32 {
    let pace = ((fast - 6.0) / 29.0).clamp(0.0, 1.0);
    if ear > 0.004 { crate::touch::slow(fast) * mix([0.27, 0.60], pace) * mix([0.90, 1.0], (ear / 0.12).min(1.0)) } else { 0.0 }
}

/// What the vehicle hits.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u32)]
pub(crate) enum Met {
    #[default]
    Unknown,
    /// Yields and deforms: a vehicle, a pole, a fence.
    Metal,
    /// Does not yield: a wall, a rock, a tree.
    Stone,
    /// Breaks off: a post, a sign, a bin. `Wood` is the same for wooden objects: a young tree, a plank fence.
    Thing,
    Wood,
}
use Met::*;

impl Met {
    /// From the number passed on by the script.
    pub(super) fn of(number: u32) -> Self {
        [Unknown, Metal, Stone, Thing, Wood].into_iter().find(|m| *m as u32 == number).unwrap_or_default()
    }
}

/// How the object behaves in an impact.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    BreaksOff,
    Holds,
    Yields,
}

impl Way {
    /// Level of the blow at this severity. The severity is in the length and the number of blows as well.
    fn level(self, hard: f32) -> f32 {
        // The level at the severities 0 and `full`, and the exponent of the course between them. Contacts with vehicles and walls
        // have a wide range: they are frequent, and most of them are light. That of an object that breaks off applies before
        // `SNAPS`.
        let (range, full, bend) = match self {
            BreaksOff => ([0.58, 1.10], 0.60, 0.80),
            Holds => ([0.24, 1.12], 0.72, 1.00),
            Yields => ([0.34, 1.12], 0.95, 1.00),
        };
        mix(range, (hard / full).clamp(0.0, 1.0).powf(bend))
    }
}
use Way::*;

/// Level of the impact with an object that breaks off, relative to one that holds (see [`SNAPS`]).
fn snaps_at(hard: f32) -> f32 {
    let (level, until, from) = SNAPS;
    mix([level, 1.0], ((hard - until) / (from - until)).clamp(0.0, 1.0))
}

/// Sound banks that the title plays when roadside objects are knocked over. These objects are metal.
const MOWN: [u32; 11] = [532, 576, 603, 692, 697, 706, 707, 712, 718, 753, 1500];
/// Maximum age of such a sound at the time of the impact (s).
const WITH: f32 = 0.05;
/// Probability that an unknown object is treated as metal.
const MOSTLY: f32 = 0.7;

/// A crash sound of the title: the severity derived from it, its side, its age (s), and for how long it has been waiting
/// for the script's report (s of real time).
#[derive(Clone, Copy)]
struct Heard {
    ear: f32,
    side: f32,
    ago: f32,
    waited: f32,
}

/// The impact that was rendered, and its severity. `seen`: it was triggered by a jolt or a contact, and its sound is
/// still expected. `lands`: it came from below and was left to road.rs ([`Crash::sits`]).
#[derive(Clone, Copy)]
struct Blow {
    of: Heard,
    hard: f32,
    seen: bool,
    lands: bool,
}

/// The latest jolt of the vehicle: its number, severity and side, whether it came from below, the object hit, whether
/// contact is confirmed, the time since it last increased (s), and the severity rendered so far.
#[derive(Clone, Copy)]
struct Saw {
    n: u32,
    hard: f32,
    side: f32,
    lands: bool,
    met: Met,
    sure: bool,
    ago: f32,
    felt: f32,
}

impl Saw {
    const NONE: Self = Self { n: 0, hard: 0.0, side: 0.0, lands: false, met: Unknown, sure: false, ago: 9.0, felt: 0.0 };
}

impl Saw {
    /// Whether the jolt has a severity that has not been rendered yet.
    fn new(&self) -> bool {
        self.ago < FRESH && self.hard > HARDER * self.felt + 0.03
    }
}

/// A new contact: minimum severity, side, object.
#[derive(Clone, Copy)]
struct Meets {
    least: f32,
    side: f32,
    of: Met,
}

pub(super) struct Crash {
    grains: Grains,
    /// A sound that waits for the script's report; and the last impact, as long as a report or its sound may arrive.
    heard: Option<Heard>,
    blow: Option<Blow>,
    saw: Saw,
    /// The impact that is about to be rendered; and the delay of one that is seen from now on (s, [`waits`]).
    due: Option<Due>,
    pub waits: f32,
    /// The newest contact if it has not been rendered yet, the number of contacts so far, the duration of the present
    /// one (s; None: no contact), the time since the last one (s), and the speed of the vehicle (m/s).
    meets: Option<Meets>,
    met: u32,
    rubs: Option<f32>,
    apart: f32,
    fast: f32,
    /// The last impact from any source: time since then (s), and severity. And the time since the last one with its full level (s
    /// of real time, see [`IN_A_ROW`]).
    struck: (f32, f32),
    beat: f32,
    /// Time since the sound of an impact that had already been rendered (s).
    echo: f32,
    /// Whether that impact is new ([`Self::begun`]), and what follows it; and the time that has to pass before that (s):
    /// until then it is known whether the title's own sound is rendered.
    new: bool,
    follows: Option<Follows>,
    pub holds: f32,
    /// A tree trunk was in front of the vehicle a moment ago: an unknown object that breaks off is taken as wood.
    pub trunk: bool,
    /// An object travels with the vehicle, such as a part of a fence that is pushed along (touch.rs).
    pub carries: bool,
    /// Whether the vehicle strikes objects of plastic at the moment (contacts.rs).
    pub plastic: bool,
    /// Time since the last of the title's sounds in [`MOWN`] (s).
    mown: f32,
    /// Number of recent impacts, and severity of the hardest one; both decay with [`ROW`].
    row: f32,
    last: f32,
    /// Severity of a jolt from below, and of a strike of the underside, which are rendered elsewhere ([`Self::sits`],
    /// [`Self::bottoms`]).
    below: Option<f32>,
    under: Option<f32>,
    /// Strength as configured.
    strong: f32,
    /// For the log summary: the severity of each impact and whether it was on metal, the number of those counted as
    /// scraping; and for diagnostic builds the numbers of lines written so far.
    told: Vec<(f32, bool)>,
    scraped: u32,
    lines: u32,
    out: u32,
}

/// Diagnostic builds only: maximum number of lines in the log for each of the two lists.
const LINES: u32 = 1000;

/// Counts one more line of such a list. Returns whether it is to be written; the log states the end of the list.
fn has_room(lines: &mut u32, of: &str) -> bool {
    if *lines == LINES {
        tracing::info!("crash: further {of} are not listed");
    }
    *lines = (*lines + 1).min(LINES + 1);
    *lines <= LINES
}

impl Crash {
    pub(super) fn new(seed: u64) -> Self {
        Self { grains: Grains::new(seed), heard: None, blow: None, saw: Saw::NONE, due: None, waits: 0.0, meets: None, met: 0, rubs: None, apart: 9.0, fast: 0.0, struck: (9.0, 0.0), beat: 9.0, echo: 9.0, new: false, follows: None, holds: 0.0, trunk: false, carries: false, plastic: false, mown: 9.0, row: 0.0, last: 0.0, below: None, under: None, strong: 0.0, told: Vec::with_capacity(TOLD), scraped: 0, lines: 0, out: 0 }
    }

    /// The title's crash sound has begun, with these levels on the left and on the right in its mix.
    pub(super) fn hears(&mut self, loud: [f32; 2]) {
        let top = loud[0].max(loud[1]);
        if !(top >= HUMS) {
            return;
        }
        // The title mixes it almost centred, as the whole event is ahead of the camera. The small difference still
        // indicates the side.
        let side = (6.0 * (loud[1] - loud[0]) / (loud[0] + loud[1])).clamp(-1.0, 1.0);
        let now = Heard { ear: by_ear(top), side, ago: 0.0, waited: 0.0 };
        // Two sounds at once count as one, the louder one.
        self.heard = Some(match self.heard {
            Some(h) if h.ear >= now.ear => h,
            Some(h) => Heard { ago: h.ago, waited: h.waited, ..now },
            None => now,
        });
    }

    /// A tyre bursts: one bang, followed by two lighter hits of what is left of it on the road. If it comes off its rim, a
    /// hard metallic hit follows. Where the title plays its own sound for it, only the latter is rendered. `strong`:
    /// strength as configured, 1 at 100%.
    pub(super) fn bursts(&mut self, burst: Burst, strong: f32) {
        let (side, g) = (burst.side, &mut self.grains);
        let [a, b, c] = [0.06, 0.06, 0.12].map(|by| g.unlike(by));
        if !burst.own {
            g.strike(0.0, (184.0 * a, Crisp, 0.85 * strong), (60.0 * b, Thud, 0.72 * strong), AFTER, side);
            g.hit(0.082 * c, 104.0 * b, Round, 0.30 * strong, side);
            g.hit(0.158 * c, 92.0 * a, Round, 0.20 * strong, side);
        }
        if burst.rim {
            let after = if burst.own { 0.14 } else { 0.24 } * c;
            g.strike(after, (232.0 * b, Crisp, 0.62 * strong), (98.0 * a, Round, 0.42 * strong), AFTER, side);
            g.hit(after + 0.05 * c, 254.0 * a, Crisp, 0.28 * strong, side);
        }
    }

    /// Another sound of the title has begun, from this bank.
    pub(super) fn rattles(&mut self, bank: u32) {
        if MOWN.contains(&bank) {
            self.mown = 0.0;
        }
    }

    /// The `n`th jolt of the vehicle: a sudden change of its velocity (m/s: to the right, forward, up) on hitting
    /// `met`. `sure`: contact is confirmed. The same jolt may be reported again while it increases.
    pub(super) fn jolts(&mut self, n: u32, change: [f32; 3], met: Met, sure: bool) {
        let [right, ahead, up] = change;
        let flat = right.hypot(ahead);
        let hard = by_speed(flat.hypot(up));
        if n != self.saw.n {
            self.leaves_out();
            self.saw = Saw { n, ..Saw::NONE };
        }
        (self.saw.met, self.saw.sure) = (met, sure);
        if hard > self.saw.hard {
            // An impact on the left pushes the vehicle to the right.
            let side = if flat > 0.3 { (-1.3 * right / flat).clamp(-1.0, 1.0) } else { 0.0 };
            self.saw = Saw { hard, side, lands: up > 1.5 * flat, ago: 0.0, ..self.saw };
        }
    }

    /// Contact state, once per game frame. `n`: number of contacts so far; `least`, `side`, `of`: minimum severity,
    /// side and object of the newest one; `rubs`: whether there is contact now; `fast`: speed of the vehicle (m/s).
    pub(super) fn touches(&mut self, n: u32, least: f32, side: f32, of: Met, rubs: bool, fast: f32) {
        (self.rubs, self.fast) = (if rubs { Some(self.rubs.unwrap_or(0.0)) } else { None }, if fast.is_finite() { fast.abs() } else { 0.0 });
        if n != self.met {
            let least = if least.is_finite() { least } else { 0.0 };
            // An object that breaks off, which may be a part of the map, has the same severity as one that is only heard.
            let least = if matches!(of, Metal | Stone) || self.fast < SPEEDS || least == 0.0 { least } else { least.max(by_pace(self.fast, POST)) };
            (self.met, self.meets, self.rubs) = (n, Some(Meets { least, side, of }), self.rubs.map(|_| 0.0));
        }
    }

    /// Plants give way (leaves.rs): the contact with an object that has only been seen so far, and that did not slow the vehicle down, is no
    /// blow.
    pub(super) fn yields(&mut self) {
        if self.due.is_some_and(|due| !due.jolted && matches!(due.met, Unknown | Thing)) {
            (self.due, self.blow, self.meets) = (None, None, None);
        }
    }

    /// Called once per block of `frames`. `pace`: speed of the game's time relative to the clock. `strong`: strength as
    /// configured, 1 at 100%.
    pub(super) fn turn(&mut self, frames: usize, pace: f32, strong: f32) {
        self.strong = strong;
        if pace < PACE {
            self.waits = 0.0;
        }
        self.looks();
        let real = frames as f32 / RATE;
        let dt = real * pace;
        if let Some(due) = &mut self.due {
            due.after -= real;
            if due.after < 0.5 * real {
                self.comes(0.0);
            }
        }
        self.heard.iter_mut().for_each(|h| h.waited += real);
        (self.struck.0, self.beat, self.echo, self.rubs) = (self.struck.0 + dt, self.beat + real, self.echo + dt, self.rubs.map(|s| s + dt));
        self.apart = if self.rubs.is_some() { 0.0 } else { self.apart + dt };
        let left = (-dt / ROW).exp();
        (self.row, self.last, self.saw.ago, self.mown) = (self.row * left, self.last * left, self.saw.ago + dt, self.mown + dt);
        self.heard.iter_mut().chain(self.blow.iter_mut().map(|b| &mut b.of)).for_each(|h| h.ago += dt);
    }

    /// Decides whether an impact is to be rendered now.
    fn looks(&mut self) {
        let (saw, meets) = (self.saw, self.meets);
        let least = meets.map_or(0.0, |m| m.least);
        // What the jolt is attributed to counts only if it is the harder one: a post is a part of the map as well.
        let of = meets.map_or(saw.met, |m| if m.of == Unknown && by_sight(saw.hard) > m.least { saw.met } else { m.of });
        let rubs = self.rubs.is_some_and(|s| s > RUBS);
        let seen = saw.sure && saw.new() && (saw.hard >= SURE || least > 0.0 || rubs && self.fast > WALKS && saw.hard >= PUSHES && self.struck.0 > AGAIN);
        let side = |h: Heard| if saw.side.abs() < 0.15 { h.side } else { 0.15 * h.side + 0.85 * saw.side };
        // An impact that is still to be rendered becomes as hard as the jolt that is reported meanwhile.
        if let Some(due) = &mut self.due && (saw.sure || due.new) && saw.ago == 0.0 && by_sight(saw.hard) > due.hard {
            due.hard = by_sight(saw.hard);
            if saw.side.abs() >= 0.15 && saw.hard >= SURE {
                due.side = saw.side;
            }
            due.jolted = true;
            self.blow = self.blow.map(|b| Blow { hard: due.hard.max(b.hard), ..b });
            self.saw.felt = saw.hard;
        }
        // From below, and nothing at a side is touched at the same time.
        let lands = saw.lands && meets.is_none();
        // An object that tumbles on, or another part of the one whose sound has just been heard. The former is not the sound that is
        // still expected of an impact, either.
        let tumbles = |h: Heard| h.ear < by_ear(STRUCK) && (self.met != 0 || self.struck.0 < LITTERS);
        // One that is pushed along has the sound of an object that is struck several times per second: only a new contact is an impact.
        let pushed = |h: Heard| self.carries && meets.is_none() && h.ear < BODILY;
        if self.heard.is_some_and(|h| tumbles(h) || pushed(h) || h.ear < BODILY && self.echo < PARTS) && !saw.new() {
            self.heard = None;
            self.scraped += 1;
        }
        if let Some(h) = self.heard && let Some(b) = self.blow.filter(|b| b.seen) {
            let hard = by_both(h.ear, saw.hard);
            self.echo = 0.0;
            if b.lands && h.ear >= BODILY {
                // The body strikes the ground, which does not yield. The horizontal part of such a jolt is small and does
                // not indicate a side. Further sounds belong to this impact.
                (self.heard, self.blow) = (None, Some(Blow { of: Heard { ago: b.of.ago, ..h }, hard, seen: true, lands: false }));
                self.strikes(hard, h.side, false, Stone, false);
                self.tells(h, hard, false);
            } else {
                // The sound of an impact that has already been rendered: only a clear increase since then adds another one. One that is
                // still to be rendered comes with it.
                let waits = self.due.is_some();
                let more = !waits && hard > if saw.new() { HARDER * b.hard + 0.03 } else { FAR * b.hard + 0.05 };
                (self.heard, self.blow) = (None, Some(Blow { of: Heard { ago: b.of.ago, ..h }, hard: hard.max(b.hard), seen: !more, lands: b.lands }));
                if waits {
                    self.comes(if saw.new() { by_sight(saw.hard) } else { 0.0 });
                } else if more {
                    self.strikes(hard, side(h), lands, saw.met, false);
                }
                self.tells(h, if more { hard } else { 0.0 }, more && lands);
            }
            self.saw.felt = saw.hard;
        } else if self.heard.is_none() && self.blow.is_none() && seen {
            // Side contact hardly changes the velocity: the side is then taken from the contact.
            let at = if saw.side.abs() < 0.15 || saw.hard < SURE { meets.map_or(saw.side, |m| m.side) } else { saw.side };
            let (heard, hard) = (Heard { ear: 0.0, side: at, ago: 0.0, waited: 0.0 }, by_sight(saw.hard).max(least));
            (self.blow, self.meets) = (Some(Blow { of: heard, hard, seen: true, lands }), None);
            self.awaits(hard, at, lands, of, meets.is_some());
            self.tells(heard, hard, lands);
            self.saw.felt = saw.hard;
        } else if let Some(h) = self.heard && h.waited >= WAITS && self.is_underside(h) {
            self.heard = None;
            self.under = Some((h.ear - BODILY) / (COLLIDES - BODILY));
            self.tells(h, 0.0, true);
        } else if let Some(h) = self.heard && (saw.new() || h.waited >= WAITS) {
            let hard = match (saw.new(), saw.ago < FRESH) {
                (true, _) => by_both(h.ear, saw.hard),
                (_, true) => ECHO * h.ear,
                _ if saw.n != 0 => (BY_EAR * h.ear).min(if self.fast < WALKS { LEANS } else { UNSEEN }),
                _ => BY_EAR * h.ear,
            };
            // A faint sound is part of sliding contact, or comes from an object that is knocked over, unless it shortly
            // follows a hard impact.
            let alone = !rubs && h.ear < BODILY && self.last < 1.1 * by_pace(self.fast, h.ear);
            let hard = if alone { hard.max(least).max(by_pace(self.fast, h.ear)) } else { hard.max(least) };
            (self.heard, self.meets) = (None, None);
            let rests = self.fast < WALKS && self.apart < RESTS && meets.is_none() && !saw.new();
            if rests || rubs && !seen && hard < 0.15 {
                self.scraped += 1;
                return;
            }
            self.blow = Some(Blow { of: Heard { ago: 0.0, ..h }, hard, seen: false, lands: false });
            let below = saw.new() && lands;
            if below && h.ear >= BODILY {
                self.strikes(hard, h.side, false, Stone, false);
            } else if saw.new() {
                self.strikes(hard, side(h), lands, of, meets.is_some());
            } else {
                self.strikes(hard, meets.map_or(h.side, |m| m.side), false, meets.map_or(Unknown, |m| m.of), meets.is_some());
            }
            self.tells(h, hard, below && h.ear < BODILY);
            self.saw.felt = saw.hard;
        } else if let Some(m) = meets {
            // A new contact that hardly slows the vehicle and has no sound. It is rendered unless a similarly hard
            // impact was rendered a moment ago.
            let had = if self.struck.0 < BEFORE { self.struck.1 } else { 0.0 };
            let had = self.due.map_or(had, |due| due.hard.max(had));
            self.meets = None;
            if m.least > HARDER * had + 0.03 {
                let heard = Heard { ear: 0.0, side: m.side, ago: 0.0, waited: 0.0 };
                self.blow = Some(Blow { of: heard, hard: m.least, seen: true, lands: false });
                self.awaits(m.least, m.side, false, m.of, true);
                self.tells(heard, m.least, false);
                self.saw.felt = saw.hard;
            }
        } else if let Some(b) = self.blow && saw.new() {
            // The impact was harder than assumed: a second one is added.
            let hard = if b.seen { by_sight(saw.hard) } else { by_both(b.of.ear, saw.hard) };
            let more = self.due.is_none() && hard > HARDER * b.hard + 0.03;
            let lands = lands && b.of.ear < BODILY;
            if more {
                // If contact is confirmed now, a loud sound that follows belongs to this impact.
                self.blow = Some(Blow { of: Heard { ago: if saw.sure { 0.0 } else { b.of.ago }, ..b.of }, hard, seen: saw.sure, lands });
                self.strikes(hard, side(b.of), lands, if saw.lands && !lands { Stone } else { saw.met }, false);
            }
            self.tells(b.of, if more { hard } else { 0.0 }, more && lands);
            self.saw.felt = saw.hard;
        }
        self.blow = self.blow.filter(|b| b.of.ago < if b.seen { ITS_OWN } else { LATE });
    }

    /// Whether this sound is that of the underside on the road ([`COLLIDES`]). Only if contacts are reported at all.
    fn is_underside(&self, h: Heard) -> bool {
        let touches = self.met == 0 || self.meets.is_some() || self.rubs.is_some() || self.apart < ITS_OWN;
        (BODILY..COLLIDES).contains(&h.ear) && !touches && !(self.saw.ago < FRESH && self.saw.hard > SURE) && self.fast > WALKS
    }

    /// Diagnostic builds only: logs a jolt for which nothing was rendered, and the reason.
    fn leaves_out(&mut self) {
        let Saw { n, hard, side, lands, met, sure, felt, .. } = self.saw;
        if super::measure::ON && n != 0 && hard > 0.0 && felt == 0.0 && has_room(&mut self.out, "jolts without an effect") {
            let why = if lands { "from below" } else if !sure { "it touched nothing, and nothing was heard" } else { "too little" };
            tracing::info!("crash: nothing made of jolt {n}, {hard:.2}, side {side:.2}, met {met:?}: {why}; {:.1} m/s", self.fast);
        }
    }

    /// Diagnostic builds only: logs the sources of each impact and which of them came first. `left`: it is left to
    /// road.rs.
    fn tells(&mut self, h: Heard, hard: f32, left: bool) {
        if super::measure::ON && has_room(&mut self.lines, "impacts") {
            let Saw { n, hard: speed, side, lands, met, sure, ago, .. } = self.saw;
            let heard = if h.ear > 0.0 { format!("heard {:.0} ms ago as {:.2}, side {:.2}", h.ago * 1000.0, h.ear, h.side) } else { "seen".into() };
            let what = if left { "left to the road," } else { "a blow of" };
            tracing::info!("crash: {what} {hard:.2}; {heard}; jolt {n} {:.0} ms ago of {speed:.2}, side {side:.2}, met {met:?}, touched {sure}, from below {lands}", ago * 1000.0);
        }
    }

    /// Resets the state when the player is no longer in a vehicle. Pulses that are already scheduled play to their end.
    pub(super) fn rests(&mut self) {
        (self.heard, self.blow, self.due, self.saw.ago, self.mown) = (None, None, None, 9.0, 9.0);
        (self.meets, self.rubs, self.apart, self.fast, self.struck, self.beat, self.echo) = (None, None, 9.0, 0.0, (9.0, 0.0), 9.0, 9.0);
    }

    /// Severity (0 to 1) of a jolt from below since the last call that loads the springs only. It is not a crash; road.rs
    /// renders it.
    pub(super) fn sits(&mut self) -> Option<f32> {
        self.below.take()
    }

    /// Severity (0 to 1) of a strike of the underside on the road since the last call. road.rs renders it as a knock.
    pub(super) fn bottoms(&mut self) -> Option<f32> {
        self.under.take()
    }

    /// As [`Self::strikes`], after the delay of an impact that is seen. A contact during this time belongs to it.
    fn awaits(&mut self, hard: f32, side: f32, lands: bool, met: Met, new: bool) {
        if lands || self.waits <= 0.0 {
            return self.strikes(hard, side, lands, met, new);
        }
        let after = self.due.map_or(self.waits + if self.breaks_off(hard, met) { LATER } else { 0.0 }, |due| due.after);
        self.due = Some(Due { after, hard: self.due.map_or(hard, |due| due.hard.max(hard)), side, met, new, jolted: self.saw.new() || self.due.is_some_and(|due| due.jolted) });
        // The controller is at full power by then.
        super::power::full((1000.0 * after) as u32 + 30);
    }

    /// Renders the impact that is due, with this severity at least.
    fn comes(&mut self, least: f32) {
        if let Some(due) = self.due.take() {
            let hard = due.hard.max(least);
            self.strike(hard, due.side, false, due.met, due.new, due.jolted);
            if super::measure::ON && has_room(&mut self.lines, "impacts") {
                tracing::info!("crash: it comes now, {hard:.2}, {:.0} ms before the end of its delay", 1000.0 * due.after.max(0.0));
            }
        }
    }

    /// Renders an impact of severity `hard` on the given side; `lands`: from below; `new`: the start of a contact, which
    /// is an impact of its own even shortly after others.
    fn strikes(&mut self, hard: f32, side: f32, lands: bool, met: Met, new: bool) {
        let jolted = self.saw.new();
        self.strike(hard, side, lands, met, new, jolted);
    }

    /// Whether an impact of this severity is one with an object that is knocked over.
    fn breaks_off(&self, hard: f32, met: Met) -> bool {
        hard < SNAPS.1 && (met == Thing || met == Unknown && self.fast > SPEEDS)
    }

    /// The same; `jolted`: the velocity of the vehicle changed with it.
    fn strike(&mut self, hard: f32, side: f32, lands: bool, met: Met, new: bool, jolted: bool) {
        let strong = self.strong;
        if self.plastic && hard < SNAPS.1 {
            self.strong *= PLASTIC;
        }
        self.renders(hard, side, lands, met, new, jolted);
        self.strong = strong;
    }

    fn renders(&mut self, hard: f32, side: f32, lands: bool, met: Met, new: bool, jolted: bool) {
        if lands {
            self.below = Some(hard);
            return;
        }
        // Impacts of equal severity vary in strength.
        let heavy = mix(HEAVY, hard.clamp(0.0, 1.0).powf(0.85)) * self.grains.unlike(0.12) * self.strong;
        if !(heavy > 0.0) {
            return;
        }
        // At speed, a weak impact on an unknown object means that the object is knocked over. An object that takes most
        // of the speed did not give way.
        let falls = self.breaks_off(hard, met);
        let metal = match met {
            Unknown | Thing => falls || self.mown < WITH || self.grains.dice.roll() < MOSTLY,
            met => met == Metal,
        };
        self.struck = (0.0, hard);
        self.row += 1.0;
        if self.row > RASPS && !falls && !new && (hard < 0.15 || hard < 1.3 * self.last + 0.05) {
            self.scraped += 1;
            return self.rasps(heavy, side, metal);
        }
        if self.told.len() < TOLD {
            self.told.push((hard, metal));
        }
        self.last = self.last.max(hard);
        // Whatever follows, the debris of the previous impact ends.
        (self.new, self.follows) = (true, None);
        super::power::hit(hard);
        let snaps = falls || met == Wood;
        if (snaps || new && !jolted) && hard < SNAPS.1 && self.beat < IN_A_ROW {
            return self.joins(hard, side, met == Wood || met == Unknown && self.trunk);
        }
        self.beat = 0.0;
        // What is left of the previous impact ends here, so that this one stands out.
        self.grains.call_off();
        let more = hard >= CRUNCHES;
        self.follows = more.then_some(Follows { hard, over: 0.0, side: ASIDE * side });
        let over = match met {
            Wood => self.breaks(hard, heavy, side, true),
            _ if falls => self.breaks(hard, heavy, side, met == Unknown && self.trunk),
            _ if metal => self.folds(hard, heavy, side),
            _ => self.stops(hard, heavy, side),
        };
        if more {
            let part = ((hard - CRUNCHES) / CRUNCH_OVER).clamp(0.0, 1.0);
            // An object that does not yield stops the vehicle at once. The rattling of one that breaks off adds to the crunch.
            let long = mix(CRUNCH_LONG, part) * if metal || falls || met == Wood { 1.0 } else { 0.35 };
            let loud = mix(CRUNCH, part) * if snaps { 0.7 * snaps_at(hard) } else { 1.0 };
            self.crunches(over, long, loud * self.strong.min(1.2), side);
        }
    }

    /// Whether an impact has begun since the last call, and what follows its blow: nothing if it is light or one of a row.
    pub(super) fn begun(&mut self) -> Option<Option<Follows>> {
        std::mem::take(&mut self.new).then_some(self.follows)
    }

    /// What was to follow the blow of the last impact, `ago` seconds ago, is left out: debris.rs renders it.
    pub(super) fn gives_way(&mut self, ago: f32) {
        if let Some(follows) = self.follows {
            self.grains.ends(follows.over.max(self.holds) - ago - 0.001);
        }
    }

    /// Share of the title's sounds of debris that is rendered now: after a hard impact, for a moment.
    pub(super) fn sheds(&self) -> f32 {
        let (from, long) = SHEDS;
        if self.struck.1 < from { 0.0 } else { (1.0 - self.struck.0 / long).max(0.0) }
    }

    /// Time since the last impact that was rendered (s), and its severity.
    pub(super) fn ago(&self) -> f32 {
        self.struck.0
    }
    pub(super) fn hard(&self) -> f32 {
        self.struck.1
    }

    /// Whether what follows the last impact, such as parts that fall off, is over.
    pub(super) fn settled(&self) -> bool {
        self.struck.0 > mix(SETTLES, self.struck.1.min(1.0))
    }

    /// The crunch of an impact after its blow, from `from` on for `long` (s): one pulse after another without a gap, of
    /// irregular strength and decaying. Without it an impact is as short as a bump or a gear change, and is taken for one
    /// of these. `loud`: level of the first pulse.
    fn crunches(&mut self, from: f32, long: f32, loud: f32, side: f32) {
        let g = &mut self.grains;
        let mut at = from;
        while at < from + long {
            let hz = mix(CRUNCH_HZ, g.dice.roll());
            let by = loud * mix([1.0, 0.35], (at - from) / long) * mix([0.75, 1.0], g.dice.roll());
            let aside = (ASIDE * side + 0.3 * (g.dice.roll() - 0.5)).clamp(-1.0, 1.0);
            g.hit(at, hz, Heavy, by, aside);
            // The next one begins as this one decays.
            at += CRUNCH_NEXT / hz;
        }
    }

    /// The start of every impact: an edge at the frequency `hz`, and the blow at `low` (Hz); a light contact is a knock at
    /// `light` (Hz) instead. An object that breaks off gives a single, shorter blow. Returns the level of the edge and the time
    /// at which what follows may start (s).
    fn starts(&mut self, hard: f32, hz: f32, [light, low]: [f32; 2], heavy: f32, side: f32, way: Way) -> (f32, f32) {
        // An object that breaks off is weaker as a whole; the lightest contacts are all the same.
        let part = if way == BreaksOff && hard >= PUNCHES { snaps_at(hard) } else { 1.0 };
        let by = mix(EDGE, (hard / 0.5).clamp(0.0, 1.0).sqrt()) * self.grains.unlike(0.05) * (part * self.strong).min(1.05 / EDGE[1]);
        let late = LOW * self.grains.unlike(0.15);
        if hard < PUNCHES {
            self.grains.strike(0.0, (hz, Thud, by), (light, Thud, heavy), late, ASIDE * side);
            return (by, late + 2.2 / light);
        }
        // Side to side the vehicles push each other away: a lighter blow than from the front.
        let beside = side.abs() > 0.5 && hard < TWICE;
        let (thin, level) = (way == BreaksOff, way.level(hard));
        let level = level * if beside { BESIDE } else { 1.0 } * self.grains.unlike(0.08) * (part * self.strong).min(1.3);
        let g = &mut self.grains;
        // The threshold varies, so that equal impacts differ. Of two blows the first one is the longer one: otherwise the
        // impact would begin more weakly than a lighter one, and a contact that follows soon would replace the longer one.
        let [first, second] = match hard {
            _ if thin || hard * g.unlike(0.12) < SLAMS => [Punch, Punch],
            _ if hard < TWICE || hard >= WHOLLY => [Slam, Slam],
            _ => [Slam, Punch],
        };
        g.strike(0.0, (hz, Thud, by), (low, first, level), late, ASIDE * side);
        let mut end = late + first.turns() / low;
        if hard >= TWICE && !thin {
            let (pause, low) = (mix(SECOND.0, g.dice.roll()), low * SECOND.1 * g.unlike(0.05));
            let aside = (0.8 * ASIDE * side + 0.3 * (g.dice.roll() - 0.5)).clamp(-1.0, 1.0);
            let (hz, part) = (hz * g.unlike(0.08), mix(SECOND.2, g.dice.roll()));
            g.strike(end + pause, (hz, Crisp, 0.55 * by), (low, second, level * part), 0.005, aside);
            end += pause + 0.005 + second.turns() / low;
        }
        let over = end + DIP;
        (by, self.follows.as_mut().map_or(over, |follows| { follows.over = over; over.max(self.holds) }))
    }

    /// An object that breaks off, such as a post, a sign or a bin: one distinct impact, then it rattles two or three
    /// times. A wooden one sounds hollow and is followed by a few dry splinters.
    fn breaks(&mut self, hard: f32, heavy: f32, side: f32, wood: bool) -> f32 {
        let [a, b, c] = [0.06, 0.09, 0.04].map(|by| self.grains.unlike(by));
        let (high, low) = if wood { (150.0, mix([102.0, 88.0], hard)) } else { (176.0, mix([90.0, 78.0], hard)) };
        let (edge, over) = self.starts(hard, high * a, [low * b, THIN * c], 0.85 * heavy, side, BreaksOff);
        let g = &mut self.grains;
        let many = if wood { 3 + (1.9 * g.dice.roll()) as usize } else { 2 + (1.6 * g.dice.roll()) as usize };
        let mut at = over;
        for n in 0..many {
            let (hz, by) = (mix(if wood { [184.0, 236.0] } else { [160.0, 200.0] }, g.dice.roll()), mix([0.62, 0.78], g.dice.roll()) * 0.80f32.powi(n as i32) * edge);
            let aside = (0.45 * side + 0.6 * (g.dice.roll() - 0.5)).clamp(-1.0, 1.0);
            g.hit(at, hz, if wood { Crisp } else { Round }, by, aside);
            at += mix(if wood { [0.012, 0.024] } else { [0.020, 0.040] }, g.dice.roll());
        }
        over
    }

    /// One of several objects in a row: its edge and one short blow, or the edge alone in between.
    fn joins(&mut self, hard: f32, side: f32, wood: bool) {
        // The levels are those in the hands: the output is attenuated by the severity (power.rs).
        let [edge, blow] = EACH.map(|by| (by * self.strong / super::power::level(hard)).min(1.0) * self.grains.unlike(0.06));
        let (hz, aside) = (if wood { 150.0 } else { 176.0 } * self.grains.unlike(0.06), ASIDE * side);
        if self.beat < APART {
            self.grains.hit(0.0, hz, Thud, edge * (self.beat / APART).powi(2), aside);
            return;
        }
        self.beat = 0.0;
        self.grains.call_off();
        self.grains.strike(0.0, (hz, Thud, edge), (THIN, Punch, blow), LOW, aside);
    }

    /// An object that does not yield: the entire impact at once, up to two rebounds, then silence.
    fn stops(&mut self, hard: f32, heavy: f32, side: f32) -> f32 {
        let [a, b, c] = [0.06, 0.09, 0.04].map(|by| self.grains.unlike(by));
        let (_, over) = self.starts(hard, mix([168.0, 152.0], hard) * a, [mix([88.0, 76.0], hard) * b, mix(BODY, (hard / 0.6).min(1.0)) * c], heavy, side, Holds);
        let g = &mut self.grains;
        let mut at = over - DIP;
        for part in [0.55, 0.38] {
            if g.dice.roll() > 0.10 + 1.1 * hard {
                break;
            }
            at += mix([0.016, 0.052], g.dice.roll());
            let (hz, by) = (mix([74.0, 98.0], g.dice.roll()), part * g.unlike(0.22) * heavy);
            let (high, aside) = (170.0 * g.unlike(0.12), (0.6 * side + 0.8 * (g.dice.roll() - 0.5)).clamp(-1.0, 1.0));
            g.strike(at, (high, Crisp, 0.6 * by.min(1.0)), (hz, Thud, by), AFTER, aside);
            at += 2.2 / hz;
        }
        over
    }

    /// Metal on metal: a click and the impact, then the sheet metal deforms: low pulses of varying strength at
    /// irregular intervals, many of them with a sharp click on top. The deformation decays in one go, or pauses and
    /// resumes once. It lasts longer the harder the impact is. A hard impact is followed by falling debris.
    fn folds(&mut self, hard: f32, heavy: f32, side: f32) -> f32 {
        let [a, b, c, d] = [0.06, 0.11, 0.04, 0.18].map(|by| self.grains.unlike(by));
        let (edge, over) = self.starts(hard, 178.0 * a, [mix([92.0, 76.0], hard) * b, mix(BODY, (hard / 0.6).min(1.0)) * c], heavy, side, Yields);
        let g = &mut self.grains;
        // A light contact is one dry knock and causes no deformation.
        if hard < 0.14 {
            return over;
        }
        // The sheet metal is weaker than the blow.
        let (heavy, edge) = (SHEET * heavy, SHEET * edge);
        // The panels of a side give way for longer and with a click on each pulse: a single short pulse, even a strong one, is easily
        // missed while driving.
        let beside = side.abs() > 0.5;
        let long = (mix([0.06, 0.42], hard) * d).max(if beside { 0.16 } else { 0.0 });
        let rate = mix([16.0, 34.0], g.dice.roll());
        let anew = (mix([0.30, 0.75], g.dice.roll()) * long, if g.dice.roll() < 0.35 + 0.45 * hard { mix([0.60, 1.10], g.dice.roll()) } else { 0.0 });
        let mut at = over;
        let (end, mut n) = (at + long, 0);
        while at < end {
            let dies = |from: f32| if at >= from { (-(at - from) / (0.55 * long)).exp() } else { 0.0 };
            let by = dies(0.0).max(anew.1 * dies(anew.0)) * mix([0.40, 1.0], g.dice.roll()) * heavy.min(1.55);
            let hz = mix([72.0, 114.0], g.dice.roll().powf(1.5));
            let shape = if g.dice.roll() < 0.60 { Thud } else { Round };
            let aside = (0.55 * side + 1.1 * (g.dice.roll() - 0.5)).clamp(-1.0, 1.0);
            g.hit(at, hz, shape, by, aside);
            // The first two pulses always have a click: without one, a weak pulse is lost in the vibration of the road.
            n += 1;
            if beside || n < 3 || g.dice.roll() < 0.60 {
                let [high, part] = if beside { [[148.0, 204.0], [0.70, 1.0]] } else { [[160.0, 212.0], [0.35, 0.70]] };
                let (late, high, part) = (0.010 * g.dice.roll(), mix(high, g.dice.roll()), mix(part, g.dice.roll()));
                let least = if n < 3 { 0.86 * edge } else { 0.0 };
                g.hit(at + late, high, Crisp, (part * by.min(1.0)).max(least), aside);
            }
            at += (0.35 + 0.65 * g.dice.gap().min(3.0)) / rate;
        }
        if hard < 0.40 {
            return over;
        }
        for _ in 0..2 + (4.5 * hard * g.dice.roll()) as usize {
            let after = end + 0.03 + 0.30 * g.dice.roll();
            let (hz, by) = (mix([126.0, 208.0], g.dice.roll()), mix([0.20, 0.50], g.dice.roll()) * heavy.min(1.0));
            let aside = 2.0 * g.dice.roll() - 1.0;
            g.hit(after, hz, Crisp, by, aside);
        }
        over
    }

    /// One of many impacts in quick succession, from scraping along an object or knocking over a row of them: a few
    /// short pulses, higher on metal.
    fn rasps(&mut self, heavy: f32, side: f32, metal: bool) {
        let g = &mut self.grains;
        let (heavy, high) = (heavy.min(0.75), if metal { 1.12 } else { 0.92 });
        let mut after = 0.014 * g.dice.roll();
        for n in 0..2 + (2.4 * g.dice.roll()) as usize {
            let (hz, by) = (high * mix([108.0, 64.0], g.dice.roll()), mix([0.45, 1.0], g.dice.roll()) * (1.0 - 0.15 * n as f32) * heavy);
            let aside = (0.7 * side + 1.1 * (g.dice.roll() - 0.5)).clamp(-1.0, 1.0);
            g.hit(after, hz, Round, by, aside);
            if g.dice.roll() < 0.5 {
                let hz = high * mix([160.0, 212.0], g.dice.roll());
                g.hit(after, hz, Crisp, 0.6 * by, aside);
            }
            after += mix([0.014, 0.050], g.dice.roll());
        }
    }

    /// Expected level within the next `frames`, at the level of the title's mix (for order.rs).
    pub(super) fn soon(&self, frames: i32) -> f32 {
        self.grains.soon(frames).min(1.0) / LOUDER
    }

    /// Whether a part of an impact is still to be played.
    pub(super) fn lasts(&self) -> bool {
        !self.grains.rests()
    }

    /// Adds the effect to `block`, at the level of the title's mix.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]]) {
        self.grains.blend(block);
    }

    /// Summary for the log since the last call; None: no crash.
    pub(super) fn told(&mut self) -> Option<String> {
        let (each, scraped) = (std::mem::take(&mut self.told), std::mem::take(&mut self.scraped));
        self.told = Vec::with_capacity(TOLD);
        let each: Vec<_> = each.iter().map(|(hard, metal)| format!("{hard:.2}{}", if *metal { "m" } else { "" })).collect();
        (!each.is_empty() || scraped > 0).then(|| format!("crashes {} (0 a touch, 1 all there is; m: metal), {scraped} scraped along", if each.is_empty() { "none".into() } else { each.join(" ") }))
    }
}

/// Maximum number of impacts per log summary.
const TOLD: usize = 12;

#[cfg(test)]
pub(super) mod tests {
    use super::super::grain::{HIGHEST, tests::{between, force}};
    use super::super::shape::{Set, Shape as Whole};
    use crate::touch::Touches;
    use super::*;

    /// Input to a [`Crash`]: the title's sound with its level on each side, or a jolt with its number and the change of
    /// velocity (m/s).
    #[derive(Clone, Copy)]
    pub(crate) enum News {
        Sound(f32, f32),
        Jolt(u32, [f32; 3]),
        Against(u32, [f32; 3], Met),
        /// With confirmed contact.
        Into(u32, [f32; 3], Met),
        Mown,
    }
    use News::*;

    /// `seconds` of output at the actuators, with each input applied at its time (s).
    fn made(crash: &mut Crash, seconds: f32, news: &[(f32, News)]) -> Vec<[f32; 2]> {
        let mut all = vec![[0.0; 2]; (seconds * RATE) as usize];
        for (i, block) in all.chunks_mut(480).enumerate() {
            for (_, n) in news.iter().filter(|n| ((n.0 * 100.0).round() as usize) == i) {
                match *n {
                    Sound(l, r) => crash.hears([l, r]),
                    Jolt(n, by) => crash.jolts(n, by, Metal, false),
                    Against(n, by, met) => crash.jolts(n, by, met, false),
                    Into(n, by, met) => crash.jolts(n, by, met, true),
                    Mown => crash.rattles(718),
                }
            }
            crash.turn(block.len(), 1.0, 1.0);
            crash.add(block);
        }
        all.iter().map(|x| x.map(|x| x * LOUDER)).collect()
    }

    fn top(of: &[[f32; 2]]) -> f32 {
        of.as_flattened().iter().fold(0.0, |a, x| a.max(x.abs()))
    }

    fn strong(of: &[[f32; 2]]) -> f32 {
        of.iter().map(|x| x[0] * x[0] + x[1] * x[1]).sum::<f32>().sqrt()
    }

    /// Duration (ms) from the first to the last sample above a tenth of the peak.
    fn long(of: &[[f32; 2]]) -> f32 {
        let least = 0.1 * top(of);
        let over = |x: &[f32; 2]| x[0].abs().max(x[1].abs()) > least;
        (of.iter().rposition(over).unwrap() - of.iter().position(over).unwrap()) as f32 / 48.0
    }

    /// A crash with this change of velocity, which the script reports 20 ms before the sound.
    fn one(seed: u64, loud: f32, change: [f32; 3]) -> Vec<[f32; 2]> {
        against(Metal, seed, loud, change)
    }

    fn against(met: Met, seed: u64, loud: f32, change: [f32; 3]) -> Vec<[f32; 2]> {
        made(&mut Crash::new(seed), 1.0, &[(0.02, Against(1, change, met)), (0.04, Sound(loud, loud))])
    }

    fn mean(of: impl Fn(u64) -> f32) -> f32 {
        (0..24).map(|s| of(2 * s + 1)).sum::<f32>() / 24.0
    }

    #[test]
    fn a_touch_is_one_short_knock_and_a_car_at_speed_a_crash() {
        for seed in [1, 3, 5, 7, 9] {
            let touch = made(&mut Crash::new(seed), 1.0, &[(0.04, Sound(0.035, 0.035))]);
            assert!((0.45..0.95).contains(&force(&touch, 0)) && long(&touch) < 50.0, "{} m/s2, {} ms", force(&touch, 0), long(&touch));
        }
        // The hardest impact has at least about half the force of the title's tone at full scale (9 m/s², see `force`),
        // and lasts longer than one or two oscillations.
        let car = |s| one(s, 0.95, [0.0, -20.0, 0.0]);
        assert!((4.4..7.5).contains(&mean(|s| force(&car(s), 0))) && mean(|s| top(&car(s))) > 0.95 && mean(|s| long(&car(s))) > 260.0, "{} m/s2, {} ms", mean(|s| force(&car(s), 0)), mean(|s| long(&car(s))));
        // Energy and duration increase with the severity, in distinguishable steps.
        let steps = [1.0, 2.0, 3.5, 6.0, 10.0, 16.0].map(|v| (mean(|s| strong(&one(s, 0.65, [0.0, -v, 0.0]))), mean(|s| long(&one(s, 0.65, [0.0, -v, 0.0])))));
        assert!(steps.windows(2).all(|w| w[1].0 > w[0].0 && w[1].1 > w[0].1) && steps[4].0 > 1.6 * steps[0].0, "{steps:?}");
        // All levels that the title's sound has, from the sound alone.
        let ears = [0.036, 0.06, 0.095, 0.45, 0.65, 0.95].map(|l| mean(|s| strong(&made(&mut Crash::new(s), 1.0, &[(0.04, Sound(l, l))]))));
        assert!(ears.windows(2).all(|w| w[1] > 1.05 * w[0]), "{ears:?}");
    }

    /// The first 100 ms of an impact are not weaker than those of a lighter one on the same object.
    #[test]
    fn a_harder_impact_does_not_begin_more_weakly() {
        for met in [Metal, Stone] {
            let begins = |hard: f32| mean(|s| force(&blocks(&mut Crash::new(s), 15, |c, i| if i == 5 { c.touches(1, hard, 0.0, met, true, 20.0) })[..7200], 0));
            let all = [0.05, 0.12, 0.22, 0.40, 0.55, 0.68, 0.80, 1.0].map(begins);
            assert!(all.windows(2).all(|w| w[1] > 0.97 * w[0]) && all[3] > 1.3 * all[2], "{met:?}: {all:.2?}");
        }
    }

    /// A crash into a wall differs from one into a car, whereas the title plays the same sound for every collision.
    #[test]
    fn a_wall_is_not_a_car() {
        for v in [3.0, 8.0, 20.0] {
            let of = |met| move |s| against(met, s, 0.65, [0.0, -v, 0.0]);
            let [car, wall] = [of(Metal), of(Stone)];
            // The wall has about the same force or more, but is over at once, while the car continues to deform.
            let [of_wall, of_car] = [mean(|s| force(&wall(s), 0)), mean(|s| force(&car(s), 0))];
            assert!((0.9..1.5).contains(&(of_wall / of_car)), "{v}: {of_wall} {of_car}");
            let later = |of: &[[f32; 2]]| strong(&of[1920 + 48 * 300..]) / strong(of);
            assert!(mean(|s| later(&wall(s))) < 0.04 && mean(|s| later(&car(s))) > if v < 5.0 { 0.04 } else { 0.10 }, "{v}: {} {}", mean(|s| later(&wall(s))), mean(|s| later(&car(s))));
            assert!(mean(|s| long(&wall(s))) < 0.75 * mean(|s| long(&car(s))), "{v}: {} {} ms", mean(|s| long(&wall(s))), mean(|s| long(&car(s))));
        }
        // Without any information the object is metal in most cases. Knocked-over objects are always metal.
        let metal = |news: &[(f32, News)]| (0..60).filter(|s| { let mut c = Crash::new(2 * s + 1); made(&mut c, 0.1, news); c.told[0].1 }).count();
        assert!((32..52).contains(&metal(&[(0.02, Sound(0.5, 0.5))])) && metal(&[(0.01, Mown), (0.02, Sound(0.5, 0.5))]) == 60);
    }

    /// The force lies where the actuators are effective. An effect with its energy outside of that range is hardly
    /// perceptible, whatever its level.
    #[test]
    fn the_force_lies_in_the_effective_range_of_the_actuators() {
        for (met, v, least) in [(Metal, 1.0, 0.5), (Metal, 4.0, 2.0), (Metal, 16.0, 4.2), (Stone, 1.0, 0.5), (Stone, 4.0, 2.0), (Stone, 16.0, 4.0)] {
            let of = |s: u64| against(met, 2 * s + 1, 0.65, [0.0, -v, 0.0]);
            assert!(mean(|s| force(&of(s), 0)) > least, "{met:?} {v}: {}", mean(|s| force(&of(s), 0)));
            let all: Vec<f32> = (0..12).flat_map(|s| of(s)[..14_400].to_vec()).map(|x| x[0]).collect();
            let [low, high] = [between(&all, 5, 45), between(&all, 320, 800)];
            assert!(low < 0.25 && high < 0.05, "{met:?} {v}: {low} under 45 Hz, {high} over 320");
        }
    }

    #[test]
    fn no_two_are_alike_and_none_gets_to_the_limiter() {
        let all: Vec<_> = (0..40).map(|s| one(2 * s + 1, 0.95, [0.0, -30.0, 0.0])).collect();
        let walls: Vec<_> = (0..40).map(|s| against(Stone, 2 * s + 1, 0.95, [0.0, -30.0, 0.0])).collect();
        let forces: Vec<f32> = all.iter().map(|c| force(c, 0)).collect();
        let [least, most] = [f32::min, f32::max].map(|of| forces.iter().copied().fold(forces[0], of));
        // Normalized correlation of two signals (1: identical).
        let like = |a: &[[f32; 2]], b: &[[f32; 2]]| (a.iter().zip(b).map(|(a, b)| a[0] * b[0] + a[1] * b[1]).sum::<f32>() / strong(a) / strong(b)).abs();
        let alike: Vec<f32> = all.windows(2).map(|w| like(&w[0], &w[1])).collect();
        assert!(most > 1.15 * least && alike.iter().sum::<f32>() < 0.5 * alike.len() as f32, "{least} to {most} m/s2, {alike:?}");
        assert!(walls.windows(2).all(|w| like(&w[0], &w[1]) < 0.995));
        for crash in all.iter().chain(&walls) {
            assert!(top(crash) <= HIGHEST, "{}", top(crash));
            let mut shape = Whole::new();
            shape.fits(super::super::soft::Soft::new(super::super::soft::ANEW).fits());
            let mut block: Vec<_> = crash.iter().map(|x| x.map(|x| x / LOUDER)).collect();
            block.chunks_mut(480).for_each(|b| shape.step(b, [0.0; 2], Set { gain: LOUDER, rumble: 0.0 }));
            let limited = shape.stats().limited;
            assert!(limited < 0.05, "{limited}");
        }
    }

    /// Time of the impact (ms after the sound at 0.20 s), and its force (m/s²), at 5 m/s.
    fn blow(news: &[(f32, News)]) -> (f32, f32) {
        let mut crash = Crash::new(5);
        crash.touches(0, 0.0, 0.0, Unknown, false, 5.0);
        let all = made(&mut crash, 1.0, news);
        (all.iter().position(|x| x[0].abs() > 0.02).map_or(f32::NAN, |i| i as f32 / 48.0 - 200.0), force(&all, 0))
    }

    #[test]
    fn the_report_of_the_script_is_awaited_for_a_limited_time() {
        let hard = [0.0, -12.0, 0.0];
        let sound = (0.20, Sound(0.65, 0.65));
        let (at, both) = blow(&[(0.17, Jolt(1, hard)), sound]);
        assert!(at < 2.0 && both > 2.6, "known already: {at} ms, {both}");
        let (at, same) = blow(&[sound, (0.21, Jolt(1, hard))]);
        assert!((10.0..12.0).contains(&at) && (same - both).abs() < 0.05, "a block later: {at} ms, {same}");
        let (at, ear) = blow(&[sound]);
        assert!((10.0..12.0).contains(&at) && ear > 1.5, "no word: {at} ms, {ear}");
        // A report that is too old does not belong to this sound. As jolts are reported, a hard impact would have had one.
        let late = blow(&[(0.10, Jolt(1, hard)), sound]).1;
        assert!((0.5 * ear..0.9 * ear).contains(&late), "{late} {ear}");
        // A late report of a much harder impact adds a second one; a late report of a similar one adds nothing.
        let light = (0.20, Sound(0.06, 0.06));
        let of = |news: &[(f32, News)]| { let mut c = Crash::new(5); made(&mut c, 1.0, news); c.told.iter().map(|t| t.0).collect::<Vec<_>>() };
        assert!((0.4..0.7).contains(&of(&[sound])[0]) && of(&[(0.17, Jolt(1, hard)), sound])[0] > 0.8, "by ear it is taken for less");
        let two = of(&[light, (0.24, Jolt(1, hard))]);
        assert!(two.len() == 2 && two[0] < 0.1 && two[1] > 0.6, "{two:?}");
        assert_eq!(of(&[sound, (0.24, Jolt(1, [0.0, -4.0, 0.0]))]).len(), 1);
        assert_eq!(of(&[light, (0.32, Jolt(1, hard))]).len(), 1, "much later: another one, and not heard");
        // A jolt that increases while it lasts is rendered again once it is much harder.
        let grows = of(&[(0.19, Jolt(1, [0.0, -2.0, 0.0])), sound, (0.21, Jolt(1, [0.0, -2.4, 0.0])), (0.23, Jolt(1, [0.0, -11.0, 0.0]))]);
        assert!(grows.len() == 2 && grows[1] > 1.5 * grows[0], "{grows:?}");
    }

    /// The title often plays several sounds for one crash. Measured cases: the time of the jolt (s) and its change of
    /// velocity (m/s), and the times of the sounds (s) with their severities. Each results in one impact, at the time
    /// of the jolt.
    #[test]
    fn what_is_seen_for_sure_is_made_as_it_is_seen_and_its_sound_is_no_other() {
        let loud = |ear: f32| 0.035 + 0.915 * ear.powf(1.0 / 0.75);
        for (jolt, by, sounds) in [
            (0.20, 1.9, vec![(0.24, 0.58)]), (0.20, 4.6, vec![(0.24, 0.81)]), (0.20, 9.0, vec![(0.22, 0.83)]), (0.20, 11.2, vec![(0.21, 1.0), (0.25, 0.08)]), (0.20, 1.8, vec![(0.24, 0.60)]),
            (0.20, 3.0, vec![(0.24, 0.57)]), (0.20, 6.8, vec![(0.23, 0.99)]),
            // A faint sound before the jolt, the loud one 60 ms after it; then the longest measured delay, 120 ms.
            (0.20, 3.35, vec![(0.16, 0.03), (0.26, 0.61)]), (0.20, 3.35, vec![(0.32, 0.61)]),
        ] {
            let mut news: Vec<_> = sounds.iter().map(|&(t, ear)| (t, Sound(loud(ear), loud(ear)))).collect();
            news.push((jolt, Into(1, [0.0, -by, 0.0], Metal)));
            let mut crash = Crash::new(5);
            let all = made(&mut crash, 1.0, &news);
            let hard: Vec<_> = crash.told.iter().map(|t| t.0).filter(|h| *h > 0.05).collect();
            assert!(hard.len() == 1 && (hard[0] - by_speed(by)).abs() < 0.10 && crash.scraped <= 1, "{by} m/s: {hard:?}, {}", crash.scraped);
            let at = all.iter().position(|x| x[0].abs() > 0.45).unwrap() as f32 / 48.0 - 1000.0 * jolt;
            assert!((0.0..8.0).contains(&at), "{by} m/s: {at} ms after the jolt");
        }
        // Much harder than first reported: a second impact.
        let of = |news: &[(f32, News)]| { let mut c = Crash::new(5); made(&mut c, 1.0, news); c.told.iter().map(|t| t.0).collect::<Vec<_>>() };
        assert_eq!(of(&[(0.20, Into(1, [0.0, -2.0, 0.0], Metal)), (0.24, Into(1, [0.0, -9.0, 0.0], Metal)), (0.24, Sound(0.65, 0.65))]).len(), 2);
        // Braking and a kerb do not count as crashes, as no sound is heard; a jolt from below is left to road.rs.
        assert_eq!(of(&[(0.20, Into(1, [0.0, -1.1, 0.0], Metal)), (0.40, Jolt(2, [0.0, -3.0, 0.0]))]), Vec::<f32>::new());
        let mut crash = Crash::new(5);
        assert!(top(&made(&mut crash, 0.5, &[(0.20, Into(1, [0.0, 0.5, 7.8], Stone))])) == 0.0 && crash.sits().is_some_and(|h| h > 0.5));
    }

    /// The body of the vehicle strikes the ground: a jolt from below, and the title's loud sound for it.
    #[test]
    fn a_loud_sound_makes_an_impact_of_a_jolt_from_below() {
        // 2.3 m/s, mostly upwards.
        let by = [0.6, 0.3, 2.2];
        let of = |news: &[(f32, News)]| { let mut c = Crash::new(5); let all = made(&mut c, 1.0, news); (c.told.clone(), c.sits(), all) };
        let (seen, loud, faint) = ((0.20, Into(1, by, Stone)), |t: f32| (t, Sound(0.65, 0.65)), |t: f32| (t, Sound(0.06, 0.06)));
        for (what, sound, news) in [
            ("shortly after the jolt", 0.25, vec![seen, loud(0.25)]),
            ("with the longest delay", 0.32, vec![seen, loud(0.32)]),
            ("followed by another one", 0.25, vec![seen, loud(0.25), loud(0.30)]),
            ("after a faint one", 0.26, vec![seen, faint(0.22), loud(0.26)]),
            ("the contact is not known", 0.25, vec![(0.24, Against(1, by, Stone)), loud(0.25)]),
            ("before the jolt", 0.25, vec![loud(0.25), (0.26, Against(1, by, Stone))]),
        ] {
            let (told, _, all) = of(&news);
            assert!(told.len() == 1 && (0.3..0.5).contains(&told[0].0) && !told[0].1, "{what}: {told:?}");
            // At the time of the sound, in both hands, and as strong as other impacts of this severity.
            let at = all.iter().position(|x| x[0].abs() > 0.3).unwrap() as f32 / 48.0 - 1000.0 * sound;
            let [left, right] = [force(&all, 0), force(&all, 1)];
            assert!((0.0..14.0).contains(&at) && left > 2.8 && (0.85..1.18).contains(&(left / right)), "{what}: after {at} ms, {left} and {right} m/s2");
        }
        // Without that sound it loads the springs only, which is left to road.rs.
        for news in [vec![seen], vec![seen, faint(0.25)], vec![(0.24, Against(1, by, Stone)), faint(0.25)]] {
            let (told, sits, all) = of(&news);
            assert!(told.is_empty() && sits.is_some_and(|hard| (0.1..0.4).contains(&hard)) && top(&all) == 0.0, "{told:?} {sits:?}");
        }
        // A contact at a side begins with the jolt: an impact on that object, on its side.
        let mut crash = Crash::new(5);
        let all = blocks(&mut crash, 60, |c, i| if i == 20 { c.jolts(1, [0.0, 0.3, 2.2], Stone, true); touches(c, 1, 0.30, 1.0, Stone, true) });
        assert!(crash.told.len() == 1 && crash.sits().is_none() && force(&all, 1) > 1.2 * force(&all, 0), "{:?}", crash.told);
    }

    /// A vehicle rolls against another one at 1.2 m/s and rests against it: one light knock, although the title plays a loud sound
    /// each time the two touch again.
    #[test]
    fn a_vehicle_that_rests_against_another_one_is_one_knock() {
        let mut crash = Crash::new(5);
        let least = crate::touch::least_at(Touches::Vehicle, 1.2, 0.0);
        let all = blocks(&mut crash, 600, |c, i| {
            c.touches(u32::from(i >= 20), least, 0.3, Metal, i >= 20 && i % 40 < 30, 1.2);
            if i >= 20 && i % 40 == 7 { c.hears([0.45; 2]) }
        });
        assert_eq!(crash.told.len(), 1);
        let ([near, _], after) = (felt(&all, crash.told[0].0, [0, 300]), top(&all[48 * 300..]));
        assert!((33.5..36.0).contains(&near) && after == 0.0, "{near} dB, {after}");
        // Without a contact it is an impact, and a light one.
        let mut crash = Crash::new(5);
        blocks(&mut crash, 60, |c, i| { c.touches(0, 0.0, 0.0, Unknown, false, 0.0); if i == 20 { c.jolts(1, [0.0, -0.4, 0.0], Metal, false); c.hears([0.45; 2]) } });
        assert!(crash.told.len() == 1 && crash.told[0].0 <= LEANS, "{:?}", crash.told);
    }

    /// An object of plastic hardly has a weight; and the first of several objects waits for its sound, which comes late.
    #[test]
    fn plastic_is_light_and_an_object_waits_for_its_sound() {
        let post = |plastic: bool| {
            let mut crash = Crash::new(5);
            (crash.plastic, crash.waits) = (plastic, 0.060);
            let all = blocks(&mut crash, 60, |c, i| c.touches(u32::from(i >= 10), 0.40, 0.0, Thing, i == 10, 20.0));
            (all.iter().position(|x| x[0].abs() > 0.02).unwrap() as f32 / 48.0 - 100.0, all.iter().fold(0.0f32, |top, x| top.max(x[0].abs())))
        };
        let ([at, loud], [_, light]) = (<[f32; 2]>::from(post(false)), <[f32; 2]>::from(post(true)));
        assert!((75.0..105.0).contains(&at) && (0.35..0.65).contains(&(light / loud)), "after {at} ms; {loud} {light}");
        // A vehicle does not wait longer.
        let mut crash = Crash::new(5);
        crash.waits = 0.060;
        let all = blocks(&mut crash, 60, |c, i| c.touches(u32::from(i >= 10), 0.40, 0.0, Metal, i == 10, 20.0));
        assert!((45.0..70.0).contains(&(all.iter().position(|x| x[0].abs() > 0.02).unwrap() as f32 / 48.0 - 100.0)));
    }

    /// An impact that is still to be rendered becomes as hard as the jolt that follows its contact, also if the script does not
    /// know that they belong together.
    #[test]
    fn a_contact_that_waits_grows_with_the_jolt() {
        let mut crash = Crash::new(5);
        crash.waits = 0.060;
        blocks(&mut crash, 60, |c, i| {
            c.touches(u32::from(i >= 10), 0.40, 0.0, Metal, i >= 10, 20.0);
            if i == 13 { c.jolts(1, [0.0, -8.0, 0.0], Metal, false) }
        });
        assert!(crash.told.len() == 1 && crash.told[0].0 > 0.55, "{:?}", crash.told);
    }

    /// A sound of the title does not make a hard impact of a contact that hardly slows the vehicle, however loud it is: the
    /// title plays most contacts between vehicles at its highest levels.
    #[test]
    fn a_loud_sound_is_no_hard_impact_by_itself() {
        let loud = |ear: f32| 0.035 + 0.915 * ear.powf(1.0 / 0.75);
        let at = |fast: f32, news: &[(f32, News)]| {
            let mut crash = Crash::new(5);
            crash.touches(0, 0.0, 0.0, Unknown, false, fast);
            made(&mut crash, 1.2, news);
            crash.told.iter().map(|t| t.0).filter(|h| *h > 0.05).collect::<Vec<_>>()
        };
        let of = |news: &[(f32, News)]| at(20.0, news);
        // Slowed by 2 m/s; the sound 85 ms later.
        for ear in [0.7, 1.0] {
            let all = of(&[(0.20, Into(1, [0.0, -2.0, 0.0], Metal)), (0.285, Sound(loud(ear), loud(ear)))]);
            assert!(all.len() == 1 && (0.2..0.35).contains(&all[0]), "{ear}: {all:?}");
        }
        // Another one half a second later, without a jolt.
        let two = [(0.20, Into(1, [0.0, -9.0, 0.0], Metal)), (0.24, Sound(loud(0.9), loud(0.9))), (0.74, Sound(loud(0.89), loud(0.89)))];
        let all = of(&two);
        assert!(all.len() == 2 && all[0] > 0.7 && all[1] == UNSEEN, "{all:?}");
        // The same at walking pace is a light impact.
        assert_eq!(at(2.0, &two)[1], LEANS);
    }

    #[test]
    fn the_lists_in_the_log_end_at_their_limit() {
        let mut lines = 0;
        assert!((0..LINES).all(|_| has_room(&mut lines, "lines")) && (0..3).all(|_| !has_room(&mut lines, "lines")) && lines == LINES + 1);
    }

    /// Contact state of a vehicle at 20 m/s (see [`Crash::touches`]).
    fn touches(crash: &mut Crash, n: u32, least: f32, side: f32, of: Met, rubs: bool) {
        crash.touches(n, least, side, of, rubs, 20.0);
    }

    /// `many` blocks of 10 ms at the actuators; `does` provides the inputs before each of them.
    fn blocks(crash: &mut Crash, many: usize, mut does: impl FnMut(&mut Crash, usize)) -> Vec<[f32; 2]> {
        let mut all = vec![[0.0; 2]; 480 * many];
        for (i, block) in all.chunks_mut(480).enumerate() {
            does(crash, i);
            crash.turn(block.len(), 1.0, 1.0);
            crash.add(block);
        }
        all.iter().map(|x| x.map(|x| x * LOUDER)).collect()
    }

    /// An impact that is seen is felt together with the title's sound of it, once, and as hard as it turns out to be.
    #[test]
    fn what_is_seen_is_felt_with_its_sound() {
        // The contact at 0.2 s; its jolt, which increases for 40 ms; the title's loud sound at `sound`.
        let goes = |waits: f32, pace: f32, jolt: f32, sound: Option<usize>| {
            let mut crash = Crash::new(5);
            let mut all = vec![[0.0; 2]; 480 * 80];
            for (i, block) in all.chunks_mut(480).enumerate() {
                crash.waits = waits;
                touches(&mut crash, u32::from(i >= 20), 0.30, 1.0, Metal, (20..60).contains(&i));
                if (21..25).contains(&i) && jolt > 0.0 { crash.jolts(1, [-jolt * (i - 20) as f32 / 4.0, 0.0, 0.0], Metal, true) }
                if Some(i) == sound { crash.hears([0.95; 2]) }
                crash.turn(block.len(), pace, 1.0);
                crash.add(block);
            }
            let from = all.iter().position(|x| x[0].abs().max(x[1].abs()) > 0.002).unwrap() as f32 / 48.0;
            (from - 200.0, crash.told)
        };
        for (jolt, hard) in [(0.0, 0.30), (9.0, by_sight(by_speed(9.0)))] {
            for sound in [None, Some(29)] {
                let (at, told) = goes(0.058, 1.0, jolt, sound);
                assert!((45.0..65.0).contains(&at) && told.len() == 1 && (told[0].0 - hard).abs() < 0.01, "{jolt} {sound:?}: {at} ms, {told:?}");
            }
            // The sound comes earlier than usual: the impact comes with it. In slow motion it does not wait.
            assert!((28.0..42.0).contains(&goes(0.058, 1.0, 0.0, Some(23)).0) && goes(0.058, 0.2, 0.0, None).0 < 12.0);
        }
        // Another contact while the first one waits is a part of it.
        let mut crash = Crash::new(5);
        let all = blocks(&mut crash, 60, |c, i| { c.waits = 0.058; touches(c, u32::from(i >= 20) + u32::from(i >= 23), if i < 23 { 0.2 } else { 0.4 }, 1.0, Metal, i >= 20) });
        assert!(crash.told == [(0.4, true)] && top(&all[..480 * 24]) == 0.0, "{:?}", crash.told);
        // One that comes from below is left to the road at once; and none is left over when the player gets out.
        let mut crash = Crash::new(5);
        crash.waits = 0.058;
        crash.jolts(1, [0.0, 0.0, 6.0], Metal, true);
        crash.turn(480, 1.0, 1.0);
        assert!(crash.sits().is_some());
        touches(&mut crash, 1, 0.4, 1.0, Metal, true);
        crash.turn(480, 1.0, 1.0);
        crash.rests();
        assert_eq!(top(&blocks(&mut crash, 40, |_, _| ())), 0.0);
        assert!((0.0..=DELAYS).contains(&waits()));
    }

    /// On a bump at speed the title plays the sound of a crash for the underside as well: at a lower level than for a collision,
    /// without a contact. It is no crash.
    #[test]
    fn the_underside_on_the_road_is_no_crash() {
        let goes = |level: f32, first: u32, rubs: bool, jolt: f32| {
            let mut crash = Crash::new(5);
            let all = blocks(&mut crash, 100, |c, i| {
                touches(c, u32::from(i >= 2) * first, 0.0, 0.0, Unknown, i == 2 || rubs && i > 45);
                if i == 50 { c.hears([level; 2]) }
                if i == 50 && jolt > 0.0 { c.jolts(1, [0.0, -jolt, 0.0], Metal, false) }
            });
            (crash.bottoms(), crash.told.len(), top(&all[480 * 45..]))
        };
        // The levels measured for it: 0.41 to 0.64.
        for (level, hard) in [(0.41, 0.35), (0.64, 0.72)] {
            let (under, crashes, loud) = goes(level, 1, false, 0.0);
            assert!(under.is_some_and(|is| (is - hard).abs() < 0.03) && crashes == 0 && loud == 0.0, "{level}: {under:?} {crashes}");
        }
        // A collision has the full level. With a contact, with a jolt, or where contacts are not reported, it is an impact.
        for (level, first, rubs, jolt) in [(0.95, 1, false, 0.0), (0.64, 1, true, 0.0), (0.64, 1, false, 5.0), (0.64, 0, false, 0.0)] {
            let (under, crashes, loud) = goes(level, first, rubs, jolt);
            assert!(under.is_none() && crashes == 1 && loud > 0.3, "{level} {first} {rubs} {jolt}: {under:?} {crashes} {loud}");
        }
    }

    /// Contact side to side at speed hardly changes the velocity, and still has to produce an impact.
    #[test]
    fn side_against_side_is_a_hit_although_there_is_no_jolt() {
        let mut crash = Crash::new(5);
        // Contact from 0.2 s on for one second, with gaps of single game frames, and once more at 1.8 s.
        let all = blocks(&mut crash, 250, |c, i| touches(c, u32::from(i >= 20) + u32::from(i >= 180), 0.38, 1.0, Metal, (20..120).contains(&i) && i % 12 < 9 || (180..190).contains(&i)));
        let begins: Vec<usize> = (1..250).filter(|&i| top(&all[480 * i..480 * i + 480]) > 0.5 && top(&all[480 * i - 480..480 * i]) < 0.1).collect();
        assert!(crash.told.len() == 2 && crash.told.iter().all(|t| *t == (0.38, true)) && begins.contains(&20) && begins.contains(&180), "{:?} {begins:?}", crash.told);
        let of = |hand: usize| all.iter().map(|x| x[hand] * x[hand]).sum::<f32>().sqrt();
        assert!(of(1) > 1.5 * of(0));
        // A jolt is reported at the same moment: one impact, with the higher of the two severities.
        for (by, hard) in [(1.0, 0.38), (9.0, by_sight(by_speed(9.0)))] {
            let mut crash = Crash::new(5);
            blocks(&mut crash, 100, |c, i| if i == 20 { c.jolts(1, [-by, 0.0, 0.0], Metal, true); touches(c, 1, 0.38, 1.0, Metal, true) });
            assert!(crash.told.len() == 1 && (crash.told[0].0 - hard).abs() < 0.01, "{by}: {:?}", crash.told);
        }
        // Pressed together harder while sliding: a second impact. A faint sound of the title does not count then.
        let mut crash = Crash::new(5);
        blocks(&mut crash, 200, |c, i| {
            touches(c, u32::from(i >= 20), 0.38, 1.0, Metal, i >= 20);
            if i == 90 { c.jolts(1, [-1.1, 0.0, 0.0], Metal, true) }
            if i % 20 == 19 && i > 40 { c.hears([0.06; 2]) }
        });
        assert!(crash.told.len() == 2 && crash.scraped > 5, "{:?} {}", crash.told, crash.scraped);
    }

    /// Contact side to side with another vehicle is noticed in both hands (dB over the perception threshold), but it has less
    /// energy than a frontal impact at the same speed.
    #[test]
    fn a_side_is_noticed_and_not_stronger_than_the_front() {
        let level = |all: &[[f32; 2]]| [0, 1].map(|hand| super::super::felt::over(&all.iter().map(|x| x[hand]).collect::<Vec<_>>()));
        let average = |of: &dyn Fn(u64) -> Vec<[f32; 2]>| (0..12).map(|s| level(&of(2 * s + 1))).fold([0.0; 2], |a, l| [a[0] + l[0] / 12.0, a[1] + l[1] / 12.0]);
        for (speed, pressed) in [(5.0, 0.0), (5.0, 1e5), (10.0, 0.0), (10.0, 1e5), (20.0, 0.0), (20.0, 1e5)] {
            let least = crate::touch::least_at(Touches::Vehicle, speed, pressed);
            let beside = |seed| blocks(&mut Crash::new(seed), 100, |c, i| if i >= 20 { c.touches(1, least, 1.0, Metal, i < 60, speed) });
            let (side, front) = (average(&beside), average(&|seed| against(Metal, seed, 0.65, [0.0, -speed, 0.0])));
            let whole = |of: &dyn Fn(u64) -> Vec<[f32; 2]>| (0..12).map(|s| strong(&of(2 * s + 1))).sum::<f32>() / 12.0;
            let [beside, ahead] = [whole(&beside), whole(&|seed| against(Metal, seed, 0.65, [0.0, -speed, 0.0]))];
            assert!(side[0] > 35.0 && side[1] > 40.0 && beside < 0.9 * ahead, "{speed} m/s, pressed with {pressed}: severity {least:.2}, {side:.1?}, frontal {front:.1?}; {beside} {ahead}");
        }
    }

    /// Strength in the nearer and in the other hand (dB over the perception threshold) within `from..to` (ms), with the level that
    /// power.rs gives to an impact of this severity.
    fn felt(all: &[[f32; 2]], hard: f32, [from, to]: [usize; 2]) -> [f32; 2] {
        let [l, r] = [0, 1].map(|hand| {
            let levels = super::super::felt::levels(&all.iter().map(|x| x[hand]).collect::<Vec<_>>(), 3);
            levels[from..to.min(levels.len())].iter().copied().fold(-90.0, f32::max) + 20.0 * super::super::power::level(hard).log10()
        });
        [l.max(r), l.min(r)]
    }

    /// Mean of [`felt`] for the only impact in the output of `does` with this seed.
    fn hands(does: impl Fn(&mut Crash) -> Vec<[f32; 2]>) -> [f32; 2] {
        let each = (0..12).map(|seed| {
            let mut crash = Crash::new(2 * seed + 1);
            let all = does(&mut crash);
            assert_eq!(crash.told.len(), 1);
            felt(&all, crash.told[0].0, [0, usize::MAX])
        });
        each.fold([0.0; 2], |sum, x| [sum[0] + x[0] / 12.0, sum[1] + x[1] / 12.0])
    }

    /// A post is noticed and does not have the strength of a crash, whether its contact is reported or only heard.
    #[test]
    fn a_post_is_weaker_than_a_vehicle() {
        for (fast, meant) in [(8.0, 36.0), (18.0, 38.5), (33.0, 41.0)] {
            let least = crate::touch::least_at(Touches::Other, fast, 0.0);
            let seen = hands(|c| blocks(c, 80, |c, i| c.touches(u32::from(i >= 20), least, 0.3, Thing, (20..24).contains(&i), fast)));
            let heard = hands(|c| blocks(c, 80, |c, i| { c.touches(0, 0.0, 0.0, Unknown, false, fast); if i == 20 { c.hears([0.06; 2]) } }));
            assert!([seen, heard].iter().all(|x| (x[0] - meant).abs() < 1.0 && x[1] > x[0] - 1.5), "{fast} m/s: {seen:.1?} {heard:.1?}");
        }
        let slow = hands(|c| blocks(c, 80, |c, i| c.touches(u32::from(i >= 20), crate::touch::least_at(Touches::Other, 5.0, 0.0), 0.3, Thing, i == 20, 5.0)));
        assert!((34.0..36.0).contains(&slow[0]), "{slow:.1?}");
    }

    /// Posts in a row, for each of which the title plays its faintest sound: each is one short blow at the time of its sound.
    #[test]
    fn objects_in_a_row_are_one_clean_hit_each() {
        for (fast, apart) in [(12.0, 300), (18.0, 120), (30.0, 90)] {
            let mut crash = Crash::new(5);
            let all = blocks(&mut crash, 20 + 8 * apart / 10 + 40, |c, i| { c.touches(0, 0.0, 0.0, Unknown, false, fast); if i >= 20 && i < 20 + 8 * apart / 10 && (i - 20) % (apart / 10) == 0 { c.hears([0.06; 2]) } });
            assert!(crash.told.len() == 8 && crash.scraped == 0, "{:?} {}", crash.told, crash.scraped);
            let levels = [0, 1].map(|hand| super::super::felt::levels(&all.iter().map(|x| x[hand]).collect::<Vec<_>>(), 3));
            let by = 20.0 * super::super::power::level(crash.told[0].0).log10();
            for n in 0..8 {
                // The first one is a single impact. A sound waits for the script's report for 10 ms.
                let from = 205 + apart * n;
                let of = |a: usize, z: usize| (from + a..from + z).map(|ms| levels[0][ms].max(levels[1][ms]) + by).fold(-90.0, f32::max);
                let ([hit, rest], loud) = ([of(0, 55), of(68, apart.min(120) - 5)], if n == 0 { 36.0..42.0 } else { 34.5..36.5 });
                assert!(loud.contains(&hit) && (n == 0 || rest < hit - 15.0), "{fast} m/s, no. {n}: {hit:.1} dB, then {rest:.1}");
            }
        }
        // More than twelve per second: about every second one, the ones in between are much weaker.
        let mut crash = Crash::new(5);
        let all = blocks(&mut crash, 110, |c, i| { c.touches(0, 0.0, 0.0, Unknown, false, 30.0); if (20..80).contains(&i) && i % 5 == 0 { c.hears([0.06; 2]) } });
        let each: Vec<f32> = (0..12).map(|n| top(&all[48 * (210 + 50 * n)..48 * (222 + 50 * n)])).collect();
        assert!((1..12).all(|n| each[n] > 0.18 || each[n - 1] > 0.18) && each[1..].iter().filter(|x| **x > 0.18).count() <= 6, "{each:.2?}");
    }

    /// The title's faint sounds without a contact of their own.
    #[test]
    fn a_faint_sound_is_an_object_that_is_knocked_over() {
        // At walking pace this is a light contact. Debris that falls after a hard crash is not raised to a full impact.
        let of = |fast: f32, news: &[(usize, f32)]| { let mut c = Crash::new(5); blocks(&mut c, 100, |c, i| { c.touches(0, 0.0, 0.0, Unknown, false, fast); news.iter().filter(|n| n.0 == i).for_each(|n| c.hears([n.1; 2])) }); c.told };
        assert!(of(1.0, &[(20, 0.06)])[0].0 < 0.12 && of(20.0, &[(20, 0.95), (40, 0.06)])[1].0 < 0.1 && of(20.0, &[(20, 0.95), (40, 0.05)]).len() == 1);
        // A young tree: an impact with its splinters, the crunch, and nothing after that.
        let mut crash = Crash::new(5);
        let tree = blocks(&mut crash, 80, |c, i| touches(c, u32::from(i >= 20), 0.40, -0.6, Wood, i == 20));
        let of = |from: usize, to: usize| top(&tree[48 * from..48 * to]);
        assert!(crash.told.len() == 1 && of(200, 212) > 0.25 && of(216, 285) > 0.05 && of(300, 500) > 0.06 && of(640, 800) < 0.02 && force(&tree, 0) > 0.6, "{} {} {} {} {}", of(200, 212), of(216, 285), of(300, 500), of(640, 800), force(&tree, 0));
    }

    /// Number of impacts at 19 m/s if the title's sound begins at these times with these levels, and contacts at those times (s of
    /// game time). `pace`: speed of the game's time.
    fn impacts(pace: f32, sounds: &[(f32, f32)], contacts: &[f32]) -> usize {
        let mut crash = Crash::new(5);
        let at = |t: f32| 20 + (100.0 * t / pace).round() as usize;
        let mut all = vec![[0.0; 2]; 480 * at(6.0)];
        for (i, block) in all.chunks_mut(480).enumerate() {
            let n = contacts.iter().filter(|t| at(**t) <= i).count() as u32;
            crash.touches(n, 0.35, 0.4, Thing, contacts.iter().any(|t| (at(*t)..at(*t) + 3).contains(&i)), 19.0);
            sounds.iter().filter(|(t, _)| at(*t) == i).for_each(|(_, loud)| crash.hears([*loud; 2]));
            crash.turn(block.len(), pace, 1.0);
            crash.add(block);
        }
        crash.told.len()
    }

    /// A fence that is torn away and pushed along rattles on, which adds nothing to its impact. The next object it meets is felt.
    #[test]
    fn what_is_pushed_along_is_struck_once() {
        let of = |carries: bool| {
            let mut crash = Crash::new(5);
            blocks(&mut crash, 300, |c, i| {
                c.carries = carries && i > 25;
                c.touches(u32::from(i >= 20) + u32::from(i >= 200), 0.55, 0.0, Thing, i == 20 || i == 200, 30.0);
                if i >= 20 && i % 10 == 9 { c.hears([0.07; 2]) }
            });
            crash.told.len()
        };
        let [struck, pushed] = [false, true].map(of);
        assert!(pushed == 2 && struck > 6, "{struck} {pushed}");
    }

    /// An object that is knocked over touches the vehicle once and then tumbles over the road, with a fainter sound of the title
    /// each time: one impact. The same in slow motion, where it takes ten times as long.
    #[test]
    fn an_object_that_tumbles_on_is_struck_once() {
        for pace in [1.0, 0.1] {
            let tumbles = [(0.10, 0.060), (0.23, 0.050), (0.60, 0.036), (0.70, 0.045), (0.96, 0.050), (1.25, 0.036), (1.47, 0.038), (3.0, 0.038)];
            assert_eq!(impacts(pace, &tumbles, &[0.0]), 1, "{pace}");
            // The next object, while the first one still tumbles.
            assert_eq!(impacts(pace, &tumbles, &[0.0, 0.50]), 2, "{pace}");
            // Its fainter sound does not take the place of the one that belongs to the contact; nor is another part of it an object.
            assert_eq!(impacts(pace, &[(0.03, 0.045), (0.08, 0.060), (0.12, 0.060)], &[0.0]), 1, "{pace}");
        }
    }

    /// Several posts, some of which are touched only between two frames of the script: each of them is an impact, by its contact or
    /// by its sound. The sound of a contact follows it by up to 80 ms, or precedes it by up to 30 ms.
    #[test]
    fn every_post_is_struck_once() {
        let contacts = [0.0, 0.60, 3.30, 4.23, 4.73];
        let sounds = [(0.08, 0.060), (1.27, 0.060), (1.45, 0.042), (1.80, 0.060), (3.38, 0.060), (3.71, 0.060), (4.21, 0.047), (4.78, 0.060), (5.00, 0.056), (5.27, 0.047)];
        for pace in [1.0, 0.1] {
            assert_eq!(impacts(pace, &sounds, &contacts), 9, "{pace}");
            assert_eq!(impacts(pace, &[(0.0, 0.060), (0.20, 0.060)], &[0.03]), 2, "{pace}");
        }
    }

    /// The title's sounds of debris belong to a hard impact, and only for a moment. Otherwise a part of the body that drags
    /// along the road would never be silent.
    #[test]
    fn debris_is_felt_after_a_hard_impact_only() {
        let after = |hard: f32, seconds: f32| {
            let mut crash = Crash::new(5);
            assert_eq!(crash.sheds(), 0.0);
            blocks(&mut crash, 20 + (100.0 * seconds) as usize, |c, i| if i >= 20 { touches(c, 1, hard, 0.0, Metal, i < 25) });
            crash.sheds()
        };
        assert!(after(0.7, 0.02) > 0.9 && (0.2..0.8).contains(&after(0.7, 0.35)));
        assert_eq!([after(0.7, 0.75), after(0.3, 0.02)], [0.0; 2]);
    }

    #[test]
    fn a_second_sound_of_the_same_jolt_is_no_second_crash() {
        let mut crash = Crash::new(9);
        let jolt = (0.18, Jolt(1, [0.0, -15.0, 0.0]));
        made(&mut crash, 1.0, &[jolt, (0.20, Sound(0.95, 0.95)), (0.20, Sound(0.65, 0.6)), (0.23, Sound(0.95, 0.95)), (0.26, Jolt(2, [0.0, -0.5, 0.0]))]);
        assert!(crash.told.len() == 1 && crash.told[0].0 > 0.95 && crash.scraped == 1, "{:?} {}", crash.told, crash.scraped);
        // Another jolt is another crash.
        made(&mut crash, 1.0, &[(0.18, Jolt(3, [0.0, -15.0, 0.0])), (0.20, Sound(0.95, 0.95)), (0.50, Jolt(4, [9.0, 0.0, 0.0])), (0.51, Sound(0.65, 0.65))]);
        assert_eq!(crash.told.len(), 3);
    }

    #[test]
    fn it_is_felt_on_the_side_that_was_struck() {
        for (right, hand) in [(9.0, 0), (-9.0, 1)] {
            let all = one(7, 0.65, [right, -1.0, 0.0]);
            let of = |i: usize| all.iter().map(|x| x[i] * x[i]).sum::<f32>().sqrt();
            // The vehicle moves as a whole: the other hand receives part of the impact as well.
            assert!((1.3..4.0).contains(&(of(hand) / of(1 - hand))), "{right}: {} {}", of(0), of(1));
        }
        let ahead = one(7, 0.65, [0.2, -9.0, 0.0]);
        let of = |i: usize| ahead.iter().map(|x| x[i] * x[i]).sum::<f32>().sqrt();
        assert!((0.75..1.35).contains(&(of(0) / of(1))));
    }

    #[test]
    fn a_tyre_bursts_with_one_bang_on_its_side() {
        let of = |rim: bool, own: bool| {
            let mut crash = Crash::new(7);
            crash.bursts(Burst { side: 0.625, rim, own }, 1.0);
            blocks(&mut crash, 60, |_, _| {})
        };
        let levels = |all: &[[f32; 2]]| [0, 1].map(|hand| super::super::felt::over(&all.iter().map(|x| x[hand]).collect::<Vec<_>>()));
        let all = of(false, false);
        let [left, right] = levels(&all);
        // Comparable to a light crash.
        assert!((38.0..44.0).contains(&right) && (4.5..8.0).contains(&(right - left)) && top(&all) <= HIGHEST, "{left} {right}");
        let [bang, after] = [0..3840, 3840..14_400].map(|part| top(&all[part]));
        assert!(after > 0.15 && after < 0.6 * bang, "{bang} {after}");
        // On the rim a metallic hit follows; where the title plays its own sound, only that.
        let ([_, rim], silent) = (levels(&of(true, true)), of(false, true));
        assert!((34.0..41.0).contains(&rim) && silent.iter().all(|x| *x == [0.0; 2]), "{rim}");
    }

    /// Scraping along a wall: a sound every 0.03 to 0.24 s for four seconds.
    #[test]
    fn along_a_wall_it_is_a_rasp() {
        let (mut dice, mut t) = (super::super::rain::Dice(77), 0.1);
        let news: Vec<_> = std::iter::from_fn(|| { t += mix([0.03, 0.24], dice.roll()); (t < 4.0).then_some((t, Sound(0.06, 0.058))) }).collect();
        let mut crash = Crash::new(4);
        let all = made(&mut crash, 4.5, &news);
        assert!(crash.scraped as usize > news.len() / 2 && (0.4..2.2).contains(&force(&all, 0)), "{} of {}, {}", crash.scraped, news.len(), force(&all, 0));
        // Continuous but not a hum: the intervals vary.
        let ms: Vec<f32> = all[4800..].chunks(48).map(top).collect();
        let begins: Vec<usize> = (12..ms.len()).filter(|&i| ms[i] > 0.12 && ms[i - 12..i].iter().all(|x| *x < 0.6 * ms[i])).collect();
        let gaps: Vec<f32> = begins.windows(2).map(|w| (w[1] - w[0]) as f32).collect();
        let mean = gaps.iter().sum::<f32>() / gaps.len() as f32;
        let apart = (gaps.iter().map(|g| (g - mean).powi(2)).sum::<f32>() / gaps.len() as f32).sqrt() / mean;
        assert!(gaps.len() > 40 && apart > 0.45, "{} of them, {apart}", gaps.len());
        assert!(ms.iter().filter(|x| **x < 0.004).count() > ms.len() / 8, "with air between them");
        // A hard impact in between is still a crash.
        let mut news = news;
        news.push((2.0, Sound(0.95, 0.95)));
        let mut crash = Crash::new(4);
        assert!(force(&made(&mut crash, 4.5, &news), 0) > 2.0 * force(&all, 0));
    }

    #[test]
    fn a_hum_is_no_impact_and_at_strength_0_there_is_no_output() {
        let mut crash = Crash::new(1);
        let hum: Vec<_> = (0..40).map(|i| (0.01 * i as f32, Sound(0.001, f32::NAN))).collect();
        assert_eq!(top(&made(&mut crash, 0.5, &hum)), 0.0);
        let mut block = [[-0.0f32; 2]; 480];
        crash.hears([0.95; 2]);
        (0..20).for_each(|_| { crash.turn(480, 1.0, 0.0); crash.add(&mut block); });
        assert!(block.iter().flatten().all(|x| x.is_sign_negative()) && crash.told().is_none() && crash.soon(480) == 0.0);
        // At three times the strength: strong, but within the limit.
        crash.hears([0.95; 2]);
        let mut all = vec![[0.0; 2]; 48_000];
        all.chunks_mut(480).for_each(|b| { crash.turn(480, 1.0, 3.0); crash.add(b); });
        assert!((0.8..=HIGHEST).contains(&(top(&all) * LOUDER)) && crash.told().is_some_and(|t| t.starts_with("crashes 0.78")), "{}", top(&all) * LOUDER);
        // The player has left the vehicle: a sound that still waits for a report is dropped.
        crash.hears([0.95; 2]);
        crash.rests();
        assert_eq!(top(&made(&mut crash, 0.5, &[])), 0.0);
    }

    /// Contacts at different speeds as reported by the title: what is touched and its material, side, speed (m/s),
    /// pressure, the severity of the jolt with its delay (s), and the delay (s) and level of the title's sound.
    type Contact = (Touches, Met, f32, f32, f32, Option<(f32, f32)>, Option<(f32, f32)>);
    const CONTACTS: [Contact; 14] = [
        // Posts and signs that belong to the map.
        (Touches::Map, Unknown, 1.00, 40.7, 0.0, Some((0.029, 0.31)), Some((0.082, 0.064))),
        (Touches::Map, Unknown, -0.28, 22.8, 0.0, Some((0.029, 0.12)), None),
        (Touches::Map, Unknown, -1.00, 34.7, 20.5, None, Some((0.075, 0.04))),
        (Touches::Map, Unknown, -0.91, 28.9, 0.0, Some((0.030, 0.13)), Some((0.070, 0.06))),
        (Touches::Map, Unknown, 1.00, 28.9, 0.0, None, Some((0.075, 0.06))),
        (Touches::Map, Metal, -0.34, 32.8, 0.0, Some((0.035, 0.16)), Some((0.070, 0.06))),
        (Touches::Map, Wood, -0.98, 32.0, 0.0, None, Some((0.080, 0.05))),
        // Objects, at low speed as well.
        (Touches::Other, Stone, 0.75, 3.1, 3.2, None, None),
        (Touches::Other, Unknown, -0.82, 3.2, 1.9, None, Some((0.105, 0.04))),
        (Touches::Other, Unknown, 0.27, 19.1, 22.6, None, None),
        // Sides of other vehicles.
        (Touches::Vehicle, Metal, -0.23, 5.6, 1784.9, None, Some((0.070, 0.44))),
        (Touches::Vehicle, Metal, -0.99, 9.9, 4099.1, Some((0.035, 0.15)), Some((0.075, 0.45))),
        (Touches::Vehicle, Metal, 0.95, 24.4, 0.0, None, None),
        (Touches::Vehicle, Metal, -0.97, 28.1, 2517.1, Some((0.060, 0.12)), Some((0.100, 0.50))),
    ];

    /// `n` such contacts, `apart` blocks from each other, the first one at 0.2 s.
    fn contacts(crash: &mut Crash, (touches, of, side, fast, presses, jolt, sound): Contact, n: usize, apart: usize) -> Vec<[f32; 2]> {
        let least = crate::touch::least_at(touches, fast, presses);
        let of = if touches == Touches::Other && of != Wood { Thing } else { of };
        blocks(crash, 20 + apart * n, |c, i| {
            let (k, i) = ((i.saturating_sub(20) / apart).min(n - 1), if i < 20 { usize::MAX } else { (i - 20) % apart });
            let at = |t: f32| i == (100.0 * t).ceil() as usize;
            c.touches(if i == usize::MAX { 0 } else { k as u32 + 1 }, least, side, of, i < 4, fast);
            if let Some((_, hard)) = jolt.filter(|j| at(j.0)) {
                let v = 0.6 + 13.4 * hard.powf(1.0 / 0.7);
                c.jolts(k as u32 + 1, [-side * v / 1.3, -0.5 * v, 0.0], of, true);
            }
            if let Some((_, loud)) = sound.filter(|s| at(s.0)) { c.hears([loud; 2]) }
        })
    }

    /// Strength above 110 Hz (dB over the perception threshold) in the nearer and in the other hand within `from..to` (ms).
    fn crisp(all: &[[f32; 2]], from: usize, to: usize) -> [f32; 2] {
        let [l, r] = [0, 1].map(|hand| super::super::felt::crisp(&all.iter().map(|x| x[hand]).collect::<Vec<_>>(), 3));
        let [a, b] = [&l, &r].map(|x| x[from..to].iter().copied().fold(-90.0, f32::max));
        [a.max(b), a.min(b)]
    }

    #[test]
    fn every_contact_has_an_edge_in_both_hands() {
        for contact in CONTACTS {
            for seed in 0..12 {
                let mut crash = Crash::new(2 * seed + 1);
                let all = contacts(&mut crash, contact, 1, 40);
                let hard = crash.told[0].0;
                let ([near, far], by) = (crisp(&all, 195, 230), 20.0 * super::super::power::level(hard).log10());
                let whole = felt(&all, hard, [195, 450]);
                assert!(near + by > 25.0 && far + by > 22.0 && (32.0..46.0).contains(&whole[0]) && whole[1] > 29.0 && top(&all) <= HIGHEST, "{contact:?}, {seed}: {near:.1} {far:.1} {by:.1} dB, {whole:.1?}, {hard}");
                assert!(crash.told.len() == 1, "one impact each: {contact:?} {:?}", crash.told);
            }
        }
        // The strength rises with the severity.
        let of = |fast: f32| mean(|s| crisp(&contacts(&mut Crash::new(s), (Touches::Vehicle, Metal, 0.9, fast, 0.0, None, None), 1, 40), 195, 450)[0]);
        let frontal = mean(|s| crisp(&one(s, 0.95, [0.0, -20.0, 0.0]), 20, 400)[0]);
        let [a, b, c] = [2.0, 10.0, 35.0].map(of);
        assert!(a > 35.5 && b > a + 0.5 && c > b + 0.5 && frontal > c + 0.2, "{a} {b} {c}, frontal {frontal}");
    }

    /// Two objects 0.22 s apart at 17 to 19 m/s. The second sound of the first one, 90 ms before the second contact, is no impact,
    /// and does not take the place of the second one.
    #[test]
    fn a_late_sound_does_not_hide_the_next_contact() {
        for seed in 0..12 {
            let mut crash = Crash::new(2 * seed + 1);
            let all = blocks(&mut crash, 80, |c, i| {
                let (n, fast, side) = if i < 42 { (u32::from(i >= 20), 16.9, 0.55) } else { (2, 19.1, 0.27) };
                c.touches(n, crate::touch::least_at(Touches::Other, fast, 14.6), side, Thing, (20..26).contains(&i) || (42..46).contains(&i), fast);
                if i == 30 || i == 33 { c.hears([0.064; 2]) }
            });
            assert_eq!(crash.told.len(), 2);
            let [near, far] = felt(&all, crash.told[1].0, [415, 460]);
            assert!((34.5..36.5).contains(&near) && far > 33.0, "{near} {far}");
        }
    }

    /// Posts in quick succession, each of them reported as a contact: none is lost, and all after the first one are equally strong.
    #[test]
    fn each_of_several_contacts_in_a_row_is_an_impact() {
        for contact in &CONTACTS[..7] {
            for seed in 0..6 {
                let mut crash = Crash::new(2 * seed + 1);
                let all = contacts(&mut crash, *contact, 6, 19);
                assert_eq!(crash.told.len(), 6, "{contact:?}");
                for n in 0..6 {
                    let [near, far] = felt(&all, crash.told[n].0, [195 + 190 * n, 260 + 190 * n]);
                    let (least, most) = if n == 0 { (36.0, 46.0) } else { (34.0, 37.0) };
                    assert!((least..most).contains(&near) && far > 30.0, "{contact:?}, no. {n}: {near} {far}");
                }
            }
        }
    }
}
