//! The moment in which the player opens a bag of chips, a bottle or a can, or bites into an apple. Nothing else that is heard of food and
//! drinks has haptics: neither as they are taken, chewed, crumpled or swallowed, nor as they are put away.
//!
//! The title replaces the model of an item as its opening begins (src/items.rs), and each kind is open a fixed time after that
//! ([`HOW`]). In that time the course of its sound is followed: ahead.rs reports the peak of each window of 1.33 ms before it is heard,
//! and [`Opening::takes`] sorts these windows into a ring of slots by the time at which they are heard. The item gives way where the
//! sound begins, or, for a bag, which crackles before that, at the loudest moment of the tear. This is one dry blow (grain.rs); the
//! sound around it is noise that follows its course (passing.rs), for a quarter of a second at most. A can has two blows, a small one
//! as the tab is lifted and a strong one as the lid gives way.
//!
//! The model of an apple is not replaced. Each bite is a sound of its own that begins with a crunch, while chewing is at most half as loud
//! ([`Opening::bites`]). It is a crack and a smaller one, and each bite is weaker than the one before it.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use super::RING;
use super::ahead::{EACH, LOOK, Told};
use super::grain::{Grains, Shape::{Knock, Tick}, hands};
use super::passing::{Band, CREST, IS};
use super::rain::{Dice, RATE, mix};

/// What can be opened, in the order of [`HOW`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub(super) enum Item {
    Bag,
    Bottle,
    Can,
    Apple,
}

/// One kind of item. Times in seconds.
struct How {
    /// When it is opened after its model has been replaced: earliest and latest time. An apple is not opened.
    within: [f32; 2],
    /// It begins where the mean level of so many slots reaches this one.
    begins: (f32, usize),
    /// It gives way at the loudest slot of the first span after that, as strongly as the loudest one of the second span.
    gives: [f32; 2],
    /// Length of the noise from the beginning on, and the maximum number of blows, at least [`APART`] from each other.
    lasts: f32,
    blows: u32,
    /// The blow: frequency of its edge and of its body (Hz), level of the edge at 100% (share of the actuators' range), and level of the
    /// body as a share of it.
    blow: ([f32; 2], f32, f32),
    /// Loudness of the title's sound for that level, and the exponent by which it grows.
    loud: (f32, f32),
}
/// Measured with the title's sounds. A bag begins to tear 0.69 to 0.72 s after the replacement of its model, and is loudest 60 to 110 ms
/// later. The cap of a bottle comes off after 0.14 s, with 0.1 s of crackling. The tab of a can clicks at once, and its lid gives way after
/// 0.14 s. A bite into an apple crunches two to six times within half a second. Above the perception threshold (felt.rs): 34 dB for a bag,
/// 34 dB for a bottle, 29 and 35 dB for a can, 35 dB for the first bite.
const HOW: [How; 4] = [
    How { within: [0.55, 1.15], begins: (0.075, 16), gives: [0.15, 0.15], lasts: 0.24, blows: 1, blow: ([172.0, 88.0], 0.44, 0.46), loud: (0.25, 0.5) },
    How { within: [-0.06, 0.40], begins: (0.12, 1), gives: [0.004, 0.10], lasts: 0.13, blows: 1, blow: ([226.0, 108.0], 0.58, 0.30), loud: (0.20, 0.5) },
    How { within: [-0.06, 0.45], begins: (0.12, 1), gives: [0.004, 0.08], lasts: 0.30, blows: 2, blow: ([206.0, 98.0], 0.60, 0.40), loud: (0.31, 0.95) },
    How { within: [0.0, 0.0], begins: (0.10, 3), gives: [0.09, 0.09], lasts: 0.20, blows: 2, blow: ([188.0, 92.0], 0.40, 0.50), loud: (0.28, 0.4) },
];
/// Level of each bite into an apple and of its second crack, relative to the first ones; and the minimum time between two bites (s).
const BITES: [f32; 4] = [1.0, 0.78, 0.64, 0.54];
const CRUNCHES: f32 = 0.55;
const CHEWS: f32 = 0.6;
/// An apple is held in one hand, the right one: the side of its bites ([`hands`]), and the factor for their level, as one hand feels less than both.
/// Everything else is opened with both hands.
const HELD: (f32, f32) = (1.0, 1.25);
/// Limits of the loudness relative to that in `loud`.
const LOUD: [f32; 2] = [0.40, 1.25];
/// Minimum time between two blows, and the time by which a blow may be late (s): the script reports an item up to one frame of the game
/// after its sound has begun.
const APART: f32 = 0.09;
const LATE: f32 = 0.04;
/// The body of a blow begins this much later than its edge (s).
const BODY: f32 = 0.002;

/// Length of a slot (frames): that of a window. Number of slots: 683 ms.
const SLOT: usize = LOOK;
const SLOTS: usize = 512;
/// Windows whose time has passed are sorted in at the present if they are at most this late (frames), as the beginning of a sound is not
/// known before it begins.
const MISSED: u64 = 4800;
/// The noise: the lowest level of the sound that is felt, that for the level `A[0]`, and the one from which on it no longer grows; the
/// level for the second one, as a share of the actuators' range, and the exponent by which it grows; the time constant with which it
/// falls (s), its centre frequency for a faint and for a loud sound (Hz), and the time for which it is faded out (s).
const HEARD: [f32; 3] = [0.012, 0.10, 0.30];
const A: [f32; 2] = [0.20, 0.70];
const FALLS: f32 = 0.006;
const HZ: [f32; 2] = [250.0, 205.0];
const FADES: f32 = 0.05;

/// Number of the interactions with an item so far, and when the model of an item was last replaced (frames of the ring; 0: never).
static RUN: AtomicU32 = AtomicU32::new(0);
static OPENED: AtomicU64 = AtomicU64::new(0);

/// Called by the script: another interaction begins; and the model of the item has been replaced.
pub(crate) fn begins() {
    RUN.fetch_add(1, Relaxed);
}

pub(crate) fn opened() {
    OPENED.store(RING.got().max(1), Relaxed);
}

fn slots(seconds: f32) -> i64 {
    (seconds * RATE / SLOT as f32) as i64
}

/// The side on which an item is felt, and the factor for its level.
fn held(item: Item) -> (f32, f32) {
    if item == Item::Apple { HELD } else { (0.0, 1.0) }
}

/// Used on the sound thread.
pub(super) struct Opening {
    dice: Dice,
    band: Band,
    /// For each slot: its number plus 1, the level of the sound, and the item that sounds.
    slots: [(u64, f32, Item); SLOTS],
    /// Position of the first frame that has not been generated yet, on the time axis of the slots.
    next: u64,
    /// The last replacement of a model that has been seen; the slot of the one whose item has not been opened yet; and the interaction in
    /// which one was opened.
    seen: u64,
    waits: Option<u64>,
    run: u32,
    /// The item that is opened: the slot in which that began, and the slot and the number of the last blow.
    now: Option<(Item, u64)>,
    blow: (u64, u32),
    /// The slot in which the last bite into an apple began, its number from 1 on, and the interaction to which it belongs.
    bite: (u64, usize, u32),
    /// Level of the noise at the end of the last slot, before the strength; its pitch; and the share of each hand in it.
    is: f32,
    hz: f32,
    of: [f32; 2],
}

impl Opening {
    pub(super) fn new(seed: u64) -> Self {
        Self { dice: Dice(seed | 1), band: Band::NEW, slots: [(0, 0.0, Item::Bag); SLOTS], next: 0, seen: OPENED.load(Relaxed), waits: None, run: 0, now: None, blow: (0, 0), bite: (0, 0, 0), is: 0.0, hz: HZ[0], of: [1.0; 2] }
    }

    /// Some windows of a sound of this item, which is played with these gains.
    pub(super) fn takes(&mut self, item: Item, told: &Told, gains: [f32; 2]) {
        let gain = gains[0].abs().max(gains[1].abs());
        if !gain.is_finite() || !(1.0..=4096.0).contains(&told.step) {
            return;
        }
        let late = self.next.saturating_sub(told.at);
        if late > MISSED {
            return;
        }
        for (i, look) in told.looks[..told.n.min(EACH)].iter().enumerate() {
            let [from, to] = [i, i + 1].map(|i| told.at + late + (i as f32 * told.step) as u64);
            // A window of a sound that is played slower covers several slots.
            for slot in from / SLOT as u64..(to.max(from + 1) - 1) / SLOT as u64 + 1 {
                let is = &mut self.slots[slot as usize % SLOTS];
                let loud = gain * look.top;
                if is.0 < slot + 1 || is.0 == slot + 1 && loud > is.1 {
                    *is = (slot + 1, loud, item);
                }
            }
        }
    }

    /// Level of the sound in this slot, and the item.
    fn level(&self, slot: u64) -> (f32, Item) {
        let (number, loud, item) = self.slots[slot as usize % SLOTS];
        if number == slot + 1 { (loud, item) } else { (0.0, item) }
    }

    /// The loudest of the slots in this range, and its level.
    fn loudest(&self, slots: std::ops::Range<u64>) -> (u64, f32) {
        slots.map(|slot| (slot, self.level(slot).0)).fold((0, 0.0), |top, is| if is.1 > top.1 { is } else { top })
    }

    /// Whether the sound of an item reaches in this slot the level with which its opening, or a bite, begins.
    fn begins(&self, slot: u64) -> bool {
        let (loud, item) = self.level(slot);
        let (least, many) = HOW[item as usize].begins;
        loud > 0.0 && (0..many as u64).map(|n| self.level(slot + n).0).sum::<f32>() / many as f32 >= least
    }

    /// Whether the item that sounds in this slot begins to be opened there. `since`: slot in which its model was replaced.
    fn starts(&self, slot: u64, since: u64) -> Option<Item> {
        let (item, after) = (self.level(slot).1, slot as i64 - since as i64);
        let [from, to] = HOW[item as usize].within.map(slots);
        ((from..to).contains(&after) && self.begins(slot)).then_some(item)
    }

    /// Whether the player bites into an apple in this slot.
    fn bites(&self, slot: u64) -> bool {
        self.level(slot).1 == Item::Apple && slot >= self.bite.0 + slots(CHEWS) as u64 && self.begins(slot)
    }

    /// Adds the noise to a block and schedules the blows in `grains`, whose next sample is the first one of the block. `at`: the time at
    /// which that is heard (frames of the ring); `gain`: factor for the noise; `strong`: the strength. Returns the highest level of the
    /// noise, and the item if it gives way in this block, with the level of the blow.
    pub(super) fn add(&mut self, at: u64, block: &mut [[f32; 2]], gain: f32, strong: f32, grains: &mut Grains) -> (f32, Option<(Item, f32)>) {
        let (from, to) = (at / SLOT as u64, (at + block.len() as u64).div_ceil(SLOT as u64));
        self.next = at + block.len() as u64;
        let opened = OPENED.load(Relaxed);
        if opened != self.seen {
            self.seen = opened;
            // A bag is replaced once more after it has been opened.
            self.waits = (RUN.load(Relaxed) != self.run || self.run == 0).then_some(opened / SLOT as u64);
        }
        if self.waits.is_some_and(|since| from > since + SLOTS as u64 * 2) {
            self.waits = None;
        }
        let mut gives = None;
        let late = slots(LATE) as u64;
        if self.now.is_none() && let Some(since) = self.waits
            && let Some((slot, item)) = (from.saturating_sub(late)..to).find_map(|slot| Some((slot, self.starts(slot, since)?)))
        {
            (self.now, self.waits, self.run, self.blow) = (Some((item, slot)), None, RUN.load(Relaxed), (0, 0));
        }
        if self.now.is_none() && super::items::holds() && let Some(slot) = (from.saturating_sub(late)..to).find(|slot| self.bites(*slot)) {
            let run = RUN.load(Relaxed);
            let nth = if self.bite.2 == run { self.bite.1 + 1 } else { 1 };
            (self.now, self.blow, self.bite) = (Some((Item::Apple, slot)), (0, 0), (slot, nth, run));
        }
        let less = if matches!(self.now, Some((Item::Apple, _))) { BITES[self.bite.1.clamp(1, BITES.len()) - 1] } else { 1.0 };
        if let Some((item, began)) = self.now {
            let how = &HOW[item as usize];
            // The blows that are due.
            let begins = if self.blow.1 == 0 { began } else { self.blow.0 + slots(APART) as u64 };
            let there = |slot: &u64| self.level(*slot).0 >= how.begins.0;
            let starts = if self.blow.1 == 0 { Some(began) } else { (begins.max(from.saturating_sub(late))..to).find(there) };
            if self.blow.1 < how.blows && let Some(starts) = starts {
                let [place, span] = how.gives.map(|s| slots(s) as u64 + 1);
                let (slot, top) = self.loudest(starts..starts + place);
                if slot < to {
                    let loud = self.loudest(starts..starts + span).1.max(top);
                    let ([edge, body], level, part) = how.blow;
                    let level = level * (loud / how.loud.0).clamp(LOUD[0], LOUD[1]).powf(how.loud.1) * strong * less * if item == Item::Apple && self.blow.1 > 0 { CRUNCHES } else { 1.0 };
                    let after = (slot * SLOT as u64).saturating_sub(at) as f32 / RATE;
                    let (side, more) = held(item);
                    let level = more * level;
                    grains.strike(after, (edge, Tick, level), (body, Knock, part * level), BODY, side);
                    self.blow = (starts, self.blow.1 + 1);
                    gives = Some((item, level));
                }
            }
        }
        (self.noise(at, block, gain * less), gives)
    }

    /// The noise around the blows.
    fn noise(&mut self, at: u64, block: &mut [[f32; 2]], gain: f32) -> f32 {
        let (mut highest, mut i) = (0.0f32, 0);
        if let Some((item, _)) = self.now {
            let (side, more) = held(item);
            self.of = hands(side).map(|part| part * more);
        }
        while i < block.len() {
            let now = at + i as u64;
            let slot = now / SLOT as u64;
            let many = ((SLOT as u64 - now % SLOT as u64) as usize).min(block.len() - i);
            let part = &mut block[i..i + many];
            i += many;
            let mut to = 0.0;
            if let Some((item, began)) = self.now {
                let lasts = HOW[item as usize].lasts;
                let after = (slot as i64 - began as i64).max(0) as f32 * SLOT as f32 / RATE;
                if after >= lasts {
                    self.now = None;
                } else {
                    let loud = self.level(slot).0;
                    let felt = ((loud - HEARD[0]) / HEARD[0]).clamp(0.0, 1.0) * A[0] * (loud.min(HEARD[2]) / HEARD[1]).max(0.0).powf(A[1]);
                    to = felt * ((lasts - after) / FADES).min(1.0);
                    self.hz += (mix(HZ, (loud / HEARD[2]).min(1.0)) - self.hz) * 0.2;
                }
            }
            let from = self.is;
            to = to.max(from * (-(many as f32) / RATE / FALLS).exp());
            self.is = if to < 0.0004 { 0.0 } else { to };
            if from == 0.0 && self.is == 0.0 {
                continue;
            }
            let (band, whole) = (Band::at(self.hz), 1.0 / (CREST * IS * (self.hz / 100.0).sqrt()));
            for (n, frame) in (1u16..).zip(part.iter_mut()) {
                self.dice.roll();
                let noise = [self.dice.0 as u32 as i32, (self.dice.0 >> 32) as u32 as i32].map(|n| n as f32 / 4_294_967_296.0);
                let made = self.band.step(noise, band).map(|x| x * whole);
                let level = gain * mix([from, self.is], f32::from(n) / many as f32);
                *frame = [0, 1].map(|hand| frame[hand] + self.of[hand] * level * made[hand] / (1.0 + made[hand] * made[hand]).sqrt());
            }
            highest = highest.max(gain * self.is);
        }
        highest
    }
}
