//! A boat or a jet ski: its hull on the water. The events are detected in src/hull.rs.
//!
//! The title gives the controller every sound of the water at the hull, up to nine per second for as long as the boat moves.
//! Together they are a continuous murmur, which is left out ([`is_sailing`]).
//!
//! - The hull falls onto the water after a jump: one push in both hands with a crack at its peak, by the speed of the
//!   fall. It leaves no vibration behind (push.rs). The splash follows.
//! - The bow comes down on a wave: the water rushes along the hull. Most waves are not felt ([`Sea`]). A dry slap would be felt as a
//!   knock on wood.
//! - A sharp turn with the handbrake: the water rushes up as the stern breaks away, and goes on for as long as the hull slides
//!   sideways, the weaker the slower. It is stronger on the outer side. Single slaps would be felt as a rattle.
//!
//! The hand gets used to falls and to waves ([`Row`]): in a row each further one is weaker, and the waves are rarer.
//!
//! The water is that of the title's own sounds of the event (splash.rs). Without them it is generated: for a wave, the hull sinks in with
//! one soft pulse, and one noise swells and falls (hiss.rs); in a sharp turn the noise goes on.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use super::grain::{Grains, Shape::Round, hands};
use super::hiss::{Hiss, Swell as Rush};
use super::rain::{Dice, RATE, mix};
use super::push::{Push, Pushes};
use super::splash::{Event, Splash};
use super::{LOUDER, RING};

/// Level of the push and of the crack in it for a fall at the higher speed of [`FELL`], as a share of the range of the
/// actuators at 100%.
const SLAM: [f32; 2] = [0.84, 0.43];
/// Speeds of a fall (m/s), and the share of the level that belongs to each. The lowest share.
const FELL: [f32; 2] = [2.0, 3.5];
const SHARES: [f32; 2] = [0.4, 1.0];
const LEAST: f32 = 0.3;
/// Random variation of the levels.
const UNEVEN: f32 = 0.07;
/// A wave, or the water as the stern breaks away: the noise with its duration (s), its frequency at the crest and at the end
/// (Hz) and its level; and the hull that sinks in, one pulse without an edge, with its frequency (Hz) and level.
struct Water {
    long: f32,
    hz: [f32; 2],
    loud: f32,
    hull: (f32, f32),
}
/// A small, a middle and a big wave. The bigger, the lower and the longer.
const WAVES_ARE: [Water; 3] = [
    Water { long: 0.30, hz: [172.0, 126.0], loud: 0.22, hull: (86.0, 0.08) },
    Water { long: 0.38, hz: [160.0, 112.0], loud: 0.31, hull: (80.0, 0.12) },
    Water { long: 0.48, hz: [150.0, 100.0], loud: 0.42, hull: (74.0, 0.17) },
];
const AWAY_GOES: Water = Water { long: 0.42, hz: [165.0, 140.0], loud: 0.56, hull: (78.0, 0.18) };
/// Share of its duration in which such a noise rises, random variation of duration, frequency and level, and the lowest factor
/// by which the level varies irregularly within it.
const RISES: f32 = 0.20;
const UNLIKE: f32 = 0.10;
const FLOWS: f32 = 0.60;
/// The water while the hull slides sideways: its level at the least and at the full sideways speed, and its frequency there (Hz).
/// The level varies more, as the water breaks away in gusts.
const SLIDING: [(f32, f32); 2] = [(0.15, 138.0), (0.27, 162.0)];
const GUSTS: f32 = 0.45;
/// Position between the hands of the outer side of a turn, and of a wave that comes from one side only.
pub(super) const OUTWARDS: f32 = 0.65;
/// A sharp turn begins while the handbrake is on, and up to `HELD` (s) later: least horizontal and sideways speed (m/s), and
/// least rate of turn (rad/s). `ANEW`: minimum time from one to the next (s).
const AWAY: [f32; 3] = [4.0, 1.6, 0.35];
const HELD: f64 = 0.3;
const ANEW: f64 = 1.5;
/// It ends below the sideways speed `SLIDES` (m/s). Once the handbrake is off, it ends below that of [`AWAY`] already, and after
/// `COASTS` (s) at the latest: a normal curve may follow, in which the hull slides a little as well.
const SLIDES: f32 = 1.0;
const COASTS: f64 = 1.5;
/// Sideways speed for the full level of the water (m/s).
const FULLY: f32 = 5.0;

/// Classes of the waves: least speed at which the bow comes down (m/s), and least share of the waves of the last minute that
/// are smaller. Waves that differ by less than the share `ALIKE` count as equal.
const CLASSES: [(f32, f32); 3] = [(0.3, 0.0), (0.6, 0.6), (1.1, 0.88)];
const ALIKE: f32 = 0.06;
/// Range of the time without a wave of this class after a wave of at least its size (s).
const AGAIN: [[f64; 2]; 3] = [[15.0, 32.0], [7.0, 13.0], [3.5, 6.0]];
/// The time draws nearer to the end of its range for this long in the same sea (s), up to this share of the range.
const USED_TO: f64 = 180.0;
const AT_MOST: f64 = 0.7;
/// Waves are compared over this time (s). The sea is another one when their average size has changed by this factor.
const MINUTE: f64 = 60.0;
const ANOTHER: f32 = 1.5;
/// Minimum time between two waves of any size, and from the slam after a jump to the next wave (s).
const SEPARATE: f64 = 0.35;
/// A fall within this time (s) after another one belongs to it, unless it is faster by this factor. One that is faster by this factor
/// than all others of the row is felt in full.
const BELONGS: f64 = 2.0;
const FASTER: f32 = 1.3;

/// Number of falls or of waves in a row that are felt as they are, and the number from which on the hand is used to them; how much weaker
/// they are then (dB), and by which factor the time without a wave is longer. In between, all of this grows evenly.
const FRESH: f32 = 2.0;
const WORN: f32 = 6.0;
const WEAKER: f32 = 5.0;
const RARER: f64 = 1.6;
/// Time without one after which this begins to return, and after which all of it has returned (s).
const RETURNS: [f64; 2] = [8.0, 25.0];

/// The latest fall, wave and sharp turn: a counter, and in the low half the share of the level (0 to 255) and how much of it is left for
/// a hand that is used to falls (0 to 255); the side of the wave ([`aside`]), its class (2 bits), and how much of it is left (0 to 63); or
/// the outer side of the turn (0 left, 1 right).
static FALLS: AtomicU32 = AtomicU32::new(0);
static WAVES: AtomicU32 = AtomicU32::new(0);
static TURNS: AtomicU32 = AtomicU32::new(0);
/// How the hull slides sideways: the share of the level (1 to 255; 0: it does not) and, from bit 8 on, the outer side; and when
/// this was reported (frames of the ring). An older report than `EXPIRES` no longer counts, as the script does not run in a pause.
static SLIDES_NOW: AtomicU32 = AtomicU32::new(0);
static SLID: AtomicU64 = AtomicU64::new(0);
const EXPIRES: u64 = RATE as u64 / 4;
/// The player is in a boat or on a jet ski that has a propeller or a pump.
static SAILS: AtomicBool = AtomicBool::new(false);

/// Whether the state of the hull and of the levers is needed for the haptics.
pub(crate) fn wanted() -> bool {
    super::plays() && super::is_new() && strong().iter().any(|strong| *strong > 0.0)
}

/// Strength of a fall and of a wave as configured, 1 at 100%.
pub(super) fn strong() -> [f32; 2] {
    [crate::settings::haptics_hull(), crate::settings::haptics_swell()]
}

/// Called by the script in each frame: whether the player is in such a boat.
pub(crate) fn sails(is: bool) {
    SAILS.store(is, Relaxed);
}

/// Whether the player is in such a boat: the title's sounds of water are those at its hull then.
pub(super) fn is_sailing() -> bool {
    SAILS.load(Relaxed)
}

fn tell(to: &AtomicU32, low: u32) {
    to.store((to.load(Relaxed) & !0xFFFF).wrapping_add(0x1_0000) | low, Relaxed);
}

/// A side from -1 (left) to 1 (right) as a byte, and back.
fn aside(side: f32) -> u32 {
    (128.0 + 127.0 * side.clamp(-1.0, 1.0)) as u32
}

fn side(byte: u32) -> f32 {
    ((byte & 0xFF) as f32 - 128.0) / 127.0
}

/// Share of the level for a fall at this speed (m/s).
fn share(fell: f32) -> f32 {
    let part = (fell - FELL[0]) / (FELL[1] - FELL[0]);
    (SHARES[0] + (SHARES[1] - SHARES[0]) * part).clamp(LEAST, SHARES[1])
}

/// How much of a fall or of a wave is left for a hand that is this used to them (0 to 1).
fn left(used: f32) -> f32 {
    if crate::settings::haptics_habit() { 10f32.powf(-WEAKER * used / 20.0) } else { 1.0 }
}

/// The hull hits the water after a jump. `fell`: the speed of its fall (m/s); `used`: how much the hand is used to them ([`Sea::falls`]).
pub(crate) fn falls(fell: f32, used: f32) {
    tell(&FALLS, (255.0 * share(fell)) as u32 | ((255.0 * left(used)) as u32) << 8);
}

/// The bow comes down on a wave that is felt. `class`: 0 small, 1 middle, 2 big; `used`: how much the hand is used to them; `side`: from
/// -1 (left) to 1 (right).
pub(crate) fn slaps((class, used): (usize, f32), side: f32) {
    tell(&WAVES, aside(side) | (class as u32) << 8 | ((63.0 * left(used)) as u32) << 10);
}

/// The stern breaks away in a sharp turn. `right`: whether the right side is the outer one.
pub(crate) fn turns(right: bool) {
    tell(&TURNS, u32::from(right));
}

/// Called by the script in each frame: how the hull slides sideways ([`Slide::slides`]).
pub(crate) fn slides(how: Option<(bool, f32)>) {
    let now = how.map_or(0, |(right, share)| ((255.0 * share.clamp(0.0, 1.0)) as u32).max(1) | u32::from(right) << 8);
    SLIDES_NOW.store(now, Relaxed);
    SLID.store(RING.got(), Relaxed);
}

/// Falls, or waves that are felt, one after the other: their number, the highest speed of them (m/s), and the time of the last one (s).
/// A pause takes them away again.
#[derive(Clone, Copy)]
struct Row {
    many: f32,
    most: f32,
    last: f64,
}

impl Row {
    const NONE: Self = Self { many: 0.0, most: 0.0, last: f64::MIN };

    /// How many of them are left at this time (s).
    fn left(&self, at: f64) -> f32 {
        let [from, to] = RETURNS;
        self.many * (1.0 - ((at - self.last - from) / (to - from)).clamp(0.0, 1.0)) as f32
    }

    /// How much the hand is used to them when the next one comes at this time: 0 not at all, 1 fully.
    fn used(&self, at: f64) -> f32 {
        ((self.left(at) + 1.0 - FRESH) / (WORN - FRESH)).clamp(0.0, 1.0)
    }

    fn comes(&mut self, at: f64, fast: f32) {
        let left = self.left(at);
        *self = Self { many: (left + 1.0).min(WORN), most: if left > 0.0 { self.most.max(fast) } else { fast }, last: at };
    }
}

/// Which waves and falls are felt. The waves of a sea are alike, and the hand gets used to them: after one that is felt, those of the
/// same size and smaller ones are omitted for a while, the smaller the longer. A bigger one is always felt.
pub(crate) struct Sea {
    /// The waves of the last minute: time (s) and size (m/s).
    past: Vec<(f64, f32)>,
    /// The time from which on each class is felt again; when the last wave was felt; and until when none is.
    from: [f64; 3],
    felt: f64,
    waits: f64,
    /// Since when the sea has been the same, and the average size of its waves at that time.
    since: f64,
    usual: f32,
    /// The falls and the waves that were felt in a row.
    rows: [Row; 2],
    dice: Dice,
}

impl Sea {
    pub(crate) const NEW: Self = Self { past: Vec::new(), from: [0.0; 3], felt: f64::MIN, waits: f64::MIN, since: 0.0, usual: 0.0, rows: [Row::NONE; 2], dice: Dice(0x2545_F491_4F6C_DD1D) };

    /// Class of a wave by its size and by those of the last minute; None: it is too small.
    fn class(&self, size: f32) -> Option<usize> {
        let least = (1.0 + ALIKE) * size;
        let share = if self.past.is_empty() { 1.0 } else { self.past.iter().filter(|p| p.1 < least).count() as f32 / self.past.len() as f32 };
        (0..CLASSES.len()).rev().find(|&i| size >= CLASSES[i].0 && share >= CLASSES[i].1)
    }

    /// The bow comes down on a wave at this speed (m/s) at the time `at` (s). Returns its class if it is felt, and how much the hand is used
    /// to them (0 to 1).
    pub(crate) fn meets(&mut self, at: f64, size: f32) -> Option<(usize, f32)> {
        self.past.retain(|p| (0.0..MINUTE).contains(&(at - p.0)));
        let class = self.class(size);
        if size >= CLASSES[0].0 {
            self.past.push((at, size));
            let usual = self.past.iter().map(|p| p.1).sum::<f32>() / self.past.len() as f32;
            if !(self.usual / ANOTHER..=self.usual * ANOTHER).contains(&usual) {
                (self.since, self.usual) = (at, usual);
            }
        }
        let class = class.filter(|&class| at >= self.from[class] && at >= self.waits && at - self.felt >= SEPARATE)?;
        let used = self.rows[1].used(at);
        self.rows[1].comes(at, size);
        self.rests(at, class);
        Some((class, used))
    }

    /// After a wave of this class: when the waves up to its size are felt again.
    fn rests(&mut self, at: f64, class: usize) {
        self.felt = at;
        let used = ((at - self.since) / USED_TO).clamp(0.0, AT_MOST);
        let rarer = if crate::settings::haptics_habit() { 1.0 + (RARER - 1.0) * f64::from(self.rows[1].used(at)) } else { 1.0 };
        for (from, [least, most]) in self.from.iter_mut().zip(AGAIN).take(class + 1) {
            *from = at + rarer * (least + (most - least) * (used + (1.0 - used) * f64::from(self.dice.roll())));
        }
    }

    /// The hull falls onto the water after a jump, at this speed (m/s): for the waves, as after a big one. Returns how much the hand is used
    /// to falls (0 to 1). None: it belongs to the last one and is not felt.
    pub(crate) fn falls(&mut self, at: f64, fell: f32) -> Option<f32> {
        self.rests(at, CLASSES.len() - 1);
        let row = &mut self.rows[0];
        let faster = row.left(at) > 0.0 && fell >= FASTER * row.most;
        if !faster && at - row.last < BELONGS {
            return None;
        }
        let used = if faster { 0.0 } else { row.used(at) };
        row.comes(at, fell);
        Some(used)
    }

    /// How much the hand is used to a fall at this time (0 to 1): fully if it belonged to the last one.
    pub(crate) fn used(&self, at: f64) -> f32 {
        let row = &self.rows[0];
        if at - row.last < BELONGS { 1.0 } else { row.used(at) }
    }

    /// No wave is felt until then (s).
    pub(crate) fn waits(&mut self, until: f64) {
        self.waits = self.waits.max(until);
    }

    /// The waves of the last minute, for the log: their number, the sizes that a tenth, half and nine tenths of them do not
    /// reach, and the biggest one (m/s).
    pub(crate) fn told(&self, at: f64) -> (usize, [f32; 4]) {
        let mut all: Vec<f32> = self.past.iter().filter(|p| at - p.0 < MINUTE).map(|p| p.1).collect();
        all.sort_by(f32::total_cmp);
        let last = all.len().saturating_sub(1);
        (all.len(), [0.1, 0.5, 0.9, 1.0].map(|share| all.get((share * last as f32).round() as usize).copied().unwrap_or(0.0)))
    }
}

/// The motion of the hull in one frame, for [`Slide`].
#[derive(Clone, Copy)]
pub(crate) struct Goes {
    /// Time (s); whether the handbrake is on; and whether the hull is in the water.
    pub at: f64,
    pub hand: bool,
    pub wet: bool,
    /// Horizontal speed, and the sideways one, positive to the right (m/s); rate of turn, positive to the left (rad/s).
    pub fast: f32,
    pub across: f32,
    pub turns: f32,
}

/// A sharp turn with the handbrake: the stern breaks away outwards, and the hull slides sideways until it has slowed down. In a
/// normal curve it slides as well, but with the handbrake off this does not count.
pub(crate) struct Slide {
    /// When the handbrake was last on, and when the stern last broke away (s).
    hand: f64,
    broke: f64,
    /// The outer side of the present slide, and the share of the level of its water.
    on: Option<(bool, f32)>,
}

impl Slide {
    pub(crate) const NEW: Self = Self { hand: f64::MIN, broke: f64::MIN, on: None };

    /// The outer side of the present slide (true: the right one), and the share of the level of its water, 0 while the hull is in
    /// the air. None: the hull does not slide.
    pub(crate) fn slides(&self) -> Option<(bool, f32)> {
        self.on
    }

    /// Evaluates one frame. Returns the outer side when the stern breaks away.
    pub(crate) fn step(&mut self, now: Goes) -> Option<bool> {
        if now.hand {
            self.hand = now.at;
        }
        let ([fast, across, turns], right, off) = (AWAY, now.across > 0.0, now.at - self.hand);
        let least = if off <= HELD { SLIDES } else { across };
        let share = if now.wet { ((now.across.abs() - SLIDES) / (FULLY - SLIDES)).clamp(0.0, 1.0) } else { 0.0 };
        match self.on {
            Some((outer, _)) if outer != right || now.across.abs() < least || off > COASTS => self.on = None,
            Some((outer, _)) => self.on = Some((outer, share)),
            // The hull slides outwards: to the right in a turn to the left.
            None if off <= HELD && now.at - self.broke >= ANEW && now.wet && now.fast >= fast && now.across.abs() >= across && now.turns.abs() >= turns && right == (now.turns > 0.0) => {
                (self.broke, self.on) = (now.at, Some((right, share)));
                return Some(right);
            }
            None => {}
        }
        None
    }
}

pub(super) struct Hull {
    pushes: Pushes,
    grains: Grains,
    /// The water by the title's own sounds.
    splash: Splash,
    /// The generated water of waves and as the stern breaks away, and that along the hull while it slides sideways.
    water: Hiss,
    spray: Hiss,
    dice: Dice,
    last: [u32; 3],
    /// Number of falls, of the waves of each class, and of sharp turns, for the log; and for how long the hull slid sideways in all, and
    /// with the title's sounds of it (frames).
    told: [u32; 5],
    slid: [u64; 2],
}

impl Hull {
    pub(super) fn new(seed: u64) -> Self {
        Self {
            pushes: Pushes::new(), grains: Grains::new(seed), splash: Splash::new(), water: Hiss::new(seed.rotate_left(17), FLOWS), spray: Hiss::new(seed.rotate_left(31), GUSTS), dice: Dice(seed | 1),
            last: [&FALLS, &WAVES, &TURNS].map(|x| x.load(Relaxed)), told: [0; 5], slid: [0; 2],
        }
    }

    /// Called before each block of `frames`, whose first sample is frame `from` of the title's mixer. `strong`: the strengths as
    /// configured ([`strong`]); 0: nothing begins.
    pub(super) fn turn(&mut self, from: u64, frames: usize, strong: [f32; 2]) {
        let now = [&FALLS, &WAVES, &TURNS].map(|x| x.load(Relaxed));
        let was = std::mem::replace(&mut self.last, now);
        if now[0] != was[0] && strong[0] > 0.0 {
            self.falls((now[0] & 0xFF) as f32 / 255.0, (now[0] >> 8 & 0xFF) as f32 / 255.0 * strong[0]);
        }
        if now[1] != was[1] && strong[1] > 0.0 {
            self.meets((now[1] >> 8 & 3) as usize, side(now[1]), (now[1] >> 10 & 63) as f32 / 63.0 * strong[1]);
        }
        if now[2] != was[2] && strong[0] > 0.0 {
            self.breaks(if now[2] & 1 != 0 { 1.0 } else { -1.0 }, strong[0]);
        }
        let slides = SLIDES_NOW.load(Relaxed);
        let lasts = slides != 0 && RING.got().saturating_sub(SLID.load(Relaxed)) < EXPIRES;
        let slides = if lasts && strong[0] > 0.0 { Some((slides >> 8 & 1 != 0, (slides & 0xFF) as f32 / 255.0)) } else { None };
        self.goes(from, frames, SAILS.load(Relaxed) && super::is_new(), slides, strong);
    }

    /// The water after the events of this block. `sails`: whether the player is in such a boat; `slides`: how the hull slides sideways.
    fn goes(&mut self, from: u64, frames: usize, sails: bool, slides: Option<(bool, f32)>, strong: [f32; 2]) {
        let on = sails && strong[0].max(strong[1]) > 0.0;
        let along = slides.map(|(right, share)| (if right { OUTWARDS } else { -OUTWARDS }, share, strong[0]));
        if let Some(Event::Meets(class, side)) = self.splash.hears(from, frames, on, along) {
            self.slaps(class, side, strong[1]);
        }
        self.slides(slides, strong[0], frames);
    }

    /// The hull falls onto the water. `share`: that of the level ([`share`]).
    fn falls(&mut self, share: f32, strong: f32) {
        self.slams(share * strong);
        self.splash.opens(Event::Falls((share - LEAST) / (SHARES[1] - LEAST)), strong);
    }

    /// It meets a wave.
    fn meets(&mut self, class: usize, side: f32, strong: f32) {
        let class = class.min(WAVES_ARE.len() - 1);
        self.told[1 + class] += 1;
        if !self.splash.opens(Event::Meets(class, side), strong) {
            self.slaps(class, side, strong);
        }
    }

    /// The stern breaks away.
    fn breaks(&mut self, outer: f32, strong: f32) {
        self.told[4] += 1;
        if !self.splash.has() {
            self.rushes(&AWAY_GOES, outer, strong);
        }
    }

    /// The hull slides sideways: the outer side, and the share of the level.
    fn slides(&mut self, how: Option<(bool, f32)>, strong: f32, frames: usize) {
        let Some((right, share)) = how.filter(|_| strong > 0.0) else { return self.spray.holds([0.0; 2], 0.0) };
        super::power::whole(0.10);
        self.slid[0] += frames as u64;
        self.slid[1] += if self.splash.found() > 0.5 { frames as u64 } else { 0 };
        let [loud, hz] = [mix([SLIDING[0].0, SLIDING[1].0], share) * (1.0 - self.splash.found()), mix([SLIDING[0].1, SLIDING[1].1], share)];
        self.spray.holds(hands(if right { OUTWARDS } else { -OUTWARDS }).map(|hand| hand * loud * strong), hz);
    }

    fn slaps(&mut self, class: usize, side: f32, strong: f32) {
        self.rushes(&WAVES_ARE[class], side, strong);
    }

    /// Generated: the hull sinks in, and the water rushes along it.
    fn rushes(&mut self, of: &Water, side: f32, strong: f32) {
        let [long, pitch, loud] = [of.long, 1.0, strong].map(|value| value * self.grains.unlike(UNLIKE));
        super::power::whole(long);
        self.grains.hit(0.0, of.hull.0 * pitch, Round, of.hull.1 * loud, OUTWARDS * side);
        self.water.swell(Rush { after: 0.0, long, rises: RISES, hz: of.hz.map(|hz| hz * pitch), loud: hands(OUTWARDS * side).map(|hand| hand * of.loud * loud) });
    }

    fn slams(&mut self, loud: f32) {
        // An impact of the vehicle does not lower its level.
        super::power::whole(0.10);
        let loud = loud * (1.0 + UNEVEN * (2.0 * self.dice.roll() - 1.0));
        let at = Push::Heavy.lead();
        self.pushes.put(Push::Heavy, at, [loud * SLAM[0]; 2]);
        self.pushes.put(Push::Crack, at, [loud * SLAM[1]; 2]);
        self.told[0] += 1;
    }

    /// Expected level within `ahead` frames, in the title's mix.
    pub(super) fn soon(&self, ahead: i32) -> f32 {
        (self.pushes.loudest().max(self.grains.soon(ahead)).max(self.water.soon(ahead)).max(self.spray.soon(ahead)) / LOUDER).max(self.splash.level())
    }

    /// Adds all of them to `block`, at the level of the title's mix.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]]) {
        self.pushes.add(block, 1.0 / LOUDER);
        self.grains.add(block, 1.0 / LOUDER);
        self.water.add(block, 1.0 / LOUDER);
        self.spray.add(block, 1.0 / LOUDER);
        self.splash.add(block);
    }

    /// Summary for the log since the last call; None: no events.
    pub(super) fn told(&mut self) -> Option<String> {
        let (told @ [falls, small, middle, big, turns], slid) = (std::mem::take(&mut self.told), std::mem::take(&mut self.slid).map(|frames| frames as f32 / RATE));
        (told != [0; 5] || slid[0] > 0.0).then(|| format!("hull: {falls} falls onto the water, waves: {small} small, {middle} middle, {big} big; {turns} sharp turns, slid for {:.1} s, {:.1} s of it with the title's sounds", slid[0], slid[1]))
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt;
    use super::*;

    /// 200 ms from the beginning of an event on, as the actuators receive it.
    fn one(event: impl Fn(&mut Hull)) -> Vec<[f32; 2]> {
        let mut hull = Hull::new(7);
        event(&mut hull);
        let mut all = Vec::new();
        for _ in 0..20 {
            let mut block = [[0.0; 2]; 480];
            hull.add(&mut block);
            all.extend(block.map(|x| x.map(|x| x * LOUDER)));
        }
        assert!(hull.pushes.rests() && hull.grains.rests());
        all
    }

    /// Time in which the signal is stronger than a tenth of its peak (ms).
    fn lasts(of: &[[f32; 2]]) -> f32 {
        let size = |x: &[f32; 2]| x[0].abs().max(x[1].abs());
        let top = of.iter().map(size).fold(0.0, f32::max);
        let [from, to] = [of.iter().position(|x| size(x) > 0.1 * top), of.iter().rposition(|x| size(x) > 0.1 * top)].map(Option::unwrap);
        (to - from) as f32 / 48.0
    }

    /// The faster the fall, the stronger; one push in both hands, and nothing after it.
    #[test]
    fn one_slam_by_the_speed_of_the_fall() {
        assert_eq!([1.0, 1.7, 2.0, 2.75, 3.5, 6.0].map(|fell| (100.0 * share(fell)).round()), [30.0, 30.0, 40.0, 70.0, 100.0, 100.0]);
        let felt = [2.0, 2.5, 3.0, 3.5].map(|fell| {
            let all = one(|hull| hull.slams(share(fell)));
            assert!(all.iter().all(|x| x[0] == x[1] && x[0].abs() < 1.0) && lasts(&all) < 48.0, "{} ms", lasts(&all));
            felt::best(&all)
        });
        println!("a slam: {felt:.1?} dB");
        assert!(felt.windows(2).all(|w| w[1] > w[0] + 1.0) && (36.5..39.5).contains(&felt[0]) && (45.0..47.0).contains(&felt[3]), "{felt:?}");
    }

    /// One second from the beginning of an event on, as the actuators receive it.
    fn long(event: impl Fn(&mut Hull), seed: u64) -> Vec<[f32; 2]> {
        let mut hull = Hull::new(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        event(&mut hull);
        let mut all = Vec::new();
        for _ in 0..100 {
            let mut block = [[0.0; 2]; 480];
            hull.add(&mut block);
            all.extend(block.map(|x| x.map(|x| x * LOUDER)));
        }
        all
    }

    /// Strength in each hand (dB), and how much the level of the first 15 ms is below it.
    fn levels(of: &[[f32; 2]]) -> ([f32; 2], f32) {
        let hand = |hand: usize| of.iter().map(|x| x[hand]).collect::<Vec<_>>();
        let both = [0, 1].map(|n| felt::over(&hand(n)));
        let begins = felt::levels(&hand(usize::from(both[1] > both[0])), 3)[..12].iter().copied().fold(f32::MIN, f32::max);
        (both, both[0].max(both[1]) - begins)
    }

    /// The bigger the wave, the stronger and the longer: one swell without a hard beginning, in both hands, and stronger in the
    /// hand from whose side it comes.
    #[test]
    fn a_wave_is_water_that_rushes_along() {
        const MANY: u64 = 30;
        for (class, range, ms) in [(0, 26.0..28.5, 180.0..330.0), (1, 29.0..31.5, 230.0..430.0), (2, 32.0..34.5, 300.0..540.0)] {
            let (mut both, mut below, mut side, mut lasts_for) = ([0.0; 2], 0.0, [0.0; 2], [f32::MAX, 0.0]);
            for seed in 1..=MANY {
                let all = long(|hull| hull.slaps(class, 0.0, 1.0), seed);
                let (level, begins) = levels(&all);
                both = [0, 1].map(|n| both[n] + level[n] / MANY as f32);
                below += begins / MANY as f32;
                let ms = lasts(&all);
                lasts_for = [lasts_for[0].min(ms), lasts_for[1].max(ms)];
                let right = levels(&long(|hull| hull.slaps(class, 1.0, 1.0), seed)).0;
                side = [0, 1].map(|n| side[n] + right[n] / MANY as f32);
                assert!(all.iter().flatten().all(|x| x.abs() < 1.0));
            }
            println!("a wave {class}: {both:.1?} dB, {below:.1} dB less at first, {lasts_for:.0?} ms; from the right {side:.1?}");
            assert!(both.iter().all(|level| range.contains(level)) && below > 3.0, "{class}: {both:?} {below}");
            assert!(ms.contains(&lasts_for[0]) && ms.contains(&lasts_for[1]) && (4.0..9.0).contains(&(side[1] - side[0])), "{class}: {lasts_for:?} {side:?}");
        }
    }

    /// The water rushes up as the stern breaks away and goes on without gaps for as long as the hull slides, the weaker the slower,
    /// on the outer side. It is over 0.4 s after the slide. An old report no longer counts.
    #[test]
    fn a_sharp_turn_is_a_rush_of_water_that_goes_on() {
        for right in [false, true] {
            let mut hull = Hull::new(5);
            let mut all = Vec::new();
            hull.breaks(if right { 1.0 } else { -1.0 }, 1.0);
            for i in 0..400 {
                hull.slides(match i { 0..150 => Some((right, 1.0)), 150..300 => Some((right, 0.0)), _ => None }, 1.0, 480);
                let mut block = [[0.0; 2]; 480];
                hull.add(&mut block);
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
            }
            let hand = |n: usize| felt::levels(&all.iter().map(|x| x[n]).collect::<Vec<_>>(), 100);
            let (outer, inner) = (hand(usize::from(right)), hand(usize::from(!right)));
            let within = |of: &[f32], from: usize, to: usize| of[from..to].iter().fold((f32::MAX, f32::MIN), |(least, most), x| (least.min(*x), most.max(*x)));
            let (rush, fast, slow, over) = (within(&outer, 0, 400), within(&outer, 600, 1450), within(&outer, 1700, 2950), within(&outer, 3450, 3990));
            println!("a sharp turn: {rush:.1?}, then {fast:.1?}, slowly {slow:.1?} dB; the other hand {:.1?}", within(&inner, 600, 1450));
            assert!((29.0..35.0).contains(&rush.1) && fast.0 > 20.0 && fast.1 < 28.0 && slow.0 > 12.0 && slow.1 < fast.1 - 1.0 && over.1 < 0.0, "{rush:?} {fast:?} {slow:?} {over:?}");
            assert!(within(&inner, 600, 1450).1 < fast.1 - 3.0);
            assert!((3.0 - hull.slid[0] as f32 / RATE).abs() < 0.01 && hull.slid[1] == 0);
        }
        let mut hull = Hull::new(5);
        slides(Some((true, 1.0)));
        hull.turn(RING.got(), 480, [1.0; 2]);
        assert!(!hull.spray.rests());
        let nothing = [0.0; super::super::FRAME];
        (0..EXPIRES as usize / nothing.len() + 2).for_each(|_| RING.push(&nothing, &nothing));
        hull.turn(RING.got(), 480, [1.0; 2]);
        let mut block = vec![[0.0; 2]; 96_000];
        hull.add(&mut block);
        assert!(hull.spray.rests());
        slides(None);
    }

    /// With the title's sounds of the hull the generated water is left out: the splash follows the slam, a sharp turn is felt by them alone,
    /// and all of it stays within the range of the actuators.
    #[test]
    fn the_water_of_the_title_takes_the_place_of_the_generated_one() {
        use super::super::{FRAME, ahead, contacts::tests::plays, heard::What, latency};
        let noise = |seed: u32, long: f32| -> Vec<f32> {
            let (mut dice, mut kept) = (Grains::new(u64::from(seed)).dice, 0.0f32);
            (0..(long * RATE) as usize).map(|i| { kept += 0.13 * (2.0 * dice.roll() - 1.0 - kept); kept * (i as f32 / 960.0).min(1.0) }).collect()
        };
        let sounds = |wash: bool| {
            let wash = (0..if wash { 5 } else { 0 }).map(|i| (1.0 + 0.6 * i as f32, What::Bank(1605), noise(i, 0.8), 0.3, true));
            wash.chain([(0.25, What::Bank(1605), noise(9, 0.7), 0.5, true), (0.29, What::Bank(1605), noise(10, 1.2), 0.15, true)]).collect::<Vec<_>>()
        };
        let of = |wash: bool| {
            let _title = ahead::tests::title();
            latency::reset(31.0);
            let (mut hull, mut fell, mut broke) = (Hull::new(3), false, false);
            hull.goes(RING.got(), 240, true, None, [1.0; 2]);
            ahead::frame([1, 0, 0], true);
            let from = RING.got();
            let all = plays(4.0, sounds(wash), |at, block| {
                let t = (RING.got() - from) as f32 / RATE;
                if !fell && t >= 0.2 {
                    fell = true;
                    hull.falls(1.0, 1.0);
                }
                if !broke && t >= 2.0 {
                    broke = true;
                    hull.breaks(1.0, 1.0);
                }
                hull.goes(at, block.len(), true, (2.0..3.0).contains(&t).then_some((true, 1.0)), [1.0; 2]);
                assert!(!wash || hull.water.rests() && hull.spray.rests());
                hull.add(block);
            });
            hull.goes(RING.got(), 240, false, None, [1.0; 2]);
            (0..3).for_each(|_| { ahead::frame([0, 0, 0], true); RING.push(&[0.0; FRAME], &[0.0; FRAME]) });
            latency::reset(0.0);
            all
        };
        let level = |of: &[[f32; 2]], from: usize, to: usize| felt::levels(&of.iter().map(|x| x[1]).collect::<Vec<_>>(), 25)[from..to].iter().copied().fold(f32::MIN, f32::max);
        let (title, generated) = (of(true), of(false));
        let [slam, splash, turn] = [(200, 260), (290, 800), (2200, 2900)].map(|(from, to)| level(&title, from, to));
        println!("slam {slam:.1} dB, its splash {splash:.1}, a sharp turn {turn:.1}; generated {:.1}", level(&generated, 2200, 2900));
        assert!(slam > 39.0 && (33.0..38.5).contains(&splash) && (24.0..31.0).contains(&turn) && level(&title, 1100, 1950) < 10.0, "{slam} {splash} {turn} {}", level(&title, 1100, 1950));
        assert!(level(&generated, 2050, 2400) > 28.0 && level(&generated, 2500, 2900) > 20.0);
        assert!(title.iter().chain(&generated).flatten().all(|x| x.abs() < 1.0));
    }

    /// A turn as it goes: the hull slides more and more, then less and less as it slows down. Returns when the stern breaks away and
    /// to which side, and the share of the level in each frame of the slide.
    fn turned(fps: f64, hand: std::ops::Range<f64>, most: f32, rate: f32) -> (Vec<(f64, bool)>, Vec<(f64, bool, f32)>) {
        let (mut slide, mut breaks, mut all) = (Slide::NEW, Vec::new(), Vec::new());
        for i in 0..(8.0 * fps) as usize {
            let at = 50.0 + i as f64 / fps;
            let t = (at - 50.0) as f32;
            // The most sideways speed after 1 s, nothing left after 5 s.
            let part = if t < 1.0 { t } else { (1.0 - (t - 1.0) / 4.0).max(0.0) };
            let now = Goes { at, hand: hand.contains(&(at - 50.0)), wet: true, fast: 14.0 - 2.0 * t.min(5.0), across: most * part, turns: rate * part.max(0.2) };
            breaks.extend(slide.step(now).map(|right| (at - 50.0, right)));
            all.extend(slide.slides().map(|(right, share)| (at - 50.0, right, share)));
        }
        (breaks, all)
    }

    #[test]
    fn it_breaks_away_once_and_then_slides_until_it_is_slow() {
        for fps in [22.0, 30.0, 60.0, 120.0] {
            // The handbrake on until the hull has slowed down, or let go before: when the slide ends.
            for (most, rate, held, last) in [(6.0, 0.9, 8.0, 4.2..4.5), (-6.0, -0.9, 8.0, 4.2..4.5), (6.0, 0.9, 2.0, 3.2..3.7), (6.0, 0.9, 3.0, 3.8..4.2)] {
                let (breaks, slide) = turned(fps, 0.1..held, most, rate);
                let right = most > 0.0;
                assert!(breaks.len() == 1 && breaks[0].1 == right && (0.25..0.5).contains(&breaks[0].0), "{fps}: {breaks:?}");
                // Without a gap from there on, the most in the middle.
                assert!(slide.windows(2).all(|w| w[1].0 - w[0].0 < 1.5 / fps && w[1].1 == right) && slide[0].0 == breaks[0].0 && last.contains(&slide.last().unwrap().0), "{fps}, {held}: {:?}", slide.last());
                let top = slide.iter().map(|s| s.2).fold(0.0, f32::max);
                assert!(top == 1.0 && slide[0].2 < 0.5 && (held < 8.0 || slide.last().unwrap().2 < 0.05), "{fps}: {:?} {:?}", slide[0], slide.last());
            }
            // A normal curve, the handbrake without a curve, one that is pulled much too late or at a crawl: nothing.
            assert!([turned(fps, 9.0..9.1, 6.0, 0.9), turned(fps, 0.0..8.0, 1.0, 0.9), turned(fps, 0.0..8.0, 6.0, 0.2), turned(fps, 0.0..8.0, 6.0, -0.9)].iter().all(|(breaks, all)| breaks.is_empty() && all.is_empty()));
        }
    }

    /// Ten minutes of a sea with waves of random sizes, one per `every` seconds. Returns the felt ones: time and class.
    fn sails(seed: u64, every: f32, size: impl Fn(f64, &mut Dice) -> f32) -> Vec<(f64, usize)> {
        let (mut sea, mut dice, mut at) = (Sea::NEW, Dice(seed), 0.0);
        let mut all = Vec::new();
        while at < 600.0 {
            at += f64::from(every * (0.7 + 0.6 * dice.roll()));
            let size = size(at, &mut dice);
            all.extend(sea.meets(at, size).map(|(class, _)| (at, class)));
        }
        all
    }

    #[test]
    fn smaller_waves_in_a_row_become_weaker() {
        // Nothing in calm water, and only single small waves in a light sea.
        assert_eq!(sails(3, 0.8, |_, dice| 0.28 * dice.roll()), []);
        let light = sails(5, 0.8, |_, dice| 0.3 + 0.25 * dice.roll());
        assert!(light.iter().all(|w| w.1 == 0) && (18..40).contains(&light.len()), "{}", light.len());
        // In a rough one: after a wave none of its size or smaller within the shortest time of its class, and never two at once.
        let rough = sails(7, 0.8, |_, dice| (0.9 + 0.45 * dice.about()).max(0.0));
        for (i, &(at, class)) in rough.iter().enumerate() {
            for &(later, next) in &rough[i + 1..] {
                assert!(next > class || later - at >= AGAIN[next][0], "{class} at {at}, {next} at {later}");
            }
        }
        let count = |of: &[(f64, usize)]| [0, 1, 2].map(|class| of.iter().filter(|w| w.1 == class).count());
        let (many, some) = (count(&rough), count(&sails(9, 0.8, |_, dice| (0.65 + 0.25 * dice.about()).max(0.0))));
        println!("ten minutes: light {}, medium {some:?}, rough {many:?}", light.len());
        assert!(many[2] > 5 * many[1] && (45..75).contains(&rough.len()) && some[1] > 15 && some[2] > 10 && (40..75).contains(&some.iter().sum::<usize>()), "{some:?} {many:?}");
        // The same sea goes on: the times get longer. Another one begins: short again.
        let apart = |of: &[(f64, usize)], from: f64, to: f64| {
            let part: Vec<f64> = of.iter().map(|w| w.0).filter(|at| (from..to).contains(at)).collect();
            (part[part.len() - 1] - part[0]) / (part.len() - 1) as f64
        };
        let all: Vec<_> = (1..20).map(|seed| sails(seed, 0.4, |at, dice| if at < 300.0 { 0.31 + 0.02 * dice.roll() } else { 0.5 + 0.02 * dice.roll() })).collect();
        let mean = |from: f64, to: f64| all.iter().map(|w| apart(w, from, to)).sum::<f64>() / all.len() as f64;
        let [first, used, anew] = [mean(0.0, 90.0), mean(180.0, 300.0), mean(330.0, 420.0)];
        assert!(used > first + 2.0 && used < 30.0 && anew < used - 2.0, "{first} {used} {anew}");
    }

    /// Falls in a row: two as they are, then each one a little weaker, down to a level at which it is still felt. A faster one is felt in full,
    /// one right after another is not felt, and after a calm all is as at first. A wave does not count as a fall.
    #[test]
    fn falls_in_a_row_become_weaker() {
        let mut sea = Sea::NEW;
        let row: Vec<f32> = (0..8).map(|i| sea.falls(10.0 + 4.0 * f64::from(i), 2.5).expect("it is felt")).collect();
        assert_eq!(row, [0.0, 0.0, 0.25, 0.5, 0.75, 1.0, 1.0, 1.0]);
        assert_eq!((left(0.0), (100.0 * left(0.5)).round(), (100.0 * left(1.0)).round()), (1.0, 75.0, 56.0));
        assert_eq!((sea.falls(39.0, 2.9), sea.used(39.0), sea.falls(39.5, 4.0), sea.falls(43.0, 4.0)), (None, 1.0, Some(0.0), Some(1.0)));
        let used = |after: f64| Sea { past: vec![], ..Sea { rows: sea.rows, ..Sea::NEW } }.falls(43.0 + after, 4.0);
        assert!(used(8.0) == Some(1.0) && (0.2..0.6).contains(&used(16.0).unwrap()) && used(26.0) == Some(0.0));
        sea.past.clear();
        assert_eq!(sea.meets(120.0, 2.0), Some((2, 0.0)));
    }

    /// The slam after a jump counts as a big wave, and an impact keeps the waves away for a while.
    #[test]
    fn no_wave_on_top_of_a_slam() {
        let mut sea = Sea::NEW;
        let meets = |sea: &mut Sea, at, size| sea.meets(at, size).map(|(class, _)| class);
        sea.falls(10.0, 3.0);
        assert_eq!((meets(&mut sea, 10.5, 2.0), meets(&mut sea, 13.4, 2.5), meets(&mut sea, 16.1, 3.0)), (None, None, Some(2)));
        let mut sea = Sea::NEW;
        sea.waits(20.0);
        assert_eq!((meets(&mut sea, 19.9, 2.0), meets(&mut sea, 20.1, 2.1), meets(&mut sea, 20.2, 9.0)), (None, Some(2), None));
        // A bigger one is felt although a smaller one has just been.
        let mut sea = Sea::NEW;
        assert_eq!([(1.0, 0.4), (1.5, 0.45), (2.0, 0.8), (2.5, 0.9), (3.0, 1.5), (3.5, 1.6)].map(|(at, size)| meets(&mut sea, at, size)), [Some(0), None, Some(1), None, Some(2), None]);
    }
}
