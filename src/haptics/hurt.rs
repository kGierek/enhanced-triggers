//! Haptics for hits that the player takes, as detected by src/hurt.rs.
//!
//! A hit pushes the body, and therefore the shell of the controller (push.rs): backwards if it comes from the front or
//! from the side, forwards if it comes from behind, and more in the hand on the side of the attacker, as seen through the
//! camera.
//!
//! - A bullet is a push with a hard crack at its peak, followed by a crunch of three grains ([`CRUNCH`]). The kind of gun
//!   decides how strong it is ([`BULLETS`]).
//! - A fist is one blunt knock without an edge, a blunt weapon a push with a second one behind it, and a blade two edges in
//!   quick succession and hardly a push.
//! - The part of the body decides what it is like ([`PLACES`]), not the side: that is always the one of the attacker. On
//!   armour it is harder, and without the crunch.
//! - Hits in quick succession remain separate impacts: the time between two of them is at least [`APART`], a hit in
//!   between is added to the next impact. Within a series of bullets the level decreases to [`ROW`]; every blow keeps its own.
//! - An impact begins as soon as the hit is reported. Only an explosion waits for a moment, because the title has a strong
//!   effect of its own for it: its damage has an impact only without that one.
//! - A cigarette flicked at the player is no impact: one light tick, and two or three fainter ones, its glow.
//!
//! A stun gun is a hard jolt, a series of short jolts as the muscles cramp, which becomes weaker, and a few single stings
//! after them. It ends with the stun, and after two seconds at the latest.
//!
//! The player's own stun gun ([`Own`]) belongs to the gunshots, not to the hits: a crackle of three or four stings in the
//! hand that holds the gun follows the title's knock of a shot.

use std::sync::atomic::{AtomicU64, Ordering::*};

use super::grain::{Grains, HIGHEST, Shape::*};
use super::heard::{Begun, Reader, What};
use super::kinds::Kind;
use super::rain::{RATE, mix};
use super::push::{Push, Pushes};
use super::{LOUDER, RING, grain};

/// Cause of a hit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Cause {
    Bullet,
    /// A fist, a foot or a blunt weapon.
    Blow,
    Blade,
    Blast,
    /// A cigarette that was flicked at the player.
    Cigarette,
}
use Cause::*;
const CAUSES: [Cause; 5] = [Bullet, Blow, Blade, Blast, Cigarette];

/// How heavy the weapon is that a bullet or a blow came from.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub(crate) enum Weight {
    /// A submachine gun.
    Light,
    /// A pistol, or an unknown gun; a fist or a foot.
    #[default]
    Medium,
    /// A rifle or a machine gun; a blunt weapon.
    Heavy,
    /// A revolver, a shotgun or a sniper rifle.
    Heaviest,
}
const WEIGHTS: [Weight; 4] = [Weight::Light, Weight::Medium, Weight::Heavy, Weight::Heaviest];

/// The part of the body that was hit.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub(crate) enum Part {
    /// Also if the part is not known.
    #[default]
    Torso,
    Arm,
    Leg,
    Head,
}
const PARTS: [Part; 4] = [Part::Torso, Part::Arm, Part::Leg, Part::Head];

/// A hit that the player takes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Hit {
    pub cause: Cause,
    pub weight: Weight,
    pub part: Part,
    /// Most of the damage was taken by armour.
    pub armour: bool,
    /// Damage, from 0 (light) to 1 (heavy).
    pub hard: f32,
    /// Direction of the attacker relative to the camera: from -1 (left) to 1 (right), and from -1 (behind) to 1 (in
    /// front).
    pub side: f32,
    pub ahead: f32,
}

/// Steps of the transferred values: `hard` from 0, `side` and `ahead` to either side of 0.
const HARD: f32 = 15.0;
const AROUND: f32 = 7.0;
const AHEADS: f32 = 3.0;

impl Hit {
    /// As a number of [`BITS`] bits, never 0.
    fn number(self) -> u64 {
        let around = |x: f32, steps: f32| (x.clamp(-1.0, 1.0) * steps + steps).round() as u64;
        let hard = (self.hard.clamp(0.0, 1.0) * HARD).round() as u64;
        self.cause as u64 | u64::from(self.armour) << 3 | hard << 4 | around(self.side, AROUND) << 8 | around(self.ahead, AHEADS) << 12 | 1 << 15 | (self.weight as u64) << 16 | (self.part as u64) << 18
    }

    fn of(number: u64) -> Self {
        let part = |from: u32, bits: u32| (number >> from & ((1 << bits) - 1)) as f32;
        let [weight, place] = [16, 18].map(|from| (number >> from & 3) as usize);
        Self { cause: CAUSES[(number & 7) as usize], weight: WEIGHTS[weight], part: PARTS[place], armour: number >> 3 & 1 != 0, hard: part(4, 4) / HARD, side: part(8, 4) / AROUND - 1.0, ahead: part(12, 3) / AHEADS - 1.0 }
    }

    /// Two hits that are rendered as one impact: the damage is added, everything else is taken from the stronger hit. A
    /// cigarette is weaker than any other.
    fn and(self, other: Self) -> Self {
        let first = if self.cause == Cigarette || other.cause != Cigarette && other.hard > self.hard { other } else { self };
        Self { hard: (self.hard + other.hard).min(1.0), ..first }
    }
}

/// Size of a hit as a number.
const BITS: u32 = 20;
/// From the script to the audio thread: hits as numbers, with their position in the title's mix above them (`Ring::got`);
/// 0: free.
static WAITS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// Position in the title's mix at which the player was stunned by a stun gun, plus 1; 0: not at this moment.
static STUNNED: AtomicU64 = AtomicU64::new(0);

/// Called by the script: the player has just been hit. A hit is dropped if four are waiting already.
pub(crate) fn hits(hit: Hit) {
    let is = hit.number() | RING.got() << BITS;
    let _ = WAITS.iter().any(|to| to.compare_exchange(0, is, Release, Relaxed).is_ok());
}

/// Called by the script when the player is stunned by a stun gun, and when that is over.
pub(crate) fn stuns(on: bool) {
    STUNNED.store(if on { RING.got() + 1 } else { 0 }, Release);
}

/// Whether the effect is enabled and has an output, so that hits have to be detected.
pub(crate) fn wanted() -> bool {
    super::plays() && super::is_new() && crate::settings::haptics_strength() > 0.0 && crate::settings::haptics_hurt() > 0.0
}

/// Whether a sound of the title is that of a shot with the player's own stun gun.
pub(crate) fn is_shot(sound: &Begun) -> bool {
    /// Bank of these sounds, three of which begin within 90 ms for each shot.
    const SHOT: What = What::Bank(430);
    // In a vehicle, a shot can be one of the vehicle's own guns.
    (sound.kind == Kind::Shots || sound.what == SHOT) && crate::title::stun_gun() && !crate::title::driving()
}

/// The oldest hit that is waiting, and its position in the title's mix.
fn next() -> Option<(Hit, u64)> {
    let oldest = WAITS.iter().filter(|w| w.load(Relaxed) != 0).min_by_key(|w| w.load(Relaxed) >> BITS)?;
    let number = oldest.swap(0, Acquire);
    (number != 0).then(|| (Hit::of(number), number >> BITS))
}

// Positions and durations in frames of the title's mixer (48 kHz).
/// How long the damage of an explosion waits for the title's effect; the time within which one of these stands for it; and
/// the level at the actuators from which on any other effect does.
const LATE: u64 = 2640;
const BLASTS: u64 = 14_400;
const COVERS: f32 = 0.6;
/// Minimum time from one impact to the next (s) and its random variation; the time after which a series is over (s); and
/// the level within a series of bullets: the factor per impact, and the lowest level.
const APART: f32 = 0.110;
const VARIES: f32 = 0.12;
const OVER: f32 = 0.40;
const ROW: [f32; 2] = [0.95, 0.82];

/// Position between the hands for an attacker exactly on one side: the other hand has 0.30 of the level (-10 dB).
const LEANS: f32 = 0.875;
/// From this part of the direction on an attacker is behind the player. Then the click is weaker, and all frequencies are
/// lower: factors.
const BEHIND: f32 = -0.35;
const DULLER: [f32; 2] = [0.70, 0.94];
/// Random variation of the frequency and of the level.
const UNLIKE: [f32; 2] = [0.05, 0.05];

/// What an impact is made of; levels are relative to the range of the actuators.
#[derive(Clone, Copy)]
struct Impact {
    /// The push, and its level for the lightest and for the heaviest hit.
    push: (Push, [f32; 2]),
    /// A second push behind it: its delay (s), and its level relative to the first one; 0: none.
    again: (f32, f32),
    /// The crack at the peak of the push: frequency (Hz) and level.
    crack: (f32, f32),
    /// Level of the crunch behind it, relative to [`CRUNCH`].
    crunch: f32,
}
const ONCE: (f32, f32) = (0.0, 0.0);
/// Bullets, by [`Weight`].
const BULLETS: [Impact; 4] = [
    Impact { push: (Push::Sharp, [0.48, 0.62]), again: ONCE, crack: (224.0, 0.42), crunch: 0.75 },
    Impact { push: (Push::Sharp, [0.66, 0.86]), again: ONCE, crack: (204.0, 0.50), crunch: 1.0 },
    Impact { push: (Push::Sharp, [0.86, 1.00]), again: ONCE, crack: (190.0, 0.56), crunch: 1.0 },
    Impact { push: (Push::Heavy, [0.90, 1.00]), again: (0.028, 0.55), crack: (168.0, 0.60), crunch: 1.0 },
];
/// A fist, which has a knock instead of the push ([`KNOCK`]), and a blunt weapon.
const FIST: Impact = Impact { push: (Push::Heavy, [0.0; 2]), again: ONCE, crack: (120.0, 0.10), crunch: 0.0 };
const CLUB: Impact = Impact { push: (Push::Heavy, [0.74, 1.00]), again: (0.028, 0.45), crack: (150.0, 0.26), crunch: 0.0 };
/// The blunt knock of a fist: its frequency (Hz), its level for the lightest and for the heaviest hit, and how long before the peak of a push
/// it begins (s).
const KNOCK: (f32, [f32; 2], f32) = (80.0, [0.90, 1.00], 0.0085);
/// Lower limit of its factor for the part of the body that is hit ([`PLACES`]).
const LEAST_OF_KNOCK: f32 = 0.92;
/// A blade: hardly any weight, but two edges ([`SECOND`]).
const EDGE: Impact = Impact { push: (Push::Sharp, [0.26, 0.40]), again: ONCE, crack: (230.0, 0.80), crunch: 0.0 };
/// An explosion without an effect of the title.
const SPLINTER: Impact = Impact { push: (Push::Heavy, [0.55, 0.85]), again: ONCE, crack: (130.0, 0.30), crunch: 0.6 };
/// The crunch: delay after the peak of the push (s), frequency (Hz) and level of each grain.
const CRUNCH: [(f32, f32, f32); 3] = [(0.009, 205.0, 0.50), (0.017, 172.0, 0.36), (0.026, 140.0, 0.24)];
/// The crack begins this long before the peak of the push (s), so that both peaks coincide.
const CRACKS: f32 = 0.001;
/// Factors of the crack with the crunch, of the push, and of all frequencies: by [`Part`], and for armour, which counts for
/// the torso only. An arm is hit briefly and brightly, a leg dully and less, and the head has the sharpest edge.
const PLACES: [[f32; 3]; 4] = [[1.0, 1.0, 1.0], [1.20, 0.86, 1.12], [0.32, 0.76, 0.90], [1.60, 1.0, 1.05]];
const PLATE: [f32; 3] = [1.55, 0.80, 1.16];
/// Second edge of a blade: its delay (s), frequency (Hz) and share of the level.
const SECOND: (f32, f32, f32) = (0.021, 186.0, 0.72);

/// A cigarette: frequency (Hz) and level of the tick, those of its glow, which becomes weaker, and the intervals (s).
const TICK: (f32, f32) = (232.0, 0.42);
const GLOW: (f32, [f32; 2]) = (196.0, [0.21, 0.18]);
const GLOWS: [f32; 2] = [0.024, 0.040];

/// A stun gun. The first contact: level of the push, frequency (Hz) and level of the crack. The cramps: how long they last,
/// their interval, 19 per second as the pulses of the gun, and its random variation (s, share); level of the push and of
/// the crack of the first and of the last one. Their pushes alternate between backwards and forwards.
const DARTS: (f32, f32, f32) = (0.95, 214.0, 0.90);
const CRAMPS: (f32, f32, f32) = (0.75, 0.053, 0.16);
const CRAMP: [[f32; 2]; 2] = [[0.56, 0.30], [0.50, 0.28]];
/// The stings after them: frequencies (Hz), one oscillation and a quarter each, so 5 to 8 ms; intervals (s); level of the
/// first and of the last one; and their positions between the hands, which alternate.
const STINGS: [f32; 2] = [158.0, 246.0];
const EVERY: [f32; 2] = [0.060, 0.110];
const FADES: [f32; 2] = [0.40, 0.16];
const SIDES: f32 = 0.70;
/// The shortest and the longest duration (s), however long the title reports the stun.
const LASTS: [f32; 2] = [0.4, 2.0];

/// A hit whose impact is still to come, and its position in the title's mix.
#[derive(Clone, Copy)]
struct Told {
    hit: Hit,
    at: u64,
    /// Number of hits in it.
    many: u32,
}

/// The player is stunned: time since the beginning, time of the next jolt or sting (s), and whether the last one went
/// backwards or had the second of the two positions between the hands.
struct Stun {
    since: f32,
    next: f32,
    other: bool,
}

/// Used on the audio thread.
pub(super) struct Hurt {
    pushes: Pushes,
    grains: Grains,
    heard: Reader,
    told: Option<Told>,
    /// Position of the title's last explosion, and that of the last impact (0: none); the minimum time from there to
    /// the next one (frames); and the number of impacts in the current series.
    blast: u64,
    last: u64,
    apart: f32,
    row: i32,
    stun: Option<Stun>,
    /// The value of [`STUNNED`] when the current or the last stun began.
    stunned: u64,
    /// For the log, since the last summary: impacts, hits in them, hits without an impact, and stuns.
    came: [u32; 4],
    /// Diagnostic builds: number of lines written.
    lines: u32,
}

impl Hurt {
    pub(super) fn new(seed: u64) -> Self {
        // Hits from before the audio thread was started are ignored.
        while next().is_some() {}
        Self { pushes: Pushes::new(), grains: Grains::new(seed), heard: Reader::new(), told: None, blast: 0, last: 0, apart: 0.0, row: 0, stun: None, stunned: STUNNED.load(Acquire), came: [0; 4], lines: 0 }
    }

    /// Called before each block, whose first frame has the position `from` in the title's mix. `block`: the title's own
    /// haptics in it; `share`: strength as configured, 0: off.
    pub(super) fn hears(&mut self, from: u64, block: &[[f32; 2]], share: f32) {
        while let Some((hit, at)) = next() {
            let told = match self.told {
                Some(told) => Told { hit: told.hit.and(hit), many: told.many + 1, ..told },
                None => Told { hit, at, many: 1 },
            };
            self.told = Some(told).filter(|_| share > 0.0);
        }
        for sound in self.heard.by_ref().filter(|sound| sound.kind == Kind::Explosions) {
            // One that is too far away to be felt (blasts.rs) stands for no damage.
            self.blast = if super::blasts::felt() { sound.at.max(1) } else { self.blast };
        }
        let until = from + block.len() as u64;
        if let Some(told) = self.told {
            let usual = if told.hit.cause == Blast { told.at + LATE } else { from };
            let due = if self.last == 0 { usual } else { usual.max(self.last + self.apart as u64) };
            if due < until {
                self.told = None;
                let top = block.as_flattened().iter().fold(0.0f32, |top, x| top.max(x.abs())) * LOUDER;
                let has_one = told.hit.cause == Blast && (top >= COVERS || self.blast != 0 && told.at.abs_diff(self.blast) < BLASTS);
                if has_one {
                    self.came[2] += told.many;
                } else {
                    self.begin(&told, due.max(from), from, share);
                }
            }
        }
        self.cramps(block.len(), share);
    }

    /// Schedules the impact of a hit at the position `due`, in a block that begins at `from`.
    fn begin(&mut self, told: &Told, due: u64, from: u64, share: f32) {
        if told.hit.cause == Cigarette {
            return self.ticks(told, (due - from) as f32 / RATE, share);
        }
        self.row = if self.last != 0 && due - self.last < (OVER * RATE) as u64 { self.row + 1 } else { 0 };
        let row = if told.hit.cause == Bullet { ROW[0].powi(self.row).max(ROW[1]) } else { 1.0 };
        self.apart = APART * self.grains.unlike(VARIES) * RATE;
        self.last = due.max(1);
        self.came[0] += 1;
        self.came[1] += told.many;
        let hit = told.hit;
        let fist = hit.cause == Blow && hit.weight as u8 <= Weight::Medium as u8;
        let Impact { push, again, crack, crunch } = match hit.cause {
            Bullet => BULLETS[hit.weight as usize],
            Blow if !fist => CLUB,
            Blow | Cigarette => FIST,
            Blade => EDGE,
            Blast => SPLINTER,
        };
        // Neither the position nor the part of the body is known for an explosion, only who caused it.
        let (side, [sharp, strong, high], crunch) = match hit.part {
            _ if hit.cause == Blast => (0.0, PLACES[0], crunch),
            Part::Torso if hit.armour => (LEANS * hit.side, PLATE, 0.0),
            part => (LEANS * hit.side, PLACES[part as usize], crunch),
        };
        let behind = hit.ahead < BEHIND;
        let [less, lower] = if behind { DULLER } else { [1.0; 2] };
        let (high, by) = (high * lower * self.grains.unlike(UNLIKE[0]), self.grains.unlike(UNLIKE[1]) * share * row);
        let pushed = mix(push.1, hit.hard) * strong * by * if behind { -1.0 } else { 1.0 };
        let sharp = sharp * less * by * mix([0.85, 1.0], hit.hard);
        let (peak, hands) = ((due - from) as i32 + push.0.lead(), grain::hands(side));
        if fist {
            let level = (mix(KNOCK.1, hit.hard) * strong.max(LEAST_OF_KNOCK) * by).min(1.0);
            self.grains.hit((peak as f32 / RATE - KNOCK.2).max(0.0), KNOCK.0 * high, Knock, level, side);
        } else {
            self.pushes.put(push.0, peak, hands.map(|hand| hand * pushed));
        }
        if again.1 > 0.0 {
            self.pushes.put(push.0, peak + (again.0 * RATE) as i32, hands.map(|hand| hand * pushed * again.1));
        }
        let at = peak as f32 / RATE;
        self.grains.click(at - CRACKS, crack.0 * high, crack.1 * sharp, side, !behind);
        for (late, hz, loud) in CRUNCH.into_iter().filter(|_| crunch > 0.0) {
            let (late, hz) = (late * self.grains.unlike(0.10), hz * high * self.grains.unlike(UNLIKE[0]));
            self.grains.hit(at + late, hz, Crisp, loud * crunch * sharp, side);
        }
        if hit.cause == Blade {
            self.grains.hit(at + SECOND.0, SECOND.1 * high, Crisp, SECOND.2 * crack.1 * sharp, side);
        }
        if super::measure::ON && self.lines < 300 {
            self.lines += 1;
            let [left, right] = hands.map(|hand| hand * pushed);
            tracing::info!(
                "TEST hits taken: impact {:.0} ms after the report: {:?} ({:?}, {:?}){}, hardness {:.2}, {} hits, push {left:.2} left, {right:.2} right, crack {:.2}, number {} of a series, strength {:.0}%",
                due.saturating_sub(told.at) as f32 / 48.0, hit.cause, hit.weight, hit.part, if hit.armour { " on armour" } else { "" }, hit.hard, told.many, crack.1 * sharp, self.row + 1, 100.0 * share
            );
        }
    }

    /// Schedules the tick of a cigarette and its glow, `after` the start of the block (s). They do not count for a series of
    /// impacts.
    fn ticks(&mut self, told: &Told, after: f32, share: f32) {
        self.came[0] += 1;
        self.came[1] += told.many;
        let (side, by) = (LEANS * told.hit.side, self.grains.unlike(UNLIKE[1]) * share);
        let hz = TICK.0 * self.grains.unlike(UNLIKE[0]);
        self.grains.hit(after, hz, Crisp, TICK.1 * by, side);
        let (many, mut at) = (if self.grains.dice.roll() < 0.5 { 2 } else { 3 }, after);
        for n in 0..many {
            at += mix(GLOWS, self.grains.dice.roll());
            let hz = GLOW.0 * self.grains.unlike(0.10);
            self.grains.hit(at, hz, Crisp, mix(GLOW.1, n as f32 / (many - 1) as f32) * by, side);
        }
        if super::measure::ON && self.lines < 300 {
            self.lines += 1;
            tracing::info!("TEST hits taken: a cigarette, {many} ticks after the first one, {:+.2} to the right, strength {:.0}%", told.hit.side, 100.0 * share);
        }
    }

    /// The effect of a stun gun during the next `frames`.
    fn cramps(&mut self, frames: usize, share: f32) {
        let told = STUNNED.load(Acquire);
        // The push of the first contact and those of the cramps peak this long after they begin.
        let lead = Push::Sharp.lead();
        if told != 0 && told != self.stunned {
            self.stunned = told;
            if share > 0.0 {
                self.stun = Some(Stun { since: 0.0, next: 0.070, other: false });
                self.came[3] += 1;
                let (push, hz, crack) = DARTS;
                self.pushes.put(Push::Heavy, Push::Heavy.lead(), [push * share; 2]);
                self.grains.click(Push::Heavy.lead() as f32 / RATE - CRACKS, hz, crack * share, 0.0, true);
            }
        }
        let Some(stun) = &mut self.stun else { return };
        if told == 0 && stun.since >= LASTS[0] || share <= 0.0 {
            // What has been scheduled is completed.
            self.stun = None;
            return;
        }
        let to = stun.since + frames as f32 / RATE;
        while stun.next < to {
            let after = (stun.next - stun.since).max(0.0);
            stun.other = !stun.other;
            let hz = mix(STINGS, self.grains.dice.roll());
            if stun.next < CRAMPS.0 {
                let part = stun.next / CRAMPS.0;
                let (push, crack) = (mix(CRAMP[0], part), mix(CRAMP[1], part));
                let side = 0.35 * (2.0 * self.grains.dice.roll() - 1.0);
                let way = if stun.other { -1.0 } else { 1.0 };
                self.pushes.put(Push::Sharp, (after * RATE) as i32 + lead, grain::hands(side).map(|hand| hand * way * push * share));
                self.grains.click(after + lead as f32 / RATE - CRACKS, hz, crack * share, side, !stun.other);
                stun.next += CRAMPS.1 * self.grains.unlike(CRAMPS.2);
            } else {
                let part = ((stun.next - CRAMPS.0) / (LASTS[1] - CRAMPS.0)).min(1.0).sqrt();
                let side = SIDES * if stun.other { -1.0 } else { 1.0 } * self.grains.unlike(0.25);
                let loud = mix(FADES, part) * share * self.grains.unlike(0.15);
                self.grains.hit(after + lead as f32 / RATE, hz, Crisp, loud, side);
                stun.next += mix(EVERY, self.grains.dice.roll());
            }
        }
        stun.since = to;
        if to >= LASTS[1] {
            self.stun = None;
        }
    }

    /// Adds the effect to a part of the block. Returns its level in the near future (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        super::canopy::blend(&mut self.pushes, &mut self.grains, to)
    }

    /// Summary for the log since the last call. None: no hits.
    pub(super) fn told(&mut self) -> Option<String> {
        let [impacts, hits, without, stuns] = std::mem::take(&mut self.came);
        (hits + without + stuns > 0).then(|| format!("hits taken: {hits} in {impacts} impacts, {without} with the title's explosion alone, stun gun {stuns}x"))
    }
}

// ---- The player's own stun gun -----------------------------------------------

/// The title's knock of a shot ends this long after its first sound has begun. Each further sound within the second
/// value belongs to the same shot (frames). The gun itself needs more than 2 s from one shot to the next.
const KNOCKS: u64 = 3840;
const ONE_SHOT: u64 = 19_200;
/// The crackle: level of its first and of its last sting, 32 and 27 dB above the perception threshold; and intervals (s),
/// so that all of it takes 180 ms at most.
const CRACKLE: [f32; 2] = [0.402, 0.228];
const CLOSE: [f32; 2] = [0.030, 0.057];
/// Factors of the level for the frequencies of [`STINGS`]: with them, all are equally strong (felt.rs).
const EVEN: [f32; 2] = [0.82, 1.24];
/// Position between the hands: the left one has half the level of the right one, which holds the gun.
const HOLDS: f32 = 0.625;

/// The effect of the player's own stun gun. Used on the audio thread.
pub(super) struct Own {
    grains: Grains,
    heard: Reader,
    /// Position of the title's first sound of the last shot (0: none), and number of stings in its crackle, in all and
    /// still to come.
    shot: u64,
    many: u8,
    left: u8,
    /// Position of the next sting.
    next: u64,
    /// For the log, since the last summary: shots.
    came: u32,
    /// Diagnostic builds: number of lines written.
    lines: u32,
}

impl Own {
    pub(super) fn new(seed: u64) -> Self {
        Self { grains: Grains::new(seed), heard: Reader::new(), shot: 0, many: 0, left: 0, next: 0, came: 0, lines: 0 }
    }

    /// Called before each block of `frames`, whose first one has the position `from` in the title's mix. `share`:
    /// strength as configured, 0: off.
    pub(super) fn hears(&mut self, from: u64, frames: usize, share: f32) {
        for sound in self.heard.by_ref().filter(is_shot) {
            if self.shot == 0 || sound.at >= self.shot + ONE_SHOT {
                (self.shot, self.next) = (sound.at.max(1), sound.at + KNOCKS);
                self.many = if self.grains.dice.roll() < 0.5 { 3 } else { 4 };
                self.left = self.many;
                self.came += 1;
                if super::measure::ON && self.lines < 100 {
                    self.lines += 1;
                    tracing::info!("TEST own stun gun: {:?} no {} ({:?}) begins, {} stings after it", sound.what, sound.wave, sound.kind, self.many);
                }
            }
        }
        if share <= 0.0 {
            self.left = 0;
        }
        while self.left > 0 && self.next < from + frames as u64 {
            self.left -= 1;
            let part = 1.0 - f32::from(self.left) / f32::from(self.many - 1);
            let loud = mix(CRACKLE, part) * self.grains.unlike(0.04);
            let (high, at) = (self.grains.dice.roll(), self.next.max(from));
            self.grains.hit((at - from) as f32 / RATE, mix(STINGS, high), Crisp, loud * mix(EVEN, high) * share, HOLDS);
            self.next = at + (mix(CLOSE, self.grains.dice.roll()) * RATE) as u64;
        }
    }

    /// Adds the effect to a part of the block. Returns its level in the near future (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.grains.blend(to);
        self.grains.soon(super::order::AHEAD).min(HIGHEST) / LOUDER
    }

    /// Summary for the log since the last call. None: no shots.
    pub(super) fn told(&mut self) -> Option<String> {
        let shots = std::mem::take(&mut self.came);
        (shots > 0).then(|| format!("own stun gun: {shots} shots heard"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt::{best, over};
    use super::super::grain::tests::between;
    use super::super::push::tests::{played, side, ways};
    use super::super::{FRAME, heard, tests::one};
    use super::*;

    const HIT: Hit = Hit { cause: Bullet, weight: Weight::Medium, part: Part::Torso, armour: false, hard: 0.5, side: 0.0, ahead: 1.0 };
    /// First number of the title's sources, not used by any other test, and by how many mixer frames the output follows
    /// the mixer.
    const ID: u16 = 3420;
    const LAG: usize = 3;

    /// The title's mixer and the audio thread behind it.
    struct Pad {
        hurt: Hurt,
        own: Own,
        _one: std::sync::MutexGuard<'static, ()>,
    }

    impl Pad {
        fn new() -> Self {
            let one = one();
            stuns(false);
            (0..400).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
            Self { hurt: Hurt::new(5), own: Own::new(9), _one: one }
        }

        /// Renders `frames` mixer frames at the strength `share`. `script`: called before each frame; `sounds`: sounds of
        /// the title: the frame in which each begins, what it is, and its kind; `title`: level of the title's haptics.
        fn with(&mut self, frames: usize, share: f32, mut script: impl FnMut(usize), sounds: &[(usize, What, Kind)], title: f32) -> Vec<[f32; 2]> {
            let mut all = Vec::new();
            for n in 0..frames {
                script(n);
                for (id, &(_, what, kind)) in (ID..).zip(sounds).filter(|(_, s)| s.0 == n) {
                    heard::plays(id, what, n as u32, [0.3; 2], RING.got(), || (kind, 200.0));
                }
                RING.push(&[0.0; FRAME], &[0.0; FRAME]);
                self.hurt.hears(RING.got() - (LAG * FRAME) as u64, &[[title / LOUDER; 2]; FRAME], share);
                self.own.hears(RING.got() - (LAG * FRAME) as u64, FRAME, share);
                let mut block = [[0.0; 2]; FRAME];
                block.chunks_mut(128).for_each(|piece| _ = (self.hurt.add(piece), self.own.add(piece)));
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
            }
            all
        }

        fn one(&mut self, hit: Hit) -> Vec<[f32; 2]> {
            let all = self.with(90, 1.0, |n| if n == 0 { hits(hit) }, &[], 0.0);
            // The series is over before the next one.
            self.with(90, 1.0, |_| {}, &[], 0.0);
            all
        }
    }

    /// Beginning of each impact (ms), separated by at least 30 ms below 2% of full scale.
    fn begins(of: &[[f32; 2]]) -> Vec<f32> {
        onsets(of, 30)
    }

    /// The same for impacts that are separated by at least `gap` ms.
    fn onsets(of: &[[f32; 2]], gap: usize) -> Vec<f32> {
        let (mut all, mut quiet) = (Vec::new(), usize::MAX);
        for (i, x) in of.iter().enumerate() {
            if x[0].abs().max(x[1].abs()) > 0.02 {
                if quiet > 48 * gap {
                    all.push(i as f32 / 48.0);
                }
                quiet = 0;
            } else {
                quiet = quiet.saturating_add(1);
            }
        }
        all
    }

    #[test]
    fn a_hit_is_transferred_completely() {
        for cause in CAUSES {
            for armour in [false, true] {
                for (hard, side, ahead) in [(0.0, -1.0, -1.0), (1.0, 1.0, 1.0), (0.6, 0.0, 0.0), (7.0, -9.0, f32::NAN)] {
                    let hit = Hit { cause, armour, hard, side, ahead, ..HIT };
                    let (number, near) = (hit.number(), |a: f32, b: f32, by: f32| (a - b.clamp(-1.0, 1.0)).abs() <= 0.5 / by + 1e-3);
                    let is = Hit::of(number);
                    assert!((1..1 << BITS).contains(&number) && (is.cause, is.armour) == (cause, armour), "{hit:?} {is:?}");
                    assert!(near(is.hard, hard, HARD) && near(is.side, side, AROUND) && (ahead.is_nan() || near(is.ahead, ahead, AHEADS)), "{hit:?} {is:?}");
                }
            }
        }
    }

    /// What the shell does in the left hand (m/s²): backwards, forwards; share of the energy above 90 Hz; and duration above
    /// a tenth of the peak (ms). Averages, as frequency and level vary at random.
    fn moves(pad: &mut Pad, hit: Hit) -> [f32; 4] {
        let mut sum = [0.0f32; 4];
        for _ in 0..6 {
            let is = played(&side(&pad.one(hit), 0));
            let ([back, forth], top) = (ways(&is), ways(&is).into_iter().fold(0.0, f64::max));
            let [from, to] = [is.iter().position(|x| x.abs() > 0.1 * top), is.iter().rposition(|x| x.abs() > 0.1 * top)].map(Option::unwrap);
            let is: Vec<f32> = is.iter().map(|x| *x as f32).collect();
            for (sum, x) in sum.iter_mut().zip([back as f32, forth as f32, between(&is, 90, 900), (to - from) as f32 / 48.0]) {
                *sum += x / 6.0;
            }
        }
        sum
    }

    /// Every cause is one impact that rises with the damage. All but a fist push the shell backwards, and a hit from behind forwards.
    #[test]
    fn each_hit_is_one_push_in_its_direction() {
        let mut pad = Pad::new();
        for (cause, armour, least) in [(Bullet, false, 4.5), (Bullet, true, 3.5), (Blow, false, 3.5), (Blade, false, 2.6), (Blast, false, 4.5)] {
            let weight = if cause == Blow { Weight::Heavy } else { HIT.weight };
            let [light, middle, heavy] = [0.0, 0.5, 1.0].map(|hard| moves(&mut pad, Hit { cause, armour, hard, weight, ..HIT }));
            println!("{cause:?}, armour {armour}: {light:.2?} {middle:.2?} {heavy:.2?}");
            assert!(light[0] >= least && middle[0] > light[0] + 0.2 && heavy[0] > middle[0] && heavy[0] < 9.0, "{cause:?}, armour {armour}");
            assert!([light, middle, heavy].iter().all(|of| of[0] > 1.35 * of[1] && of[3] < 75.0), "{cause:?}, armour {armour}");
            let of = pad.one(Hit { cause, armour, weight, ..HIT });
            assert!(begins(&of).len() == 1 && of.iter().flatten().all(|x| x.abs() < 1.0));
            if cause != Blast {
                let back = moves(&mut pad, Hit { cause, armour, weight, ahead: -1.0, ..HIT });
                assert!(back[1] > 1.35 * back[0] && back[1] > 0.8 * middle[0], "{cause:?}, armour {armour}: from behind {back:.2?}");
                let beside = moves(&mut pad, Hit { cause, armour, weight, ahead: 0.0, ..HIT });
                assert!(beside[0] > 1.35 * beside[1], "{cause:?}, armour {armour}: from the side {beside:.2?}");
            }
        }
    }

    /// A bullet has a crack and a crunch, so that it is no low thump; the heavier the gun is, the stronger. A blunt weapon is
    /// duller than a fist and lasts longer, and a blade has hardly any weight.
    #[test]
    fn the_weapon_decides_how_heavy_it_is() {
        let mut pad = Pad::new();
        let bullets = WEIGHTS.map(|weight| moves(&mut pad, Hit { weight, ..HIT }));
        println!("bullets: {bullets:.2?}");
        assert!(bullets.windows(2).all(|of| of[1][0] > of[0][0] + 0.5) && bullets[..3].iter().all(|of| of[2] > 0.28) && bullets[3][3] > bullets[1][3] + 10.0);
        let [fist, club] = [Weight::Medium, Weight::Heavy].map(|weight| moves(&mut pad, Hit { cause: Blow, weight, ..HIT }));
        let blade = moves(&mut pad, Hit { cause: Blade, ..HIT });
        println!("a fist {fist:.2?}, a blunt weapon {club:.2?}, a blade {blade:.2?}");
        assert!(club[3] > fist[3] + 10.0 && club[2] < 0.14 && fist[2] < 0.35 && blade[2] > 0.5 && blade[0] < fist[0] - 2.0);
    }

    /// An arm is hit more briefly and brightly than the torso, a leg more dully and less, and the head has the sharpest edge.
    /// The side is that of the attacker for each of them. Armour counts for the torso only.
    #[test]
    fn the_part_of_the_body_decides_what_it_is_like() {
        let mut pad = Pad::new();
        let [torso, arm, leg, head] = PARTS.map(|part| moves(&mut pad, Hit { part, ..HIT }));
        println!("torso {torso:.2?}, arm {arm:.2?}, leg {leg:.2?}, head {head:.2?}");
        assert!(arm[2] > torso[2] + 0.03 && arm[0] < torso[0] && leg[2] < torso[2] - 0.02 && leg[0] < torso[0] - 0.8 && head[2] > torso[2] + 0.04 && head[0] > torso[0] - 0.3);
        for part in PARTS {
            let of = pad.one(Hit { part, side: 1.0, ahead: 0.0, ..HIT });
            assert!(over(&side(&of, 1)) > over(&side(&of, 0)) + 8.0, "{part:?}");
        }
        let armour = [Part::Torso, Part::Leg].map(|part| moves(&mut pad, Hit { part, armour: true, ..HIT }));
        println!("armour: {armour:.2?}");
        assert!(armour[0][2] > torso[2] && armour[0][3] < torso[3] - 5.0 && (armour[1][0] - leg[0]).abs() < 0.5);
    }

    /// Bullets in quick succession become a little weaker, blows do not.
    #[test]
    fn blows_in_quick_succession_keep_their_level() {
        let mut pad = Pad::new();
        for (cause, weight, from, to) in [(Bullet, Weight::Medium, -2.6, -0.8), (Blow, Weight::Medium, -0.8, 0.8), (Blow, Weight::Heavy, -0.8, 0.8), (Blade, Weight::Medium, -0.8, 0.8)] {
            // Eight of them, 0.16 s apart, several times.
            let (mut first, mut last) = (0.0, 0.0);
            for _ in 0..12 {
                let of = pad.with(300, 1.0, |n| if n % 30 == 0 && n < 240 { hits(Hit { cause, weight, ..HIT }) }, &[], 0.0);
                let each: Vec<f32> = begins(&of).into_iter().map(|at| hands_at(&of, at)[0]).collect();
                assert_eq!(each.len(), 8, "{cause:?}");
                (first, last) = (first + each[0] / 12.0, last + each[5..].iter().sum::<f32>() / 36.0);
            }
            println!("{cause:?} ({weight:?}): the first one {first:.1} dB, the last ones {last:.1}");
            assert!((from..to).contains(&(last - first)), "{cause:?}: {first} {last}");
        }
    }

    /// The side of the attacker has 8.5 to 12 dB more; in front and behind both hands have the same.
    #[test]
    fn the_side_of_the_attacker_is_stronger() {
        let mut pad = Pad::new();
        for (cause, armour) in [(Bullet, false), (Bullet, true), (Blow, false), (Blade, false)] {
            for at in [-1.0f32, 1.0] {
                let of = pad.one(Hit { cause, armour, side: at, ahead: 0.0, ..HIT });
                let [left, right] = [0, 1].map(|h| over(&side(&of, h)));
                assert!((7.5..=12.5).contains(&((right - left) * at)) && left.min(right) > 24.0, "{cause:?} {at}: {left} {right}");
            }
            assert!([1.0, -1.0].map(|ahead| pad.one(Hit { cause, armour, ahead, ..HIT })).iter().all(|of| (over(&side(of, 0)) - over(&side(of, 1))).abs() < 0.5));
        }
    }

    /// Automatic fire: single impacts with pauses, all hits are included, and the level decreases only slightly.
    #[test]
    fn automatic_fire_remains_separate_impacts() {
        for every in [4usize, 9, 13, 19] {
            let mut pad = Pad::new();
            // Hits for two seconds, one every 21 to 101 ms.
            let of = pad.with(480, 1.0, |n| if n < 375 && n.is_multiple_of(every) { hits(Hit { hard: 0.2, ..HIT }) }, &[], 0.0);
            let at = begins(&of);
            assert!(at.windows(2).all(|w| w[1] - w[0] > 90.0), "{every}: {at:?}");
            assert!((15..=22).contains(&at.len()), "{every}: {at:?}");
            let [_, many, ..] = pad.hurt.came;
            assert_eq!(many as usize, 375usize.div_ceil(every), "{every}");
            let level = |from: f32| best(&of[(from * 48.0) as usize..((from + 80.0) * 48.0) as usize]);
            assert!(level(*at.last().unwrap()) > 30.0 && level(at[0]) > 33.0, "{every}: {} {}", level(at[0]), level(*at.last().unwrap()));
        }
    }

    /// The impact begins with the first block after the report, whatever the title plays.
    #[test]
    fn it_begins_at_once() {
        let mut pad = Pad::new();
        for sounds in [vec![], vec![(6usize, What::Bank(436), Kind::Fights)], vec![(0, What::Bank(14), Kind::Fights)]] {
            let of = pad.with(180, 1.0, |i| if i == 0 { hits(HIT) }, &sounds, 0.0);
            assert!(begins(&of)[0] < 8.0, "{:?}", begins(&of));
        }
    }

    #[test]
    fn an_explosion_of_the_title_stands_for_its_damage() {
        let blast = Hit { cause: Blast, ..HIT };
        let mut pad = Pad::new();
        assert!(pad.with(120, 1.0, |n| if n == 20 { hits(blast) }, &[(12, What::Bank(418), Kind::Explosions)], 0.0).iter().all(|x| *x == [0.0; 2]));
        assert!(pad.with(120, 1.0, |n| if n == 20 { hits(blast) }, &[], 0.8).iter().all(|x| *x == [0.0; 2]));
        assert_eq!(pad.hurt.came, [0, 0, 2, 0]);
        let of = pad.one(blast);
        assert!(begins(&of).len() == 1 && begins(&of)[0] > 55.0, "without one there is an impact");
        assert_eq!(begins(&pad.with(120, 1.0, |n| if n == 0 { hits(HIT) }, &[], 0.8)).len(), 1, "a bullet always has its own");
    }

    /// A stun gun: a hard jolt, short jolts of alternating direction 40 to 65 ms apart, which become weaker, and then single
    /// stings. It ends with the stun, after two seconds at the latest.
    #[test]
    fn a_stun_gun_jolts_and_fades() {
        for (stunned, lasts) in [(20usize, 0.40f32), (200, 1.07), (900, 2.0)] {
            let mut pad = Pad::new();
            let of = pad.with(950, 1.0, |n| if n == 0 { stuns(true) } else if n == stunned { stuns(false) }, &[], 0.0);
            stuns(false);
            let ends = of.iter().rposition(|x| x[0].abs().max(x[1].abs()) > 0.02).unwrap() as f32 / RATE;
            assert!((lasts - 0.13..lasts + 0.08).contains(&ends), "{stunned}: {ends}");
            assert!(of.iter().flatten().all(|x| x.abs() < 1.0));
            let is = played(&side(&of, 0));
            let top = |from: f32, to: f32| ways(&is[(from * 48.0) as usize..(to * 48.0) as usize]);
            let ([back, _], first) = (top(0.0, 60.0), top(60.0, 200.0));
            println!("stunned for {stunned} frames: {back:.1} m/s² at first, then {:.1?}, {:.1?}", first, top(300.0, 400.0));
            assert!(back > 7.0 && first.iter().all(|x| (2.8..6.5).contains(x)), "{back} {first:?}");
            if lasts > 1.9 {
                let (later, last) = (top(560.0, 740.0), top(1500.0, 1950.0));
                assert!(later.iter().all(|x| (1.2..4.0).contains(x)) && last[0] < 0.6 * first[0], "{later:?} {last:?}");
            }
        }
        // At an interval of 53 ms, 12 to 15 jolts in the first 0.75 s.
        let mut pad = Pad::new();
        let _ = pad.with(150, 1.0, |n| if n == 0 { stuns(true) }, &[], 0.0);
        stuns(false);
        assert_eq!(pad.hurt.came[3], 1);
    }

    /// Levels in the left and in the right hand (dB) of the grain that begins at `at` (ms).
    fn hands_at(of: &[[f32; 2]], at: f32) -> [f32; 2] {
        let part = &of[(at * 48.0) as usize..((at + 9.0) * 48.0) as usize];
        [0, 1].map(|h| over(&side(part, h)))
    }

    /// Puts a stun gun into the player's hand, and at the end nothing.
    struct Armed;
    impl Armed {
        fn new() -> Self {
            crate::title::as_if(false, (7, crate::trigger::group::STUN_GUN), [None; 2]);
            Self
        }
    }
    impl Drop for Armed {
        fn drop(&mut self) {
            crate::title::as_if(false, (0, 0), [None; 2]);
        }
    }

    /// The title's three sounds of a shot, the first of which begins in the frame `n`; and when its knock ends (ms).
    fn shot(n: usize) -> [(usize, What, Kind); 3] {
        [(n, What::Bank(430), Kind::Shots), (n + 5, What::Bank(430), Kind::Shots), (n + 16, What::Bank(430), Kind::Shots)]
    }
    fn knocked(n: usize) -> f32 {
        (n + LAG - 1) as f32 * FRAME as f32 / 48.0 + 80.0
    }

    /// Three or four stings, 30 to 60 ms apart, from 27 to 22 dB in the right hand, 6 dB less in the left one; and nothing
    /// after them.
    #[test]
    fn a_shot_of_the_own_stun_gun_crackles_once() {
        let mut pad = Pad::new();
        let _armed = Armed::new();
        let mut counts = [0; 2];
        for _ in 0..12 {
            let of = pad.with(400, 1.0, |_| {}, &shot(20), 0.0);
            let at = onsets(&of, 12);
            counts[at.len() - 3] += 1;
            assert!((-1.0..7.0).contains(&(at[0] - knocked(20))) && at[at.len() - 1] - at[0] < 173.0, "{at:?}");
            assert!(at.windows(2).all(|w| (28.0..60.0).contains(&(w[1] - w[0]))), "{at:?}");
            let db: Vec<_> = at.iter().map(|at| hands_at(&of, *at)).collect();
            assert!((31.0..33.0).contains(&db[0][1]) && (26.0..28.0).contains(&db[db.len() - 1][1]) && db.windows(2).all(|w| w[1][1] < w[0][1]), "{db:?}");
            assert!(db.iter().all(|[left, right]| (5.0..7.0).contains(&(right - left))), "{db:?}");
        }
        assert!(counts.iter().all(|n| *n > 1), "{counts:?}");
        assert_eq!(pad.own.came, 12);
        // The bank is sufficient; and two shots in quick succession are two.
        assert!(pad.with(150, 1.0, |_| {}, &[(20, What::Bank(430), Kind::Other)], 0.0).iter().any(|x| x[1] != 0.0));
        let of = pad.with(300, 1.0, |_| {}, &[shot(20), shot(110)].concat(), 0.0);
        let at = onsets(&of, 100);
        assert!(at.len() == 2 && (at[1] - knocked(110)).abs() < 7.0, "{at:?}");
    }

    /// Another gun, a vehicle's own gun, another sound, and a strength of 0.
    #[test]
    fn nothing_else_crackles() {
        let mut pad = Pad::new();
        let silent = |pad: &mut Pad, share: f32, sounds: &[(usize, What, Kind)]| pad.with(150, share, |_| {}, sounds, 0.0).iter().all(|x| *x == [0.0; 2]);
        crate::title::as_if(false, (7, crate::trigger::group::PISTOL), [None; 2]);
        assert!(silent(&mut pad, 1.0, &shot(20)));
        let _armed = Armed::new();
        assert!(silent(&mut pad, 0.0, &shot(20)) && silent(&mut pad, 1.0, &[]));
        assert!(silent(&mut pad, 1.0, &[(20, What::Bank(35), Kind::Steps)]));
        crate::title::drives(true);
        assert!(silent(&mut pad, 1.0, &shot(20)));
        crate::title::drives(false);
        assert!(!silent(&mut pad, 1.0, &shot(20)));
    }

    /// One tick on the side of the ped, and two or three weaker ones within 120 ms; no pulse, and no part of a series.
    #[test]
    fn a_cigarette_is_a_tick_and_its_glow() {
        // Share of the energy below 110 Hz, in the hand in which it is stronger.
        let low = |of: &[[f32; 2]]| between(&side(of, usize::from(over(&side(of, 1)) > over(&side(of, 0)))), 0, 110);
        let mut pad = Pad::new();
        for at in [-1.0f32, 0.0, 1.0, -1.0, 0.0, 1.0] {
            let of = pad.one(Hit { cause: Cigarette, side: at, ahead: 0.0, ..HIT });
            let when = onsets(&of, 10);
            let db: Vec<_> = when.iter().map(|when| hands_at(&of, *when)).collect();
            assert!((3..=4).contains(&when.len()) && when[when.len() - 1] - when[0] <= 121.0, "{at}: {when:?}");
            let near = usize::from(at > 0.0);
            assert!((30.0..32.5).contains(&db[0][near]) && db[1..].iter().all(|x| (23.0..27.5).contains(&x[near]) && x[near] < db[0][near] - 1.0), "{at}: {db:?}");
            assert!(db.iter().all(|x| if at == 0.0 { (x[0] - x[1]).abs() < 0.1 } else { (8.5..12.0).contains(&((x[1] - x[0]) * at)) }), "{at}: {db:?}");
            assert!(low(&of) < 0.2, "{at}: {}", low(&of));
        }
        assert!(low(&pad.one(Hit { cause: Blow, hard: 0.05, ..HIT })) > 0.5);
        // A blow 0.24 s later is the first one of its series. Together with a blow, only the blow is felt.
        let (blow, cigarette) = (Hit { cause: Blow, hard: 0.0, ..HIT }, Hit { cause: Cigarette, hard: 1.0, ..HIT });
        pad.with(120, 1.0, |n| match n { 0 => hits(cigarette), 45 => hits(blow), _ => {} }, &[], 0.0);
        assert_eq!((pad.hurt.row, pad.hurt.came[0]), (0, 9));
        assert_eq!([blow.and(cigarette).cause, cigarette.and(blow).cause, cigarette.and(cigarette).cause], [Blow, Blow, Cigarette]);
    }

    /// At a strength of 0 there is nothing, and nothing is made up for later; at 300% the output stays within the range.
    #[test]
    fn the_strength_applies_to_all_of_it() {
        let mut pad = Pad::new();
        let all = |n: usize| match n { 0 | 30 => hits(Hit { hard: 1.0, ..HIT }), 40 => stuns(true), 200 => stuns(false), _ => {} };
        assert!(pad.with(300, 0.0, all, &[], 0.0).iter().all(|x| *x == [0.0; 2]));
        assert!(pad.with(300, 1.0, |_| {}, &[], 0.0).iter().all(|x| *x == [0.0; 2]));
        let [half, whole, three] = [0.5, 1.0, 3.0].map(|share| pad.with(300, share, all, &[], 0.0));
        assert!(best(&half) + 4.0 < best(&whole) && best(&three) > best(&whole) + 1.0, "{} {} {}", best(&half), best(&whole), best(&three));
        assert!(three.iter().flatten().all(|x| x.abs() <= 1.0));
    }
}
