//! Haptic effects for feeding and petting animals. The game has no controller haptics for these interactions.
//! src/animals.rs detects them once per frame; this module turns them into short grains (grain.rs).
//!
//! Purring (cat, while petted or fed): a cat purrs at about 25 to 28 pulses per second, modulated by its breathing. Each pulse
//! is a separate, soft grain at 132 to 152 Hz that has decayed before the next one starts: a fine flutter, not a tone.
//! At the resonance of the controller (57 Hz) the same pulses would merge into a low hum. Exhaling is longer, lower
//! and stronger than inhaling, with a short pause after each. The effect fades in after contact, builds up over several
//! breaths, is strongest near the head and fades out within one second after contact ends.
//!
//! Feeding: groups of licks (four small grains each, 2 to 4 per second) separated by pauses, and an occasional nose
//! contact before a group. A cat purrs once per feeding, in the pause after the first group.
//!
//! Petting a dog: one short grain per detected pat and a few light ones per detected rub or stroke, in the hand that performs
//! it and at the time of the motion. If no motion is detected, a default rhythm is used. In addition, the dog's tail taps
//! from time to time. Other animals use the same effect without the tail and at a slower rate.
//!
//! No grain is below 90 Hz: contact with fur is light, and low frequencies are felt as a push.

use std::sync::atomic::{AtomicU64, Ordering::*};

use super::grain::{Grains, Shape, Shape::*};
use super::rain::RATE;
use super::{LOUDER, RING};

/// Effect set for the animal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Species {
    Cat,
    Dog,
    /// Horses and all other animals.
    Other,
}
use Species::*;
const SPECIES: [Species; 3] = [Cat, Dog, Other];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Action {
    /// The animal eats from the player's hand.
    Feeding = 1,
    Petting,
}
use Action::*;

/// State of the interaction in one game frame.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Contact {
    pub species: Species,
    pub action: Action,
    /// The active hand is the right one.
    pub right: bool,
    /// The hand (petting) or the mouth (feeding) is in contact now.
    pub touching: bool,
    /// Speed of the hand relative to the animal (m/s).
    pub speed: f32,
    /// Position of the hand along the body: 0 at the head, 1 at the base of the tail.
    pub along: f32,
}

/// One movement of a hand on the animal, between two turning points or stops.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Motion {
    pub right: bool,
    /// Towards the body (a pat) rather than along it.
    pub inward: bool,
    /// Distance (m) and mean speed (m/s).
    pub distance: f32,
    pub speed: f32,
}

/// The latest `Contact`: payload in the low 24 bits, mixer time (`Ring::got`) above them. 0: no interaction.
static CONTACT: AtomicU64 = AtomicU64::new(0);
/// Motions not yet consumed by the audio thread, in the same format. 0: free slot.
static MOTIONS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
const TIME_SHIFT: u32 = 24;
/// A contact older than this is ignored (samples, 0.3 s): the script is paused or no longer reports.
const STALE: u64 = 14_400;

/// Quantises `x` to 0..=255 for a full scale of `max`.
fn pack(x: f32, max: f32) -> u64 {
    (x / max * 255.0).round().clamp(0.0, 255.0) as u64
}
fn unpack(n: u64, max: f32) -> f32 {
    (n & 0xFF) as f32 / 255.0 * max
}
/// Full scale of the packed speed (m/s) and distance (m).
const MAX_SPEED: f32 = 2.55;
const MAX_DISTANCE: f32 = 1.0;

impl Contact {
    fn number(self) -> u64 {
        self.species as u64 | (self.action as u64) << 2 | u64::from(self.right) << 4 | u64::from(self.touching) << 5 | pack(self.speed, MAX_SPEED) << 8 | pack(self.along, 1.0) << 16
    }

    fn of(n: u64) -> Option<Self> {
        let action = match n >> 2 & 3 {
            1 => Feeding,
            2 => Petting,
            _ => return None,
        };
        let species = *SPECIES.get((n & 3) as usize)?;
        Some(Self { species, action, right: n >> 4 & 1 != 0, touching: n >> 5 & 1 != 0, speed: unpack(n >> 8, MAX_SPEED), along: unpack(n >> 16, 1.0) })
    }
}

/// Script thread: called every frame during an interaction, and once with `None` when it ends.
pub(crate) fn set(contact: Option<Contact>) {
    CONTACT.store(contact.map_or(0, |c| c.number() | RING.got() << TIME_SHIFT), Relaxed);
}

/// Script thread: a motion that ended `ago` seconds before now. Dropped if all slots are in use.
pub(crate) fn push(motion: Motion, ago: f32) {
    let at = RING.got().saturating_sub((ago * RATE) as u64);
    let n = 1 | u64::from(motion.right) << 1 | u64::from(motion.inward) << 2 | pack(motion.distance, MAX_DISTANCE) << 8 | pack(motion.speed, MAX_SPEED) << 16 | at << TIME_SHIFT;
    let _ = MOTIONS.iter().any(|slot| slot.compare_exchange(0, n, Release, Relaxed).is_ok());
}

fn next_motion() -> Option<Motion> {
    let n = MOTIONS.iter().map(|m| if m.load(Relaxed) != 0 { m.swap(0, Acquire) } else { 0 }).find(|n| *n != 0)?;
    Some(Motion { right: n >> 1 & 1 != 0, inward: n >> 2 & 1 != 0, distance: unpack(n >> 8, MAX_DISTANCE), speed: unpack(n >> 16, MAX_SPEED) })
}

/// Tests: exclusive access to the state shared between the threads.
#[cfg(test)]
pub(crate) fn lock() -> std::sync::MutexGuard<'static, ()> {
    super::tests::one()
}

/// Tests: the latest contact and all pending motions.
#[cfg(test)]
pub(crate) fn told() -> (Option<Contact>, Vec<Motion>) {
    (Contact::of(CONTACT.load(Relaxed)), std::iter::from_fn(next_motion).collect())
}

// Grain levels are relative to the actuators' full scale at 100 %. Reference levels in dB above the perception
// threshold (felt.rs): footsteps 14 to 22, weapon wheel tick 27. Single grains here are 25 to 28 dB, repeated ones
// at least 21 dB.

/// One breathing phase of the purr: duration (s), pulses per second at its start and end, pitch (Hz), level, and the pause
/// after it (s).
struct Breath {
    duration: f32,
    rate: [f32; 2],
    hz: f32,
    level: f32,
    pause: f32,
}
/// Exhale, inhale.
const BREATHS: [Breath; 2] = [Breath { duration: 0.82, rate: [26.0, 24.4], hz: 132.0, level: 0.126, pause: 0.07 }, Breath { duration: 0.58, rate: [27.0, 28.0], hz: 152.0, level: 0.092, pause: 0.13 }];
/// Number of phases in one contact; after them the cat is silent until it is touched anew.
const PHASES: u32 = 4;
/// Number of phases in one feeding, after the first group of licks. The next group waits until they have ended: a lick has about
/// the pitch and the level of these pulses and would not stand out among them.
const FED_PHASES: u32 = 3;
/// Shortest time from the end of that purr to the next lick (s).
const AFTER_PURR: f32 = 0.35;
/// Parts of a phase used for its fade-in and fade-out, and the level at its very start and end, relative to its middle.
const FADES: [f32; 2] = [0.20, 0.30];
const EDGE: f32 = 0.20;
/// Random variation (+/-) of the phase duration, pulse interval, grain pitch and grain level.
const JITTER: [f32; 4] = [0.08, 0.05, 0.05, 0.12];
/// Pan towards the active hand; the other one receives 72 %.
const PAN: f32 = 0.35;
/// Contact time before the purr starts (s), fade-in time constant (s), hold after contact is lost (s) and fade-out time
/// constant (s).
const ONSET: f32 = 0.20;
const FADE_IN: f32 = 0.45;
const HOLD: f32 = 0.22;
const FADE_OUT: f32 = 0.30;
/// Initial level relative to the full one, and time constants (s) of the build-up during contact and the decay after it.
const START: f32 = 0.62;
const BUILD_UP: f32 = 2.4;
const DECAY: f32 = 6.0;
/// Level reduction at the base of the tail, and increase at a hand speed of 0.5 m/s.
const TAIL_LOSS: f32 = 0.36;
const SPEED_GAIN: f32 = 0.16;
/// Presence below which the purr has ended; the next one starts from its first phase.
const ENDED: f32 = 0.03;
/// Smoothing time constant for the hand's speed and position (s).
const SMOOTHING: f32 = 0.09;

/// The hand touches the cat after a pause of at least this long (s): a light rub at this level relative to [`RUB`], for the first and for
/// later contacts.
const PLACED: (f32, [f32; 2]) = (0.12, [1.0, 0.75]);

/// Feeding parameters: licks per second, licks per group (min, max), pause between groups (s), the grains of one lick
/// (offset s, pitch Hz, relative level), lick level, and nose contact (Hz, level).
struct Eating {
    rate: f32,
    group: [u32; 2],
    pause: [f32; 2],
    lick: [(f32, f32, f32); 4],
    level: f32,
    nose: (f32, f32),
}
const EATING: [Eating; SPECIES.len()] = [
    Eating { rate: 3.3, group: [3, 6], pause: [0.45, 1.05], lick: [(0.0, 122.0, 0.42), (0.0080, 146.0, 0.76), (0.0165, 160.0, 1.0), (0.0255, 132.0, 0.60)], level: 0.090, nose: (124.0, 0.080) },
    Eating { rate: 2.8, group: [2, 5], pause: [0.35, 0.80], lick: [(0.0, 104.0, 0.45), (0.0110, 122.0, 0.80), (0.0225, 134.0, 1.0), (0.0350, 110.0, 0.62)], level: 0.088, nose: (112.0, 0.100) },
    Eating { rate: 1.7, group: [2, 4], pause: [0.70, 1.40], lick: [(0.0, 94.0, 0.50), (0.0150, 106.0, 0.80), (0.0310, 114.0, 1.0), (0.0480, 98.0, 0.60)], level: 0.086, nose: (104.0, 0.100) },
];
/// Probability of a nose contact before a group, and its lead time (s).
const NOSE_PROBABILITY: f32 = 0.42;
const NOSE_LEAD: f32 = 0.24;

/// Pat, per species: a short, dry grain. Pitch (Hz), and level at the lower and upper end of the hand speed range (m/s).
const PATS: [(f32, [f32; 2]); SPECIES.len()] = [(156.0, [0.070, 0.100]), (152.0, [0.110, 0.175]), (128.0, [0.095, 0.140])];
const PAT_SPEED: [f32; 2] = [0.15, 0.90];
/// Rub: its grains (offset s, pitch Hz) and their level.
type Rub = (&'static [(f32, f32)], f32);
const RUB: Rub = (&[(0.0, 132.0), (0.0125, 156.0), (0.0260, 142.0)], 0.078);
/// A motion along the body slower (m/s) and longer (m) than this is a stroke: a light rub that is spread over a longer time.
const STROKE_LIMITS: (f32, f32) = (0.80, 0.09);
const STROKE: Rub = (&[(0.0, 138.0), (0.0240, 158.0), (0.0510, 146.0), (0.0800, 152.0)], 0.082);
/// Without a detected motion for this long (s), a default rhythm is used: count and interval (s) of the pats, then of the
/// rubs, and the pause after each group (s).
const NO_MOTION: f32 = 1.0;
const RHYTHM: [(u32, f32); 2] = [(3, 0.34), (3, 0.19)];
const RHYTHM_PAUSE: [f32; 2] = [0.35, 0.80];
/// Species other than dogs use the default rhythm at this multiple of its intervals.
const CALM: f32 = 1.7;
/// Tail taps: count, interval (s), pitch (Hz), level; delay of the first group and pause between groups (s).
const TAIL: ([u32; 2], f32, f32, f32) = ([3, 5], 0.225, 148.0, 0.076);
const TAIL_DELAY: [f32; 2] = [1.2, 2.2];
const TAIL_PAUSE: [f32; 2] = [2.6, 5.0];

#[derive(Clone, Copy)]
struct Purr {
    /// Presence and build-up, both 0 to 1.
    presence: f32,
    build_up: f32,
    /// Duration of the current contact (s); negative: time since the last one.
    contact: f32,
    /// Index into [`BREATHS`], elapsed time and duration of the phase (s), and time to the next pulse (s).
    phase: usize,
    elapsed: f32,
    duration: f32,
    next: f32,
    /// Phases completed in this contact.
    phases: u32,
    /// Smoothed speed and position of the hand, and the pan.
    speed: f32,
    along: f32,
    pan: f32,
}

impl Purr {
    const NEW: Self = Self { presence: 0.0, build_up: 0.0, contact: -9.0, phase: 0, elapsed: 0.0, duration: BREATHS[0].duration, next: 0.0, phases: 0, speed: 0.0, along: 0.0, pan: 0.0 };
}

/// State of the petting effect for species other than cats.
struct Pet {
    /// Time since petting started, and since the last detected motion (s).
    elapsed: f32,
    idle: f32,
    /// Time of the next tail tap (s since the start), and taps left in the current group.
    tail: f32,
    taps: u32,
    /// Default rhythm: index into [`RHYTHM`], events left in the group, and time to the next one (s).
    group: usize,
    left: u32,
    next: f32,
}

impl Pet {
    const NEW: Self = Self { elapsed: 0.0, idle: 0.0, tail: 9.0, taps: 0, group: 0, left: RHYTHM[0].0, next: 0.0 };
}

/// State of the feeding effect: licks left in the group, time to the next lick (s), time to a nose contact (s), if any, and
/// the number of completed groups.
#[derive(Clone, Copy)]
struct Feed {
    left: u32,
    next: f32,
    nose: Option<f32>,
    groups: u32,
}

/// Generator on the audio thread.
pub(super) struct Animals {
    grains: Grains,
    /// The purr of a petted cat, and that of a cat that is being fed.
    purr: Purr,
    fed: Purr,
    pet: Pet,
    feed: Option<Feed>,
    /// For the log: purr duration (s), licks, and pats and rubs since the last line.
    stats: (f32, u32, u32),
}

impl Animals {
    pub(super) fn new(seed: u64) -> Self {
        // Motions reported before the stream started are obsolete.
        while next_motion().is_some() {}
        Self { grains: Grains::new(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)), purr: Purr::NEW, fed: Purr::NEW, pet: Pet::NEW, feed: None, stats: (0.0, 0, 0) }
    }

    /// Schedules the grains for the next block of `frames` samples. `strength`: the configured strength, 0 when disabled.
    pub(super) fn turn(&mut self, frames: usize, strength: f32) {
        let dt = frames as f32 / RATE;
        let recent = |at: u64| at != 0 && RING.got().saturating_sub(at) < STALE;
        let packed = CONTACT.load(Relaxed);
        let current = strength > 0.0 && packed != 0 && recent((packed >> TIME_SHIFT).max(1));
        let contact = Contact::of(packed).filter(|_| current);
        let petting = contact.filter(|c| c.action == Petting);
        let (cat, other) = (petting.filter(|c| c.species == Cat), petting.filter(|c| c.species != Cat));
        if other.is_none() {
            self.pet.elapsed = 0.0;
        } else if self.pet.elapsed == 0.0 {
            let tail = self.uniform(TAIL_DELAY);
            // The default rhythm starts after 0.4 s if no motion is detected by then.
            self.pet = Pet { idle: NO_MOTION - 0.4, tail, ..Pet::NEW };
        }
        while let Some(motion) = next_motion() {
            // On a cat, the motion modulates the purr instead.
            if let Some(c) = other {
                self.motion(c.species, motion, strength);
            }
        }
        self.feeding(dt, contact.filter(|c| c.action == Feeding), strength);
        self.purring(dt, cat, strength);
        self.petting(dt, other, strength);
    }

    fn uniform(&mut self, [from, to]: [f32; 2]) -> f32 {
        from + (to - from) * self.grains.dice.roll()
    }

    fn count(&mut self, [from, to]: [u32; 2]) -> u32 {
        from + ((to - from + 1) as f32 * self.grains.dice.roll()) as u32
    }

    /// One grain with random variation of pitch and level.
    fn grain(&mut self, after: f32, hz: f32, shape: Shape, level: f32, pan: f32) {
        let (hz, level) = (hz * self.grains.unlike(JITTER[2]), level * self.grains.unlike(JITTER[3]));
        self.grains.hit(after, hz, shape, level, pan);
    }

    fn motion(&mut self, species: Species, m: Motion, strength: f32) {
        let pan = if m.right { 1.0 } else { -1.0 };
        self.pet.idle = 0.0;
        self.stats.2 += 1;
        if m.inward {
            let ((hz, [soft, hard]), part) = (PATS[species as usize], ((m.speed - PAT_SPEED[0]) / (PAT_SPEED[1] - PAT_SPEED[0])).clamp(0.0, 1.0));
            self.grain(0.0, hz, Round, (soft + (hard - soft) * part) * strength, pan);
        } else if m.speed < STROKE_LIMITS.0 && m.distance > STROKE_LIMITS.1 {
            self.rub(&STROKE, 0.0, strength, pan);
        } else {
            self.rub(&RUB, 0.0, strength, pan);
        }
    }

    fn rub(&mut self, (grains, level): &Rub, after: f32, strength: f32, pan: f32) {
        for (offset, hz) in *grains {
            self.grain(after + offset, *hz, Long, level * strength, pan);
        }
    }

    /// Advances the purr of a petted cat by `dt` seconds. `contact`: None if no cat is being petted; the effect fades out.
    fn purring(&mut self, dt: f32, contact: Option<Contact>, strength: f32) {
        if let Some(c) = contact.filter(|c| c.touching && self.purr.contact < -PLACED.0) {
            let later = self.purr.build_up > 0.2;
            self.rub(&RUB, 0.0, PLACED.1[usize::from(later)] * strength, if c.right { 1.0 } else { -1.0 });
        }
        self.purr.pan = contact.map_or(0.0, |c| if c.right { PAN } else { -PAN });
        self.purr = self.breathe(self.purr, PHASES, dt, contact, strength);
    }

    /// Advances the purr `p` by `dt` seconds: at most `phases` per contact.
    fn breathe(&mut self, mut p: Purr, phases: u32, dt: f32, contact: Option<Contact>, strength: f32) -> Purr {
        let touching = contact.is_some_and(|c| c.touching);
        p.contact = if touching { p.contact.max(0.0) + dt } else { p.contact.min(0.0) - dt };
        let (target, time) = match p.contact {
            t if t > ONSET || t > 0.0 && p.presence > 0.05 => (1.0, FADE_IN),
            t if t > 0.0 || t > -HOLD => (p.presence, 1.0),
            _ => (0.0, FADE_OUT),
        };
        p.presence += (target - p.presence) * (dt / time).min(1.0);
        p.build_up += if touching { (1.0 - p.build_up) * dt / BUILD_UP } else { -p.build_up * dt / DECAY };
        if let Some(c) = contact {
            let k = (dt / SMOOTHING).min(1.0);
            (p.speed, p.along) = (p.speed + (c.speed - p.speed) * k, p.along + (c.along - p.along) * k);
        }
        if p.presence < ENDED {
            // The next purr starts with an exhale.
            (p.phase, p.elapsed, p.next, p.phases) = (0, 0.0, 0.0, 0);
            return p;
        }
        if p.phases >= phases {
            return p;
        }
        self.stats.0 += dt;
        let hand = (1.0 - TAIL_LOSS * p.along.clamp(0.0, 1.0)) * (1.0 + SPEED_GAIN * (p.speed / 0.5).min(1.5));
        let gain = hand * p.presence * (START + (1.0 - START) * p.build_up) * strength;
        while p.next < dt && p.phases < phases {
            let random = [0, 1].map(|_| 2.0 * self.grains.dice.roll() - 1.0);
            let (b, part) = (&BREATHS[p.phase], (p.elapsed / p.duration).min(1.0));
            let ease = |x: f32| { let x = x.clamp(0.0, 1.0); x * x * (3.0 - 2.0 * x) };
            let envelope = EDGE + (1.0 - EDGE) * ease((part + 0.04) / FADES[0]) * ease((1.04 - part) / FADES[1]);
            let level = b.level * envelope * gain;
            let (after, interval) = (p.next, 1.0 / (b.rate[0] + (b.rate[1] - b.rate[0]) * part));
            self.grain(after, b.hz, Long, level, p.pan);
            p.elapsed += interval;
            p.next += interval * (1.0 + JITTER[1] * random[0]);
            if p.elapsed >= p.duration {
                p.next += b.pause;
                (p.phase, p.elapsed, p.phases) = (1 - p.phase, 0.0, p.phases + 1);
                p.duration = BREATHS[p.phase].duration * (1.0 + JITTER[0] * random[1]);
            }
        }
        p.next -= dt;
        p
    }

    /// Advances the feeding effect by `dt` seconds. None: no animal is being fed.
    fn feeding(&mut self, dt: f32, contact: Option<Contact>, strength: f32) {
        // A purr that has begun outlasts a short loss of the contact, and is not repeated after it.
        let due = self.fed.presence >= ENDED || self.feed.is_some_and(|f| f.groups > 0);
        let cat = contact.filter(|c| c.species == Cat);
        if let Some(c) = cat {
            self.fed.pan = if c.right { 1.0 } else { -1.0 };
        }
        self.fed = self.breathe(self.fed, FED_PHASES, dt, cat.map(|c| Contact { touching: c.touching && due, ..c }), strength);
        let Some(c) = contact else {
            self.feed = None;
            return;
        };
        // Suspended while the mouth is away from the hand.
        if !c.touching {
            return;
        }
        let (e, pan) = (&EATING[c.species as usize], if c.right { 1.0 } else { -1.0 });
        // The first contact is the nose.
        let mut feed = self.feed.unwrap_or(Feed { left: 0, next: NOSE_LEAD, nose: Some(0.0), groups: 0 });
        if cat.is_some() && due && self.fed.phases < FED_PHASES {
            feed.next = feed.next.max(AFTER_PURR + dt);
            feed.nose = feed.nose.map(|at| at.max(AFTER_PURR + dt - NOSE_LEAD));
        }
        if let Some(at) = feed.nose.filter(|at| *at < dt) {
            self.grain(at.max(0.0), e.nose.0, Long, e.nose.1 * strength, pan);
            feed.nose = None;
        }
        while feed.next < dt {
            if feed.left == 0 {
                feed.left = self.count(e.group);
            }
            let (level, pitch) = (e.level * self.grains.unlike(0.18) * strength, self.grains.unlike(0.07));
            for (offset, hz, part) in e.lick {
                let after = feed.next + offset * self.grains.unlike(0.12);
                self.grain(after, hz * pitch, Round, level * part, pan);
            }
            self.stats.1 += 1;
            feed.left -= 1;
            feed.next += self.grains.unlike(0.17) / e.rate;
            if feed.left == 0 {
                feed.next += self.uniform(e.pause);
                feed.groups += 1;
                feed.nose = (self.grains.dice.roll() < NOSE_PROBABILITY).then_some(feed.next - NOSE_LEAD);
            }
        }
        self.feed = Some(Feed { next: feed.next - dt, nose: feed.nose.map(|at| at - dt), ..feed });
    }

    /// Advances the petting effect for species other than cats by `dt` seconds. None: not being petted.
    fn petting(&mut self, dt: f32, contact: Option<Contact>, strength: f32) {
        let Some(c) = contact else { return };
        let (pan, dog) = (if c.right { 1.0 } else { -1.0 }, c.species == Dog);
        (self.pet.elapsed, self.pet.idle) = (self.pet.elapsed + dt, self.pet.idle + dt);
        if dog && self.pet.elapsed > self.pet.tail {
            if self.pet.taps == 0 {
                self.pet.taps = self.count(TAIL.0);
            }
            self.grain(0.0, TAIL.2, Crisp, TAIL.3 * strength, -0.6 * pan);
            self.pet.taps -= 1;
            self.pet.tail += if self.pet.taps > 0 { TAIL.1 * self.grains.unlike(0.10) } else { self.uniform(TAIL_PAUSE) };
        }
        if self.pet.idle < NO_MOTION || !c.touching {
            (self.pet.group, self.pet.left, self.pet.next) = (0, RHYTHM[0].0, 0.0);
            return;
        }
        let slower = if dog { 1.0 } else { CALM };
        while self.pet.next < dt {
            let after = self.pet.next;
            if self.pet.group == 0 || !dog {
                let (hz, [soft, hard]) = PATS[c.species as usize];
                let level = self.uniform([soft, 0.5 * (soft + hard)]);
                self.grain(after, hz, Round, level * strength, pan);
            } else {
                self.rub(&RUB, after, strength, pan);
            }
            self.stats.2 += 1;
            self.pet.left -= 1;
            self.pet.next += slower * RHYTHM[self.pet.group].1 * self.grains.unlike(0.12);
            if self.pet.left == 0 {
                self.pet.group = 1 - self.pet.group;
                self.pet.left = RHYTHM[self.pet.group].0;
                self.pet.next += slower * self.uniform(RHYTHM_PAUSE);
            }
        }
        self.pet.next -= dt;
    }

    /// Adds the grains to a part of the block. Returns the highest level due soon (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.grains.add(to, 1.0 / LOUDER);
        self.grains.soon(super::order::AHEAD) / LOUDER
    }

    /// Summary for the log since the last call. None: no effect was played.
    pub(super) fn told(&mut self) -> Option<String> {
        let (purr, licks, pats) = std::mem::take(&mut self.stats);
        (purr > 0.0 || licks + pats > 0).then(|| format!("animals: purr {purr:.1} s, licks {licks}, pats and rubs {pats}"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt;
    use super::super::FRAME;
    use super::*;

    const PETTED: Contact = Contact { species: Cat, action: Petting, right: true, touching: true, speed: 0.4, along: 0.3 };

    /// Output of `seconds`, scaled to the actuators, with `state` reported 30 times per second.
    fn play(animals: &mut Animals, seconds: f32, strength: f32, state: impl Fn(f32) -> (Option<Contact>, Option<Motion>)) -> Vec<[f32; 2]> {
        let (mut out, mut next) = (vec![], 0.0);
        while (out.len() as f32) < seconds * RATE {
            let t = out.len() as f32 / RATE;
            if t >= next {
                next += 1.0 / 30.0;
                let (contact, motion) = state(t);
                set(contact);
                if let Some(m) = motion {
                    push(m, 0.0);
                }
            }
            let mut block = [[0.0; 2]; FRAME];
            animals.turn(FRAME, strength);
            block.chunks_mut(128).for_each(|part| { animals.add(part); });
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            out.extend(block.map(|x| x.map(|x| x * LOUDER)));
        }
        set(None);
        out
    }

    fn hand(of: &[[f32; 2]], right: bool, [from, to]: [f32; 2]) -> Vec<f32> {
        of[(from * RATE) as usize..(to * RATE) as usize].iter().map(|x| x[usize::from(right)]).collect()
    }

    /// Times (s) and levels (dB above threshold, 3 ms) of local maxima at least `apart` ms from a higher one.
    fn peaks(of: &[f32], apart: usize, floor: f32) -> Vec<(f32, f32)> {
        let level = felt::levels(of, 3);
        (0..level.len()).filter(|&i| level[i] > floor && level[i.saturating_sub(apart)..(i + apart + 1).min(level.len())].iter().all(|l| *l <= level[i])).map(|i| (i as f32 / 1000.0, level[i])).collect()
    }

    #[test]
    fn contact_and_motion_survive_packing() {
        let _lock = lock();
        for species in SPECIES {
            let c = Contact { species, action: Feeding, right: false, touching: true, speed: 1.0, along: 1.0 };
            set(Some(c));
            assert_eq!(told().0, Some(c));
        }
        let m = Motion { right: true, inward: false, distance: 0.2, speed: 0.51 };
        (0..6).for_each(|_| push(m, 0.1));
        assert_eq!(told().1, vec![m; 4], "excess motions are dropped");
        set(None);
        assert_eq!(told(), (None, vec![]));
    }

    /// Separate pulses at the rate of a purr, in both hands, stronger in the active one, in two phases per breath.
    #[test]
    fn a_purr_is_a_flutter_with_two_breathing_phases() {
        let _lock = lock();
        let out = play(&mut Animals::new(3), 9.0, 1.0, |_| (Some(PETTED), None));
        let (right, left) = (hand(&out, true, [0.8, 3.0]), hand(&out, false, [0.8, 3.0]));
        let pulses = peaks(&right, 14, 12.0);
        let rate = pulses.len() as f32 / 2.2;
        assert!((20.0..28.5).contains(&rate), "{rate} pulses per second");
        let mut levels: Vec<f32> = pulses.iter().map(|p| p.1).collect();
        levels.sort_by(f32::total_cmp);
        let median = levels[levels.len() / 2];
        assert!((19.0..24.0).contains(&median), "median {median} dB");
        let other = felt::over(&left) - felt::over(&right);
        assert!((-5.0..-1.5).contains(&other), "{other} dB");
        // Four phases with a pause after each, then silence for as long as the hand stays.
        let level = felt::levels(&hand(&out, true, [0.0, 9.0]), 60);
        let last = level.iter().rposition(|l| *l > 8.0).unwrap() as f32 / 1000.0;
        assert!((2.8..3.8).contains(&last), "until {last} s");
        // Once the hand has been away, the cat starts again.
        let mut animals = Animals::new(3);
        let out = play(&mut animals, 10.0, 1.0, |t| (Some(Contact { touching: !(5.0..7.0).contains(&t), ..PETTED }), None));
        assert!(felt::over(&hand(&out, true, [4.2, 5.0])) < 8.0 && felt::over(&hand(&out, true, [7.6, 9.0])) > 15.0);
    }

    /// The effect starts after a delay, builds up, and ends within about one second after the last contact.
    #[test]
    fn a_purr_fades_in_and_out() {
        let _lock = lock();
        let released = Contact { touching: false, ..PETTED };
        let out = play(&mut Animals::new(5), 5.0, 1.0, |t| (if t < 2.0 { Some(PETTED) } else if t < 3.1 { Some(released) } else { None }, None));
        let level = |from: f32, to: f32| felt::over(&hand(&out, true, [from, to]));
        assert!((20.0..25.0).contains(&level(0.0, 0.1)) && level(0.14, 0.2) < 10.0, "the contact itself, then a pause");
        assert!(level(1.6, 2.0) - level(0.25, 0.5) > 3.0, "{} {}", level(1.6, 2.0), level(0.25, 0.5));
        assert!(level(3.2, 4.5) < 12.0, "{}", level(3.2, 4.5));
    }

    /// A cat that is fed purrs once, after the first group of licks: three phases in the hand with the food, as strong as while it
    /// is petted. There are no licks until the purr has ended. Other animals do not purr.
    #[test]
    fn a_fed_cat_purrs_once_after_the_first_licks() {
        let _lock = lock();
        // Pulses of a purr: local maxima 30 to 60 ms from the one before and the one after. The grains of a lick are closer
        // together, the licks further apart.
        let pulses = |of: &[f32]| peaks(of, 14, 12.0).windows(3).filter(|w| w.windows(2).all(|w| (0.03..0.06).contains(&(w[1].0 - w[0].0)))).map(|w| w[1]).collect::<Vec<_>>();
        let phases = |of: &[(f32, f32)]| 1 + of.windows(2).filter(|w| w[1].0 - w[0].0 > 0.09).count();
        for (seed, right) in [(7, true), (8, false), (9, true)] {
            let fed = Contact { action: Feeding, right, along: 0.0, ..PETTED };
            let (mut animals, state) = (Animals::new(seed), |_| (Some(fed), None));
            let out = play(&mut animals, 14.0, 1.0, state);
            let (near, far) = (hand(&out, right, [0.0, 14.0]), hand(&out, !right, [0.0, 14.0]));
            let purr = pulses(&near);
            let (from, to) = (purr[0].0, purr[purr.len() - 1].0);
            assert!(phases(&purr) == 3 && (1.0..2.4).contains(&from) && (2.0..2.7).contains(&(to - from)), "{from} to {to} s");
            let mut levels: Vec<f32> = purr.iter().map(|p| p.1).collect();
            levels.sort_by(f32::total_cmp);
            let median = levels[levels.len() / 2];
            assert!((19.0..24.0).contains(&median), "median {median} dB");
            assert!(felt::over(&far) - felt::over(&near) < -10.0);
            let licks = |until: f32| { let mut animals = Animals::new(seed); play(&mut animals, until, 1.0, state); animals.stats.1 };
            assert!((3..=6).contains(&licks(from)) && licks(to + 0.2) == licks(from) && animals.stats.1 > licks(from) + 10);
        }
        let fed = Contact { action: Feeding, along: 0.0, ..PETTED };
        let heard = |seconds: f32, state: &dyn Fn(f32) -> Option<Contact>| pulses(&hand(&play(&mut Animals::new(7), seconds, 1.0, |t| (state(t), None)), true, [0.0, seconds]));
        for species in [Dog, Other] {
            assert!(heard(9.0, &|_| Some(Contact { species, ..fed })).is_empty(), "{species:?}");
        }
        // A short loss of the contact neither ends the purr nor starts another one; a new feeding has its own.
        assert_eq!(phases(&heard(14.0, &|t| (!(2.6..2.8).contains(&t) && !(7.0..7.5).contains(&t)).then_some(fed))), 3);
        assert_eq!(phases(&heard(14.0, &|t| (!(6.0..8.0).contains(&t)).then_some(fed))), 6);
        // Petting and feeding are counted separately.
        assert_eq!(phases(&heard(12.0, &|t| Some(if t < 5.0 { PETTED } else { fed }))), 7);
        assert_eq!(phases(&heard(12.0, &|t| Some(if t < 6.0 { fed } else { PETTED }))), 7);
    }

    /// Licks in groups, two to four per second within a group, in the active hand only.
    #[test]
    fn licks_come_in_groups() {
        let _lock = lock();
        for species in SPECIES {
            let c = Contact { species, action: Feeding, ..PETTED };
            // From 5 s on, when the purr of the cat has ended.
            let out = play(&mut Animals::new(7), 17.0, 1.0, |_| (Some(c), None));
            let licks = peaks(&hand(&out, true, [5.0, 17.0]), 90, 15.0);
            let gaps: Vec<f32> = licks.windows(2).map(|w| w[1].0 - w[0].0).collect();
            let within = gaps.iter().filter(|g| **g < 0.75).count();
            assert!((12..36).contains(&licks.len()) && within * 3 > gaps.len() && gaps.iter().any(|g| *g > 0.62), "{species:?}: {gaps:.2?}");
            assert!(licks.iter().all(|l| (20.0..31.0).contains(&l.1)), "{species:?}: {licks:.1?}");
            assert!(felt::over(&hand(&out, false, [5.0, 17.0])) < 18.0);
        }
    }

    /// Each detected pat and rub produces its own grains at that moment, in the hand that performs it.
    #[test]
    fn a_dog_is_patted_in_time_with_the_motion() {
        let _lock = lock();
        let c = Contact { species: Dog, ..PETTED };
        let due = |t: f32| ((t * 30.0).round() as u32).is_multiple_of(18);
        let motion = |t: f32| due(t).then_some(Motion { right: t < 1.5, inward: t < 1.5, distance: 0.08, speed: 0.6 });
        let out = play(&mut Animals::new(9), 3.0, 1.0, |t| (Some(c), motion(t)));
        let pats = peaks(&hand(&out, true, [0.0, 1.1]), 90, 20.0);
        assert!(pats.len() == 2 && pats.iter().zip([0.0, 0.6]).all(|(p, at)| (0.0..0.05).contains(&(p.0 - at)) && (24.0..30.0).contains(&p.1)), "{pats:.2?}");
        let rubs = peaks(&hand(&out, false, [1.75, 1.95]), 90, 15.0);
        assert!(rubs.len() == 1 && (21.0..26.0).contains(&rubs[0].1), "{rubs:.2?}");
    }

    #[test]
    fn a_default_rhythm_replaces_missing_motion() {
        let _lock = lock();
        for (species, most) in [(Dog, 40), (Other, 20)] {
            let out = play(&mut Animals::new(11), 8.0, 1.0, |_| (Some(Contact { species, ..PETTED }), None));
            let events = peaks(&hand(&out, true, [0.0, 8.0]), 60, 19.0);
            assert!(events[0].0 < 0.6 && (8..most).contains(&events.len()), "{species:?}: {events:.1?}");
        }
    }

    /// The strength scales the output; at 0, without an interaction and with stale data nothing is played.
    #[test]
    fn nothing_is_played_without_an_interaction() {
        let _lock = lock();
        let silent = |out: Vec<[f32; 2]>| out.iter().all(|x| *x == [0.0; 2]);
        assert!(silent(play(&mut Animals::new(13), 2.0, 0.0, |_| (Some(PETTED), None))));
        assert!(silent(play(&mut Animals::new(13), 2.0, 1.0, |_| (None, Some(Motion { right: true, inward: true, distance: 0.2, speed: 0.5 })))));
        let half = play(&mut Animals::new(13), 3.0, 0.5, |_| (Some(PETTED), None));
        let full = play(&mut Animals::new(13), 3.0, 1.0, |_| (Some(PETTED), None));
        assert!(half.iter().zip(&full).all(|(h, f)| (2.0 * h[1] - f[1]).abs() < 4e-3));
        let mut animals = Animals::new(13);
        set(Some(PETTED));
        (0..100).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
        animals.turn(FRAME, 1.0);
        assert!(animals.purr.contact < 0.0 && animals.told().is_none());
        set(None);
    }
}
