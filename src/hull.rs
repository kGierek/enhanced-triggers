//! Effects of boats and jet skis on L2 and R2 (see craft.rs). R2 is the throttle lever ahead, L2 the one astern.
//!
//! - Setting off: the resistance of R2 increases while the bow rises. When the hull starts to plane, it disappears for
//!   a moment, and R2 is light afterwards.
//! - Jumps ([`is_jump`]): while the hull is in the air, the lever that drives the boat has no resistance. As it lands, both
//!   triggers have one thump, according to its vertical speed, and a propeller that has water again makes the lever heavier
//!   for a moment. Of jumps in a row each one has less of this, and soon nothing. Waves and small hops have no effect on the
//!   triggers: at speed they come every second.
//! - Gear: a lever clicks when its gear is engaged out of neutral. Between ahead and astern, the engine has to slow
//!   down first: the other lever is stiff until the gear changes, and has no resistance for a moment when it does.
//! - Aground: both levers are stiff.
//!
//! haptics/hull.rs adds the hull that falls onto the water after a jump, single waves under the bow ([`Bow`]), and a sharp turn
//! with the handbrake.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use crate::craft::{GAP, Look, Over, Set, Sinks, by_level, hard, note, thump};
use crate::haptics::hull::{Goes, Sea, Slide};

/// Positions of a lever (of 255): pulled at all; pulled far enough to set off; and past the click, where the gear is
/// engaged.
const TOUCHED: u8 = 10;
const GOES: u8 = 60;
const IS_IN: u8 = 102;
/// The boat is in neutral once both levers have been released for this long (s) while it moves at less than this speed
/// (m/s).
const NEUTRAL: f64 = 3.0;
const DRIFTS: f32 = 3.0;
/// `HOLDS`: maximum time (s) for which a lever is stiff because the other gear is still engaged. `WAS_HELD`: minimum
/// time (s) for which it has to be pulled against that gear, so that its resistance disappears for a moment when the
/// gear changes.
const HOLDS: f64 = 4.0;
const WAS_HELD: f64 = 0.05;

/// Times (s). `IS_UP`: minimum time for which the hull has to be out of the water until the lever has no resistance; a hop is over
/// by then. `BANG`: duration of the thump on both triggers, for a normal and for a hard landing. `BITES`: duration of the higher
/// resistance as the propeller has water again, and then of half of it.
const IS_UP: f64 = 0.25;
const BANG: [f64; 2] = [0.11, 0.16];
const BITES: f64 = 0.22;
/// A jump: at least this long out of the water (s), or at least this speed of the fall (m/s).
const JUMP: (f64, f32) = (0.35, 3.0);
/// Share of a landing on the triggers that is left when the hand is used to them ([`Sea::falls`]); a thump below the strength
/// `LEAST` (of 8) is left out, and then the lever keeps its resistance in the next jump, too.
const LEFT: f32 = 0.35;
const LEAST: u8 = 3;

/// Diagnostic builds: the type of the records of the hull's motion.
const RECORD: u8 = 27;

/// Distance from the centre of a boat and of a jet ski to the part of the bow that hits the waves (m).
const BOW: [f32; 2] = [3.5, 1.2];
/// Minimum speed (m/s) at which the bow meets waves.
const UNDER_WAY: f32 = 5.0;
/// A wave stops the fall of the bow: it takes this share of its speed away within this time (s).
const STOPPED: f32 = 0.3;
const WITHIN_A_WAVE: f32 = 0.2;
/// The horizontal speed differs by at least this much (m/s) from its average over the last moments (s): an impact, and for
/// this long (s) no wave.
const STRUCK: f32 = 1.5;
const MOMENTS: f32 = 0.1;
const AFTER_IT: f64 = 0.5;
/// The side of a slap: how much faster one side of the hull comes down than the other, half a beam (m) from its centre,
/// relative to the bow; and at most this side.
const BEAM: f32 = 1.2;
const ASIDE: f32 = 0.4;

/// Usual speed at which a hull starts to plane (m/s), until it is known for the model; and the speed from which on it
/// is planing in any case.
const PLANES: f32 = 8.0;
const PLANES_AT_LAST: f32 = 10.0;
/// Below this speed (m/s) a hull is never planing.
const NEVER_BEFORE: f32 = 5.0;
/// Criteria for planing: the bow has risen by at least this angle (degrees), and has come down again by at least this
/// share of it; or the submerged share of the hull has dropped below this share of its initial value.
const BOW_UP: f32 = 2.5;
const BOW_DOWN: f32 = 0.35;
const OUT_BY: f32 = 0.6;
/// Time constant of the smoothing that removes the waves from both values (s).
const SMOOTH: f32 = 0.3;
/// Duration for which a lever has no resistance when the hull starts to plane or the gear changes (s).
const GIVES_WAY: f64 = 0.13;
/// If the hull does not start to plane: time after which the resistance of R2 decreases, and duration of the decrease
/// (s).
const TIRES: [f64; 2] = [6.0, 4.0];

/// Phases from standstill to planing.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Start {
    Rests,
    /// Time of the start; pitch of the bow and submerged share of the hull at that time; highest pitch since then; and
    /// progress towards planing (0 to 1).
    Climbs { since: f64, nose: f32, deep: Option<f32>, top: f32, share: f32 },
    Planes,
}

/// The landing after a jump: its time, the speed of the fall (m/s), and how much the hand is used to them (0 to 1).
#[derive(Clone, Copy, PartialEq, Debug)]
struct Down {
    at: f64,
    fell: f32,
    used: f32,
}

/// Strength of the thump of a landing (of 8), for this level of the option. 0: it is left out.
fn thumps(fell: f32, used: f32, level: u8) -> u8 {
    let strong = (f32::from(hard(fell, level)) * (1.0 - (1.0 - LEFT) * used)).round() as u8;
    if strong < LEAST { 0 } else { strong }
}

const LONG_AGO: f64 = -100.0;

/// Diagnostic builds: the handbrake from when it is on until the slide is over. Its beginning (s) and the speed then (m/s);
/// who said so ([`Look::hand`]); the highest sideways speed (m/s) and rate of turn (rad/s); after which time and at which
/// values of both the stern broke away; for how long the hull slid sideways (s); and when it was last on.
struct Held {
    since: f64,
    fast: f32,
    by: [bool; 2],
    most: [f32; 2],
    broke: Option<(f64, [f32; 2])>,
    slid: f32,
    off: f64,
}

/// The bow of a boat under way: as it comes down on a wave, the water stops its fall. That is the moment of the slap.
#[derive(Clone, Copy)]
struct Bow {
    /// The highest speed of the present fall (m/s, downwards), and the time since then (s).
    fall: f32,
    since: f32,
    /// This fall has been evaluated.
    over: bool,
}

impl Bow {
    const NEW: Self = Self { fall: 0.0, since: 0.0, over: false };

    /// The bow is in the air at this vertical speed (m/s): nothing stops it.
    fn falls(&mut self, up: f32) -> Option<f32> {
        *self = Self { fall: if up < 0.0 { self.fall.max(-up) } else { 0.0 }, ..Self::NEW };
        None
    }

    /// Evaluates one frame in the water. `up`: vertical speed of the bow (m/s); `took`: time since the last frame (s). Returns
    /// the speed of a fall that a wave stops now (m/s).
    fn step(&mut self, up: f32, took: f32) -> Option<f32> {
        if -up > self.fall {
            *self = Self { fall: -up, ..Self::NEW };
            return None;
        }
        self.since += took;
        let stopped = !self.over && self.fall > 0.0 && -up <= (1.0 - STOPPED) * self.fall;
        self.over |= stopped;
        let is = (stopped && self.since <= WITHIN_A_WAVE).then_some(self.fall);
        if up >= 0.0 {
            *self = Self::NEW;
        }
        is
    }
}

pub(crate) struct Hull {
    last: Option<Look>,
    /// Highest speed of the fall over the last moments.
    sinks: Sinks,
    /// Since when the hull has been out of the water, and how much the hand is used to its falls (0 to 1).
    left: Option<(f64, f32)>,
    down: Option<Down>,
    /// Position of R2; pitch of the bow and submerged share of the hull, both smoothed.
    gas: u8,
    nose: f32,
    deep: Option<f32>,
    start: Start,
    gave: f64,
    /// Lever whose gear is engaged according to the positions of the levers (0: L2, 1: R2), and since when both have
    /// been released. The same according to the title; since when the other lever has been pulled against it; and the
    /// lever whose gear was engaged last, with the time.
    gear: Option<usize>,
    free: Option<f64>,
    turns: Option<usize>,
    held: Option<f64>,
    went_in: (usize, f64),
    /// Speed at which each model starts to plane (m/s); and the course of the current start, for the log.
    models: Vec<(u64, f32)>,
    went: Vec<[f32; 3]>,
    /// The bow, which of its waves are felt, a sharp turn, and the title's time for all of them (s); and the average horizontal
    /// speed (m/s).
    bow: Bow,
    sea: Sea,
    slide: Slide,
    time: f64,
    goes: f32,
    /// The title has stated under way that the handbrake is off. Before that, its statement does not count: it may always be the
    /// same for this boat.
    loose: bool,
    /// For the log: the waves felt of each class, and when the last summary was written (s).
    felt: [u32; 3],
    told: f64,
    /// For the log: the handbrake while it is on.
    hand: Option<Held>,
}

/// Whether a landing `flew` seconds after the hull has left the water, at this speed (m/s), is that of a jump.
fn is_jump(flew: f64, fell: f32) -> bool {
    flew >= JUMP.0 || fell >= JUMP.1
}

impl Hull {
    pub(crate) const NEW: Self = Self {
        last: None, sinks: Sinks::NEW, left: None, down: None, gas: 0, nose: 0.0, deep: None, start: Start::Rests, gave: LONG_AGO,
        gear: None, free: None, turns: None, held: None, went_in: (0, LONG_AGO), models: Vec::new(), went: Vec::new(),
        bow: Bow::NEW, sea: Sea::NEW, slide: Slide::NEW, time: 0.0, goes: 0.0, loose: false, felt: [0; 3], told: 0.0, hand: None,
    };

    /// Processes one frame.
    pub(crate) fn see(&mut self, look: Look) {
        let was = self.last.replace(look).filter(|w| w.model == look.model && (0.0..GAP).contains(&(look.at - w.at)));
        let Some(was) = was else {
            let (models, sea) = (std::mem::take(&mut self.models), std::mem::replace(&mut self.sea, Sea::NEW));
            *self = Self { last: Some(look), nose: look.nose(), deep: look.deep, models, gas: self.gas, turns: look.forward.map(usize::from), sea, time: self.time, goes: look.flat(), felt: self.felt, told: self.told, ..Self::NEW };
            return;
        };
        // In slow motion the hull moves more slowly by the clock, but not by the title's speeds.
        let took = (look.at - was.at) as f32 * crate::tempo::pace();
        self.time += f64::from(took);
        self.gears(look);
        let fell = self.sinks.see(look.speed[2], look.at);
        match look.out {
            Some(out) if out > 0.0 => _ = self.left.get_or_insert((look.at - f64::from(out), self.sea.used(self.time))),
            Some(_) => {
                if let Some((left, _)) = self.left.take() {
                    // In the title's time: the same hop takes longer in slow motion.
                    let flew = (look.at - left) * f64::from(crate::tempo::pace());
                    if is_jump(flew, fell) {
                        self.lands(look, flew, fell);
                    }
                }
            }
            None => self.left = None,
        }
        if took > 0.0 {
            self.turns(was, look, took);
            self.meets(was, look, took);
        }
        let part = ((look.at - was.at) as f32 / SMOOTH).min(1.0);
        self.nose += (look.nose() - self.nose) * part;
        self.deep = match (self.deep, look.deep) {
            (Some(was), Some(is)) => Some(was + (is - was) * part),
            (_, is) => is,
        };
        self.starts(look);
    }

    /// For the haptics: a sharp turn with the handbrake. `was`: the last frame; `took`: the title's time since then (s).
    fn turns(&mut self, was: Look, look: Look, took: f32) {
        let ([x, y, _], [a, b, _]) = (look.ahead, was.ahead);
        let turns = (a * y - b * x).atan2(a * x + b * y) / took;
        let across = look.speed[0] * look.right[0] + look.speed[1] * look.right[1];
        self.loose |= !look.hand[0] && look.flat() >= UNDER_WAY;
        let hand = look.hand[1] || look.hand[0] && self.loose;
        let turn = self.slide.step(Goes { at: self.time, hand, wet: look.out.is_none_or(|out| out == 0.0), fast: look.flat(), across, turns });
        if let Some(right) = turn {
            crate::haptics::hull::turns(right);
        }
        let slides = self.slide.slides();
        crate::haptics::hull::slides(slides);
        if slides.is_some() {
            // The water of the slide takes the place of the waves.
            self.sea.waits(self.time + AFTER_IT);
        }
        if crate::haptics::measure::ON {
            self.tells(look, hand, [across, turns], turn.is_some(), took);
        }
    }

    /// Diagnostic builds: one line for each time the handbrake was on under way.
    fn tells(&mut self, look: Look, hand: bool, now: [f32; 2], breaks: bool, took: f32) {
        let time = self.time;
        if hand && look.flat() > 2.0 {
            self.hand.get_or_insert(Held { since: time, fast: look.flat(), by: [false; 2], most: [0.0; 2], broke: None, slid: 0.0, off: time }).off = time;
        }
        let Some(held) = &mut self.hand else { return };
        (0..2).for_each(|i| (held.by[i], held.most[i]) = (held.by[i] | look.hand[i], if now[i].abs() > held.most[i].abs() { now[i] } else { held.most[i] }));
        if breaks {
            held.broke = Some((time - held.since, now));
        }
        if self.slide.slides().is_some() {
            held.slid += took;
        }
        if !hand && self.slide.slides().is_none() && time - held.off > 0.5 {
            let Held { since, fast, by, most, broke, slid, off } = *held;
            self.hand = None;
            note(|| format!("the handbrake of a boat was on for {:.2} s from {fast:.0} m/s on (by the title {}, by its button {}); at most {:.1} m/s sideways and {:.2} rad/s; the stern broke away after {broke:.2?} and slid for {slid:.1} s", off - since, by[0], by[1], most[0], most[1]));
        }
    }

    /// For the haptics: whether the bow comes down on a wave in this frame. `was`: the last one; `took`: the title's time since
    /// then (s).
    fn meets(&mut self, was: Look, look: Look, took: f32) {
        let bow = BOW[usize::from(crate::ride::jetski())];
        let up = look.speed[2] + bow * (look.ahead[2] - was.ahead[2]) / took;
        if (look.flat() - self.goes).abs() >= STRUCK {
            self.sea.waits(self.time + AFTER_IT);
        }
        self.goes += (look.flat() - self.goes) * (took / MOMENTS).min(1.0);
        // Nothing stops the bow in the air.
        let wet = look.out.is_none_or(|out| out == 0.0);
        if crate::haptics::measure::ON {
            let numbers = [took, up, if look.hand[0] { 1.0 } else { 0.0 } + if look.hand[1] { 2.0 } else { 0.0 }, look.out.unwrap_or(-1.0), look.deep.unwrap_or(-1.0), look.right[2], look.ahead[0], look.ahead[1], look.ahead[2], look.speed[0], look.speed[1], look.speed[2]];
            crate::haptics::measure::note(RECORD, &numbers.map(f32::to_le_bytes).concat());
            if look.flat() >= UNDER_WAY && self.time - self.told >= 30.0 {
                self.told = self.time;
                let (many, sizes) = self.sea.told(self.time);
                note(|| format!("waves of the last minute: {many}, their sizes {sizes:.2?} m/s, {:.0} m/s fast; felt so far {:?}", look.flat(), self.felt));
            }
        }
        let Some(size) = (if wet { self.bow.step(up, took) } else { self.bow.falls(up) }).filter(|_| look.flat() >= UNDER_WAY) else { return };
        if let Some((class, used)) = self.sea.meets(self.time, size) {
            // The side that comes down faster: with a positive value the right one rises.
            let rolls = BEAM * (look.right[2] - was.right[2]) / took;
            let side = (-rolls / size).clamp(-ASIDE, ASIDE);
            crate::haptics::hull::slaps((class, used), side);
            self.felt[class] += 1;
            static LINES: AtomicU32 = AtomicU32::new(0);
            if crate::haptics::measure::ON && LINES.fetch_add(1, Relaxed) < 150 {
                note(|| format!("a wave of {size:.2} m/s, class {class}, side {side:.2}, used to it {used:.2}, {:.0} m/s fast", look.flat()));
            }
        }
    }

    /// The hull lands after a jump of `flew` seconds, at this vertical speed (m/s).
    fn lands(&mut self, look: Look, flew: f64, fell: f32) {
        let used = self.sea.falls(self.time, fell);
        if let Some(used) = used {
            self.down = Some(Down { at: look.at, fell, used });
            crate::haptics::hull::falls(fell, used);
        }
        note(|| format!("a boat is down after {flew:.2} s out of the water, at {fell:.1} m/s, {:.0} m/s fast; used to it: {used:.2?}", look.flat()));
    }

    /// Tracks which gear is engaged according to the title.
    fn gears(&mut self, look: Look) {
        let is = look.forward.map(usize::from);
        if let (Some(was), Some(is)) = (self.turns, is)
            && was != is
        {
            let held = self.held.take().map(|since| look.at - since);
            if held.is_some_and(|held| held >= WAS_HELD) {
                self.went_in = (is, look.at);
            }
            note(|| format!("a boat's gear is in for {} now; the lever was held for {held:.2?} s, {:.0} m/s fast", if is == 1 { "ahead" } else { "astern" }, look.flat()));
        }
        self.turns = is;
    }

    /// Speed at which this model starts to plane (m/s).
    fn planes_at(&self, model: u64) -> f32 {
        self.models.iter().find(|m| m.0 == model).map_or(PLANES, |m| m.1)
    }

    fn starts(&mut self, look: Look) {
        // Speed in the direction of the bow, as drifting does not count.
        let along = look.speed[0] * look.ahead[0] + look.speed[1] * look.ahead[1];
        self.start = match self.start {
            Start::Rests if self.gas >= GOES && along < NEVER_BEFORE => {
                self.went.clear();
                Start::Climbs { since: look.at, nose: self.nose, deep: self.deep, top: self.nose, share: 0.0 }
            }
            // The boat was already moving when the player entered it.
            Start::Rests if along >= PLANES_AT_LAST => Start::Planes,
            Start::Planes if along < DRIFTS => Start::Rests,
            Start::Climbs { .. } if self.gas < GOES / 2 && along < DRIFTS => Start::Rests,
            Start::Climbs { since, nose, deep, top, share } => {
                let top = top.max(self.nose);
                if self.went.len() < 24 && look.at - since >= 0.25 * self.went.len() as f64 {
                    self.went.push([along, self.nose, self.deep.unwrap_or(-1.0)]);
                }
                let bow = top - nose >= BOW_UP && top - self.nose >= BOW_DOWN * (top - nose);
                let out = deep.zip(self.deep).is_some_and(|(was, is)| was > 0.05 && is < OUT_BY * was);
                if along >= NEVER_BEFORE && (bow || out) || along >= PLANES_AT_LAST {
                    self.over(look, along, look.at - since, [bow, out]);
                    Start::Planes
                } else {
                    // While R2 is held, the progress only increases, even if the boat slows down.
                    let is = (along / self.planes_at(look.model)).clamp(0.0, 1.0);
                    Start::Climbs { since, nose, deep, top, share: if self.gas >= GOES { share.max(is) } else { is } }
                }
            }
            as_it_was => as_it_was,
        };
    }

    /// The hull starts to plane at the speed `along`.
    fn over(&mut self, look: Look, along: f32, took: f64, by: [bool; 2]) {
        let known = along.clamp(NEVER_BEFORE, PLANES_AT_LAST);
        match self.models.iter_mut().find(|m| m.0 == look.model) {
            Some(model) => model.1 += 0.5 * (known - model.1),
            None => self.models.push((look.model, known)),
        }
        if self.gas >= GOES {
            self.gave = look.at;
        }
        let went = &self.went;
        note(|| format!("a boat is over its own wave at {along:.1} m/s after {took:.1} s, by its bow {}, by the water {}; every quarter of a second its speed, bow and depth: {went:.1?}", by[0], by[1]));
    }

    /// Current effects on L2 and R2. `jet`: a jet ski, whose pump can draw in air. `fan`: an airboat, which has no
    /// propeller in the water.
    pub(crate) fn feel(&mut self, at: f64, pulls: [u8; 2], set: Set, jet: bool, fan: bool) -> [Option<Over>; 2] {
        self.gas = pulls[1];
        let Some(look) = self.last.filter(|l| at - l.at < GAP) else { return [None; 2] };
        self.shifts(at, pulls, look.flat());
        let mut has = [None; 2];
        if set.hump > 0 {
            has[1] = self.climbs(at, pulls[1], set.hump);
        }
        // An airboat has no gear, only a fan.
        if set.gear > 0 && !fan {
            for (i, slot) in has.iter_mut().enumerate() {
                *slot = self.shift(at, i, pulls[i], set.gear).or(*slot);
            }
        }
        // On a beach or a sandbank the levers do not move the boat.
        if set.aground > 0 && look.aground {
            return [Some(Over::Stiff(1, by_level(set.aground, [8.0, 10.0, 14.0]) as u8)); 2];
        }
        if set.waves > 0 {
            has = self.jumps(at, pulls, set.waves, jet, fan, has);
        }
        has
    }

    /// Determines the engaged gear from the positions of the levers.
    fn shifts(&mut self, at: f64, pulls: [u8; 2], fast: f32) {
        let way = usize::from(pulls[1] >= pulls[0]);
        if pulls[way] >= IS_IN {
            (self.gear, self.free) = (Some(way), None);
        } else if pulls[way] >= TOUCHED {
            self.free = None;
        } else if at - *self.free.get_or_insert(at) >= NEUTRAL && fast < DRIFTS {
            self.gear = None;
        }
        // The lever that is pulled belongs to the gear that is not engaged.
        if pulls[way] >= TOUCHED && self.turns.is_some_and(|turns| turns != way) {
            self.held.get_or_insert(at);
        } else {
            self.held = None;
        }
    }

    /// Effect of the gear on the lever `i` at the position `pull`.
    fn shift(&self, at: f64, i: usize, pull: u8, level: u8) -> Option<Over> {
        if self.went_in.0 == i && at - self.went_in.1 < GIVES_WAY {
            return Some(Over::Free);
        }
        // In neutral, or if the title does not report the gear: a click. Past the click, the lever has the other
        // effects.
        if self.gear.is_none() || self.turns.is_none() {
            return (self.gear != Some(i) && pull < IS_IN).then(|| Over::Click(by_level(level, [4.0, 6.0, 10.0]) as u8));
        }
        let held = self.turns != Some(i) && self.held.is_none_or(|since| at - since < HOLDS);
        held.then(|| Over::Stiff(1, by_level(level, [6.0, 8.0, 12.0]) as u8))
    }

    /// Effect on R2 between standstill and planing.
    fn climbs(&self, at: f64, r2: u8, level: u8) -> Option<Over> {
        if r2 < TOUCHED {
            return None;
        }
        if at - self.gave < GIVES_WAY {
            return Some(Over::Free);
        }
        let Start::Climbs { since, share, .. } = self.start else { return None };
        let tired = 0.65 * ((at - since - TIRES[0]) / TIRES[1]).clamp(0.0, 1.0) as f32;
        // A fifth of the added resistance is there at once, and all of it just before the hull starts to plane.
        let more = by_level(level, [4.0, 6.0, 10.0]) * (0.2 + 0.8 * share) * (1.0 - tired);
        Some(Over::Heavier(more.round() as u8))
    }

    /// Effects of a jump on both levers. `has`: their other effects.
    fn jumps(&self, at: f64, pulls: [u8; 2], level: u8, jet: bool, fan: bool, mut has: [Option<Over>; 2]) -> [Option<Over>; 2] {
        // The lever that drives the boat.
        let way = usize::from(pulls[1] >= pulls[0]);
        let drives = pulls[way] >= TOUCHED && !fan;
        if let Some(down) = self.down {
            let strong = thumps(down.fell, down.used, level);
            let over = down.at + BANG[usize::from(strong >= 6)];
            if strong > 0 && at < over {
                return [Some(thump(strong)); 2];
            }
            // The thump comes first, then the resistance of the propeller. The pump of a jet ski has none.
            if strong > 0 && drives && !jet && self.left.is_none() && at - over < 2.0 * BITES {
                let heavy = by_level(level, [4.0, 6.0, 10.0]);
                has[way] = Some(Over::Heavier(if at - over < BITES { heavy } else { 0.5 * heavy } as u8));
            }
        }
        // Counted up to the last frame, as it is not known whether the hull is still in the air after it.
        if drives && self.left.zip(self.last).is_some_and(|((left, used), look)| look.at - left >= IS_UP && thumps(JUMP.1, used, level) > 0) {
            has[way] = Some(Over::Free);
        }
        has
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trigger::{Trigger, encode, strengths};

    const ALL: Set = Set::ALL;
    const BOAT: Look = Look { model: 9, out: Some(0.0), deep: Some(0.4), ..Look::NOTHING };
    /// The levers of a boat by default: light from half of the pull.
    const LIGHT: Trigger = Trigger::Feedback { position: 5, strength: 1 };

    /// A lever with this effect: its resistance in the third zone and at the end (in steps of the controller), and
    /// whether it vibrates.
    fn felt(over: Option<Over>) -> ([f32; 2], bool) {
        let lever = encode(LIGHT);
        let bytes = over.map_or(lever, |over| over.on(lever));
        let half = bytes[0] == encode(Trigger::Halves([1; 10]))[0];
        let all = strengths(&bytes).map(|s| f32::from(s) * if half { 0.5 } else { 1.0 });
        ([all[2], all[9]], bytes[0] == 0x26)
    }

    fn new() -> Hull {
        Hull::NEW
    }

    type Told = Vec<(f64, [([f32; 2], bool); 2])>;

    fn ride(hull: &mut Hull, fps: f64, seconds: f64, (set, jet): (Set, bool), goes: impl Fn(f64) -> (Look, [u8; 2])) -> Told {
        let (mut told, mut next, mut t, mut pulls) = (vec![], 0.0, 0.0, [0; 2]);
        while t < seconds {
            if t >= next {
                let (look, now) = goes(t);
                (pulls, next) = (now, next + (1.0 + 0.3 * (t * 41.0).sin()) / fps);
                hull.see(Look { at: 100.0 + t, ..look });
            }
            told.push((t, hull.feel(100.0 + t, pulls, set, jet, false).map(felt)));
            t += 0.005;
        }
        told
    }

    const FPS: [f64; 4] = [22.0, 40.0, 60.0, 120.0];
    const ONLY: Set = Set { waves: 0, hump: 0, gear: 0, aground: 0, ..ALL };

    fn bow(degrees: f32) -> [f32; 3] {
        [0.0, degrees.to_radians().cos(), degrees.to_radians().sin()]
    }

    /// Full ahead from standstill at 1 s. The bow rises by 7 degrees up to 8 m/s, and then comes down.
    fn sets_off(t: f64) -> (Look, [u8; 2]) {
        let fast = (2.4 * (t - 1.0)).clamp(0.0, 22.0) as f32;
        let nose = if fast < 8.0 { 1.0 + 7.0 * fast / 8.0 } else { (8.0 - 2.5 * (fast - 8.0)).max(2.5) };
        // Small waves all the time.
        let wave = (t * 5.0).sin() as f32;
        (Look { speed: [0.0, fast, 0.3 * wave], ahead: bow(nose + 0.5 * wave), ..BOAT }, [0, if t >= 1.0 { 255 } else { 0 }])
    }

    #[test]
    fn the_bow_comes_up_and_the_hull_gives_way_onto_its_own_wave() {
        for fps in FPS {
            let mut hull = Hull::NEW;
            let run = |hull: &mut Hull| ride(hull, fps, 14.0, (Set { hump: 2, ..ONLY }, false), sets_off);
            let told = run(&mut hull);
            let r2 = |told: &Told, t: f64| told.iter().find(|r| r.0 >= t).unwrap().1[1].0[1];
            let gives = |told: &Told| told.iter().find(|r| r.0 > 1.1 && r.1[1].0[1] == 0.0).expect("it gives way").0;
            // The resistance increases to at least 2.5 steps above that of the lever. Between 8.5 and 10 m/s it
            // disappears for a moment, and the lever is light afterwards.
            let climbs = [1.2, 2.0, 2.8, 3.6, 4.2].map(|t| r2(&told, t));
            assert!(climbs.windows(2).all(|w| w[1] >= w[0]) && climbs[0] < 2.1 && climbs[4] >= 3.5, "{fps}: {climbs:?}");
            let gave = gives(&told);
            assert!((1.0 + 8.5 / 2.4..1.0 + 10.1 / 2.4).contains(&gave), "{fps}: {gave}");
            assert!(r2(&told, gave + 0.1) == 0.0 && told.iter().filter(|r| r.0 > gave + 0.14).all(|r| r.1[1].0[1] == 1.0), "{fps}");
            // In the second run the speed is known, and the full resistance is reached just before it.
            hull.start = Start::Rests;
            let again = run(&mut hull);
            assert_eq!(r2(&again, gives(&again) - 0.1), 4.0, "{fps}");
            // L2 is not affected, nor is R2 with the option off.
            assert!(told.iter().all(|r| r.1[0].0[1] == 1.0) && ride(&mut new(), fps, 14.0, (ONLY, false), sets_off).iter().all(|r| r.1[1].0[1] == 1.0));
        }
    }

    /// If the bow does not move, planing is detected by the submerged share of the hull, and otherwise by the speed.
    /// The resistance disappears once per start.
    #[test]
    fn planing_is_detected_without_a_movement_of_the_bow() {
        let gives = |told: &Told| told.windows(2).filter(|w| w[1].1[1].0[1] == 0.0 && w[0].1[1].0[1] > 0.0).map(|w| w[1].0).collect::<Vec<_>>();
        let runs = |deep: fn(f32) -> f32| {
            ride(&mut new(), 40.0, 14.0, (Set { hump: 2, ..ONLY }, false), move |t| {
                let fast = (2.0 * (t - 1.0)).clamp(0.0, 20.0) as f32;
                (Look { speed: [0.0, fast, 0.0], deep: Some(deep(fast)), ..BOAT }, [0, 255])
            })
        };
        let [water, speed] = [runs(|v| 0.4 - 0.03 * v.min(10.0)), runs(|_| 0.4)].map(|told| gives(&told));
        assert!(water.len() == 1 && (3.6..4.4).contains(&water[0]) && speed.len() == 1 && (5.99..6.05).contains(&speed[0]), "{water:?} {speed:?}");
    }

    #[test]
    fn a_released_throttle_has_no_weight_and_on_a_slow_ride_it_decreases() {
        // The boat stays at 4 m/s, half of the speed for planing, while R2 is held.
        let told = ride(&mut new(), 40.0, 20.0, (Set { hump: 2, ..ONLY }, false), |t| (Look { speed: [0.0, (t as f32).min(4.0), 0.0], ..BOAT }, [0, if t < 15.0 { 120 } else { 0 }]));
        let r2 = |t: f64| told.iter().find(|r| r.0 >= t).unwrap().1[1].0[1];
        assert!(r2(5.0) >= 2.5 && r2(12.0) <= 2.0 && r2(16.0) == 1.0, "{} {} {}", r2(5.0), r2(12.0), r2(16.0));
    }

    /// Full ahead at 20 m/s. At 2 s the boat leaves the water for `out` seconds, and lands with the speed that it has
    /// reached by then.
    fn hops(out: f64) -> impl Fn(f64) -> (Look, [u8; 2]) {
        move |t| {
            let flies = (2.0..2.0 + out).contains(&t);
            let up = if flies { (0.5 * 9.8 * out - 9.8 * (t - 2.0)) as f32 } else { 0.0 };
            (Look { speed: [0.0, 20.0, up], out: Some(if flies { (t - 2.0 + 0.004) as f32 } else { 0.0 }), ..BOAT }, [0, 255])
        }
    }

    #[test]
    fn a_jump_has_no_resistance_then_a_thump_and_a_heavier_lever() {
        for fps in FPS {
            let bang = |out: f64| {
                let told = ride(&mut new(), fps, 5.0, (Set { waves: 2, ..ONLY }, false), hops(out));
                let r2 = |t: f64| told.iter().find(|r| r.0 >= t).unwrap().1[1].0[1];
                let bangs: Vec<f64> = told.iter().filter(|r| r.1[0].1 && r.1[1].1).map(|r| r.0).collect();
                assert!(told.iter().all(|r| r.1[0].1 == r.1[1].1), "in both of them or in none");
                assert!(r2(2.2) == 1.0 && r2(2.0 + 0.95 * out) == 0.0, "{fps}: it falls into nothing");
                let (first, last) = (bangs[0], *bangs.last().unwrap());
                assert!((2.0 + out..2.0 + out + 0.07).contains(&first) && (0.09..0.17).contains(&(last - first)), "{fps}: {first} {last}");
                // The higher resistance, then half of what was added, then that of the lever.
                assert_eq!([0.05, 0.3, 0.6].map(|t| r2(last + t)), [4.0, 2.5, 1.0], "{fps}");
                told.iter().filter(|r| r.1[0].1).map(|r| r.1[0].0[1]).fold(0.0, f32::max)
            };
            // The boat lands at 1.7 m/s after 0.35 s, at 4.4 m/s after 0.9 s, and at 7.3 m/s after 1.5 s.
            let how = [0.35, 0.9, 1.5].map(bang);
            assert!(how[0] <= 5.0 && how[0] >= 4.0 && how[1] == 7.0 && how[2] == 8.0, "{fps}: {how:?}");
        }
        // A jet ski: its pump never makes the lever heavier.
        let told = ride(&mut new(), 60.0, 5.0, (Set { waves: 2, ..ONLY }, true), hops(0.6));
        assert_eq!([2.2, 2.4, 2.65, 2.9].map(|t| told.iter().find(|r| r.0 > t).unwrap().1[1]), [([0.0, 1.0], false), ([0.0; 2], false), ([6.0, 6.0], true), ([0.0, 1.0], false)]);
    }

    /// Small hops, the waves that the hull rides up and down, and one that it slams into without leaving the water.
    #[test]
    fn waves_have_no_effect_on_the_levers() {
        for fps in FPS {
            let only = (Set { waves: 2, ..ONLY }, false);
            let still = |goes: &dyn Fn(f64) -> (Look, [u8; 2])| ride(&mut new(), fps, 12.0, only, goes).iter().all(|r| r.1 == [([0.0, 1.0], false); 2]);
            assert!(still(&hops(0.24)), "{fps}");
            assert!(still(&|t| (Look { speed: [0.0, 15.0, 2.5 * (t * 4.0).sin() as f32], out: Some(if (t * 3.0).fract() < 0.3 { 0.01 } else { 0.0 }), ..BOAT }, [0, 255])), "{fps}");
            assert!(still(&|t| (Look { speed: [0.0, 15.0, if t < 2.0 { 0.0 } else if t < 2.3 { -10.0 * (t - 2.0) as f32 } else { (-3.0 + 80.0 * (t - 2.3) as f32).min(1.0) }], ..BOAT }, [0, 255])), "{fps}");
        }
    }

    /// Jumps of `long` seconds at these times (s). Returns the strength of the thump after each of them (of 8; 0: none), and the resistance of R2
    /// just before the landing.
    fn jumps(at: &[f64], long: f64) -> Vec<[f32; 2]> {
        let told = ride(&mut new(), 60.0, at.last().unwrap() + 2.0, (Set { waves: 2, ..ONLY }, true), |t| {
            let flies = at.iter().map(|from| t - from).find(|since| (0.0..long).contains(since));
            (Look { speed: [0.0, 20.0, flies.map_or(0.0, |since| (4.9 * long - 9.8 * since) as f32)], out: Some(flies.map_or(0.0, |since| since as f32 + 0.004)), ..BOAT }, [0, 255])
        });
        at.iter().map(|from| {
            let thump = told.iter().filter(|r| (from + long..from + long + 0.3).contains(&r.0) && r.1[1].1).map(|r| r.1[1].0[1]).fold(0.0, f32::max);
            [thump, told.iter().find(|r| r.0 >= from + long - 0.05).unwrap().1[1].0[1]]
        }).collect()
    }

    /// The hand gets used to jumps in a row: each thump is weaker than the one before it, and then there is none, and the lever keeps its
    /// resistance in the air as well. After a calm all is as at first.
    #[test]
    fn jumps_in_a_row_have_less_and_less_effect() {
        let row: Vec<f64> = (0..8).map(|i| 2.0 + 3.0 * f64::from(i)).collect();
        let all = jumps(&row, 0.6);
        let thumps: Vec<f32> = all.iter().map(|x| x[0]).collect();
        assert!(thumps[0] == thumps[1] && thumps[..5].windows(2).skip(1).all(|w| w[1] < w[0]) && thumps[4] == 3.0 && thumps[5..] == [0.0; 3], "{thumps:?}");
        assert!(all.iter().all(|&[thump, r2]| r2 == if thump > 0.0 { 0.0 } else { 1.0 }), "{all:?}");
        // One that comes 26 s after the last one of them.
        assert_eq!(jumps(&[row.clone(), vec![49.5]].concat(), 0.6).last(), Some(&all[0]));
        // Two within a moment are one.
        assert_eq!(jumps(&[2.0, 3.2], 0.6).iter().map(|x| x[0]).collect::<Vec<_>>(), [thumps[0], 0.0]);
    }

    /// The levers are pulled one after the other. They click only when another gear is engaged.
    #[test]
    fn the_gear_clicks_as_it_goes_in() {
        let only = Set { gear: 2, ..ONLY };
        let mut hull = Hull::NEW;
        let mut at = 100.0;
        let mut pull = |pulls: [u8; 2], seconds: f64| {
            let mut has = [None; 2];
            for _ in 0..(seconds / 0.02) as u32 {
                at += 0.02;
                hull.see(Look { at, ..BOAT });
                has = hull.feel(at, pulls, only, false, false);
            }
            has.map(|has| felt(has).0[0] > 0.0)
        };
        assert_eq!(pull([0, 0], 1.0), [true, true], "out of gear");
        assert_eq!([pull([0, 90], 0.1), pull([0, 180], 0.1), pull([0, 60], 0.1), pull([0, 200], 0.1)], [[true, true], [true, false], [true, false], [true, false]], "ahead, and it stays in");
        assert_eq!([pull([0, 0], 0.5), pull([90, 0], 0.1), pull([150, 0], 0.1), pull([0, 0], 0.5)], [[true, false], [true, false], [false, true], [false, true]], "astern");
        assert_eq!([pull([0, 90], 0.1), pull([0, 255], 0.1)], [[false, true], [true, false]], "and ahead again");
        assert_eq!(pull([0, 0], 4.0), [true, true], "it lies there");
        // The rest of the lever remains unchanged.
        assert_eq!(felt(Some(Over::Click(6))).0, [3.0, 1.0]);
    }

    /// Of 18 landings on a lightly rough sea, those of the four real jumps.
    #[test]
    fn a_jump_is_long_or_deep() {
        let all = [
            (0.24, 2.7), (0.24, 3.4), (0.20, 2.5), (0.27, 2.4), (0.23, 2.7), (0.35, 2.2), (0.15, 1.2), (0.29, 2.9), (0.26, 1.3), (0.16, 2.3), (0.39, 2.8), (0.19, 2.0), (0.24, 1.5), (0.15, 1.8),
            (0.41, 2.3), (0.24, 2.1), (0.14, 1.9), (0.18, 1.4),
        ];
        assert_eq!(all.into_iter().filter(|&(flew, fell)| is_jump(flew, fell)).collect::<Vec<_>>(), [(0.24, 3.4), (0.35, 2.2), (0.39, 2.8), (0.41, 2.3)]);
    }

    /// The bow in a sea of one wave length: each wave is met once, at the moment at which its fall is stopped, at any frame
    /// rate. `high`: amplitude of the movement of the bow (m/s).
    #[test]
    fn a_wave_is_met_as_the_bow_comes_down_on_it() {
        for fps in FPS {
            for (hz, high) in [(1.0, 0.4), (1.4, 1.0), (2.2, 2.0)] {
                let (mut bow, mut t) = (Bow::NEW, 0.0f64);
                let mut met: Vec<(f64, f32)> = vec![];
                while t < 10.0 {
                    let took = (1.0 + 0.3 * (t * 41.0).sin()) / fps;
                    t += took;
                    let up = high * (std::f64::consts::TAU * hz * t).cos();
                    met.extend(bow.step(up as f32, took as f32).map(|size| (t, size)));
                }
                assert!((10.0 * hz - 1.5..10.0 * hz + 1.5).contains(&(met.len() as f64)), "{fps} {hz}: {}", met.len());
                for &(at, size) in &met {
                    // The fall is fastest after half a wave; the lowest point of the bow is a quarter of a wave later.
                    let after = (at * hz).fract() / hz - 0.5 / hz;
                    assert!((0.0..0.25 / hz + 1.5 / fps).contains(&after) && size > 0.75 * high as f32 && size <= high as f32, "{fps} {hz}: {after} {size}");
                }
            }
            // The bow sinks slowly as the throttle is closed: no wave.
            let mut bow = Bow::NEW;
            assert!((0..200).all(|i| bow.step(-0.6 * (-((i as f32 / fps as f32 - 0.8) / 0.5).powi(2)).exp(), 1.0 / fps as f32).is_none()), "{fps}");
        }
    }

    /// The hull keeps its course for a moment as the bow turns: with the handbrake it slides to the outer side, whichever way the
    /// boat goes. No wave is felt meanwhile. Without the handbrake there is no slide.
    #[test]
    fn a_sharp_turn_slides_to_the_outer_side() {
        // The heading turns by this rate (rad/s, positive: to the left) from 1 s on, and the course follows it 0.6 s later.
        let slides = |rate: f64, from: f64, hand: [f64; 2], fps: f64| {
            let (mut hull, mut outer) = (Hull::NEW, vec![]);
            for i in 0..(4.0 * fps) as usize {
                let t = i as f64 / fps;
                let way = |t: f64| from + rate * (t - 1.0).max(0.0);
                let ([to, course], up) = ([way(t), way(t - 0.6)], (t * 9.0).sin() as f32);
                let look = Look {
                    at: 100.0 + t, right: [to.cos() as f32, to.sin() as f32, 0.0], ahead: [-to.sin() as f32, to.cos() as f32, 0.0],
                    speed: [-12.0 * course.sin() as f32, 12.0 * course.cos() as f32, up], hand: hand.map(|from| t > from), ..BOAT
                };
                hull.see(look);
                outer.push((t, hull.slide.slides().map(|on| on.0), hull.felt.iter().sum::<u32>()));
            }
            outer
        };
        for (rate, right) in [(0.9, true), (-0.9, false)] {
            for (from, fps) in [(0.0, 30.0), (2.0, 60.0), (3.1, 25.0), (-2.5, 120.0)] {
                // By its button, or by the title's statement.
                for hand in [[9.0, 1.2], [1.2, 9.0]] {
                    let with = slides(rate, from, hand, fps);
                    let first = with.iter().find(|s| s.1.is_some()).expect("it slides");
                    assert!((1.2..1.35).contains(&first.0) && with.iter().filter(|s| s.0 >= first.0).all(|s| s.1 == Some(right) && s.2 == first.2), "{rate} {from}: {first:?}");
                }
                // Neither, or a statement that is always the same.
                for hand in [[9.0, 9.0], [-1.0, 9.0]] {
                    let without = slides(rate, from, hand, fps);
                    assert!(without.iter().all(|s| s.1.is_none()) && without.last().unwrap().2 > 0);
                }
            }
        }
    }

    /// What is felt under way: single waves, none in the air, none at a crawl, none together with an impact.
    #[test]
    fn only_waves_that_the_hull_meets_under_way() {
        // Waves of 1.4 m/s at the bow, from the pitch alone. Returns the number of waves that count within a minute.
        let count = |fast: f32, out: f32, breaks: bool| -> [u32; 2] {
            let mut hull = Hull::NEW;
            for i in 0..1800 {
                let t = f64::from(i) / 30.0;
                let nose = 3.0 * (std::f64::consts::TAU * 1.2 * t).sin() as f32;
                let fast = if breaks && i % 6 < 3 { fast - 4.0 } else { fast };
                hull.see(Look { at: 100.0 + t, speed: [0.0, fast, 0.0], ahead: bow(nose), out: Some(out), ..BOAT });
            }
            [hull.sea.told(hull.time).0 as u32, hull.felt.iter().sum::<u32>()]
        };
        let [met, felt] = count(12.0, 0.0, false);
        assert!((68..74).contains(&met) && (8..18).contains(&felt), "{met} {felt}");
        assert_eq!((count(4.0, 0.0, false), count(12.0, 0.5, false), count(12.0, 0.0, true)[1]), ([0, 0], [0, 0], 0));
    }

    /// Full ahead, then L2: the title lets the engine slow down before it changes the gear. Until then L2 is stiff, and
    /// its resistance ends in the frame of the change. After that the same with R2.
    #[test]
    fn the_gear_changes_when_the_title_changes_it() {
        let only = (Set { gear: 2, ..ONLY }, false);
        let goes = |astern: f64, ahead: f64| {
            move |t: f64| {
                let pulls = if t < 2.0 { [0, 255] } else if t < 6.0 { [160, 0] } else { [0, 200] };
                (Look { speed: [0.0, 9.0, 0.0], forward: Some(!(astern..ahead).contains(&t)), ..BOAT }, pulls)
            }
        };
        for fps in FPS {
            let told = ride(&mut new(), fps, 9.0, only, goes(3.1, 6.6));
            let is = |lever: usize, t: f64| told.iter().find(|r| r.0 >= t).unwrap().1[lever].0;
            // Four steps, from the first zones on. The resistance is there even before L2 is pulled, so that the finger
            // meets it in time.
            assert_eq!([1.0, 2.1, 3.0].map(|t| is(0, t)), [[4.0, 4.0]; 3], "{fps}");
            let gave = |lever: usize, from: f64| told.iter().filter(|r| r.0 > from && r.1[lever].0 == [0.0; 2]).map(|r| r.0).collect::<Vec<_>>();
            let l2 = gave(0, 0.0);
            assert!((3.1..3.17).contains(&l2[0]) && (0.1..0.14).contains(&(l2.last().unwrap() - l2[0])), "{fps}: {l2:?}");
            assert_eq!(([3.5, 5.0].map(|t| is(0, t)), [1.0, 1.9].map(|t| is(1, t))), ([[0.0, 1.0]; 2], [[0.0, 1.0]; 2]), "{fps}: and then the levers as ever");
            let r2 = gave(1, 3.5);
            assert!((6.6..6.67).contains(&r2[0]) && is(1, 6.4) == [4.0; 2] && is(1, 7.5) == [0.0, 1.0], "{fps}: {r2:?}");
        }
        // If the gear never changes, the lever does not remain stiff.
        let told = ride(&mut new(), 40.0, 9.0, only, |t| (Look { speed: [0.0, 9.0, 0.0], forward: Some(true), ..BOAT }, if t < 1.0 { [0, 255] } else { [255, 0] }));
        assert_eq!([3.0, 5.5].map(|t| told.iter().find(|r| r.0 >= t).unwrap().1[0].0), [[4.0, 4.0], [0.0, 1.0]]);
        // Out of neutral both levers click, whichever gear the title reports, and neither loses its resistance.
        let rests = ride(&mut new(), 40.0, 5.0, only, |t| (Look { forward: Some(t > 4.42), ..BOAT }, if t < 4.4 { [0, 0] } else { [0, 80] }));
        assert_eq!([3.5, 4.41, 4.8].map(|t| rests.iter().find(|r| r.0 >= t).unwrap().1.map(|l| l.0)), [[[3.0, 1.0]; 2]; 3]);
    }

    #[test]
    fn aground_both_levers_are_stiff() {
        let lies = |t: f64| (Look { aground: (1.0..3.0).contains(&t), ..BOAT }, [0, 255]);
        let told = ride(&mut new(), 40.0, 5.0, (Set { aground: 2, ..ONLY }, false), lies);
        let is = |t: f64| told.iter().find(|r| r.0 >= t).unwrap().1.map(|l| l.0);
        assert_eq!([0.5, 2.0, 4.0].map(is), [[[0.0, 1.0]; 2], [[5.0, 5.0]; 2], [[0.0, 1.0]; 2]]);
        assert!(ride(&mut new(), 40.0, 5.0, (ONLY, false), lies).iter().all(|r| r.1.map(|l| l.0) == [[0.0, 1.0]; 2]));
    }
}
