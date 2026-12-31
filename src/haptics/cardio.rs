//! Haptics for footfalls on a treadmill and pedal strokes on an exercise bike, as detected by src/cardio.rs. Both
//! repeat up to four times per second, so each of them is a single weak event:
//!
//! - A footfall on the belt: a short, dull impact, followed after 46 ms by a weaker one as the deck springs back.
//! - A pedal stroke: one soft pulse without an attack, at the resonance of the actuators.
//!
//! They are felt in both hands, 6 dB more strongly on the side of the foot.
//!
//! The title's own sounds of a footfall on the belt last for 250 to 360 ms each and have the same level in both hands:
//! a nearly continuous noise while the player runs. They are muted while footfalls are generated here. The title
//! provides nothing perceptible for the bike.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};

use super::grain::{Grains, Shape, Shape::*};
use super::heard::What;
use super::rain::{RATE, mix};
use super::{LOUDER, RING};

/// Machine of a contact.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum On {
    Belt,
    Pedals,
}

/// A footfall on the belt of a treadmill, or a stroke of a pedal.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Contact {
    pub on: On,
    pub right: bool,
    /// Strength, 0 to 1.
    pub hard: f32,
    /// Time until the contact (s).
    pub after: f32,
}

/// The title's sounds of a footfall on a treadmill: a piece, and waveforms of a bank that start together with it. They
/// reach the controller on no other known occasion.
const TREADMILL: What = What::Piece(0x1CE9_C3CA);
const WITH_IT: What = What::Bank(1);
/// Maximum time since the last sound of a treadmill, and since the last footfall generated here, for the player to
/// count as being on a treadmill (frames).
const HEARD_FOR: u64 = 2 * RATE as u64;
const MADE_FOR: u64 = 3 * RATE as u64 / 2;

/// Queue from the script to the audio thread, as for the steps (feet.rs): each entry is packed into one number, 0 is
/// empty.
static QUEUE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static PUT: AtomicUsize = AtomicUsize::new(0);
/// Whether these haptics are enabled; and the time of the title's last sound of a treadmill and of the last footfall
/// generated here, in frames of the ring plus 1 (0: never).
static ON: AtomicBool = AtomicBool::new(false);
static HEARD: AtomicU64 = AtomicU64::new(0);
static MADE: AtomicU64 = AtomicU64::new(0);

fn within(time: &AtomicU64, frames: u64) -> bool {
    time.load(Relaxed).checked_sub(1).is_some_and(|at| RING.got().saturating_sub(at) < frames)
}

/// From the script. Dropped if the queue is full.
pub(crate) fn contact(contact: Contact) {
    let after = (contact.after.clamp(0.0, 0.1) * RATE) as u64;
    let is = u64::from(contact.hard.clamp(0.0, 1.0).to_bits()) << 32 | after << 8 | u64::from(contact.on == On::Pedals) << 2 | u64::from(contact.right) << 1 | 1;
    let at = PUT.load(Relaxed);
    if QUEUE[at % QUEUE.len()].compare_exchange(0, is, Release, Relaxed).is_ok() {
        PUT.store(at.wrapping_add(1), Relaxed);
    }
    if contact.on == On::Belt {
        MADE.store(RING.got() + 1, Relaxed);
    }
}

fn read(is: u64) -> Contact {
    Contact { on: if is & 4 != 0 { On::Pedals } else { On::Belt }, right: is & 2 != 0, hard: f32::from_bits((is >> 32) as u32), after: (is >> 8 & 0xFFFF) as f32 / RATE }
}

/// Whether the title has just played its sound of a footfall on a treadmill.
pub(crate) fn heard() -> bool {
    within(&HEARD, HEARD_FOR)
}

/// Called by the title's mixer once for each of its haptic sounds, when it begins (level.rs). True: a footfall from
/// here replaces the sound, which is then muted for its entire duration.
pub(super) fn instead(what: What) -> bool {
    if what == TREADMILL {
        HEARD.store(RING.got() + 1, Relaxed);
    }
    (what == TREADMILL || what == WITH_IT && heard()) && ON.load(Relaxed) && within(&MADE, MADE_FOR)
}

/// One component: delay (s), frequency (Hz), shape, level as a share of the actuators' range at 100%.
type Part = (f32, f32, Shape, f32);

/// A footfall on the belt: the sole, the weight of the player, and the deck that springs back. Measured level above the
/// perception threshold: 30 dB when walking. The player presses a button in the rhythm of the exercise meanwhile, which
/// covers weaker pulses.
const FOOTFALL: [Part; 3] = [(0.0, 128.0, Round, 0.173), (0.005, 80.0, Round, 0.140), (0.046, 70.0, Round, 0.059)];
/// Level of a footfall when sprinting, relative to walking.
const LEAST: f32 = 1.0;
/// A pedal stroke: 28 dB.
const STROKE: Part = (0.0, 74.0, Swell, 0.110);
/// Panning towards the side of the foot: the other hand is 6 dB weaker.
const SIDE: f32 = 0.62;
/// Random variation of frequency and level.
const UNLIKE: f32 = 0.04;
const STRONGER: f32 = 0.06;

/// Generator on the audio thread.
pub(super) struct Cardio {
    grains: Grains,
    next: usize,
    /// For the log: number of footfalls and of strokes, and the highest level.
    told: [u32; 2],
    top: f32,
}

impl Cardio {
    pub(super) fn new(seed: u64) -> Self {
        let mut cardio = Self { grains: Grains::new(seed), next: 0, told: [0; 2], top: 0.0 };
        // Discards contacts that were queued while no output was active.
        while cardio.next().is_some() {}
        cardio
    }

    /// Takes the next entry from the queue, as in feet.rs.
    fn next(&mut self) -> Option<Contact> {
        let (at, is) = (0..QUEUE.len()).find_map(|i| {
            let at = (self.next + i) % QUEUE.len();
            let is = if QUEUE[at].load(Relaxed) != 0 { QUEUE[at].swap(0, Acquire) } else { 0 };
            (is != 0).then_some((at, is))
        })?;
        self.next = (at + 1) % QUEUE.len();
        Some(read(is))
    }

    /// Before each block: starts the contacts queued since the last call. `share`: configured strength; 0: disabled.
    pub(super) fn turn(&mut self, share: f32) {
        ON.store(share > 0.0, Relaxed);
        while let Some(contact) = self.next() {
            if share > 0.0 {
                self.begin(&contact, share);
            }
        }
    }

    fn begin(&mut self, contact: &Contact, share: f32) {
        let side = if contact.right { SIDE } else { -SIDE };
        let (hz, level) = (self.grains.unlike(UNLIKE), share * self.grains.unlike(STRONGER));
        let part = |(late, of, shape, strong): Part, level: f32| (contact.after + late, of * hz, shape, strong * level);
        self.told[contact.on as usize] += 1;
        if contact.on == On::Pedals {
            let (at, hz, shape, strong) = part(STROKE, level);
            self.top = self.top.max(strong);
            self.grains.hit(at, hz, shape, strong, side);
            return;
        }
        let hard = if contact.hard.is_finite() { contact.hard.clamp(0.0, 1.0) } else { 1.0 };
        let [sole, weight, deck] = FOOTFALL.map(|of| part(of, level * mix([LEAST, 1.0], hard)));
        self.top = self.top.max(sole.3);
        self.grains.strike(sole.0, (sole.1, sole.2, sole.3), (weight.1, weight.2, weight.3), weight.0 - sole.0, side);
        self.grains.hit(deck.0, deck.1, deck.2, deck.3, side);
    }

    /// Adds the output to a part of the block. Returns the level of what is active or about to start (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.grains.add(to, 1.0 / LOUDER);
        self.grains.soon(super::order::AHEAD) / LOUDER
    }

    /// Log line for the period since the last call. None: no contacts.
    pub(super) fn told(&mut self) -> Option<String> {
        let ([steps, strokes], top) = (std::mem::take(&mut self.told), std::mem::take(&mut self.top));
        (steps + strokes > 0).then(|| format!("cardio: {steps} footfalls on a treadmill, {strokes} pedal strokes, up to {top:.2}"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt;
    use super::*;

    const WALK: Contact = Contact { on: On::Belt, right: true, hard: 1.0, after: 0.0 };

    /// Output of contacts with their start times (s), as sent to the actuators.
    fn made(seed: u64, contacts: &[(f32, Contact)], seconds: f32) -> Vec<[f32; 2]> {
        let mut cardio = Cardio { grains: Grains::new(seed), next: 0, told: [0; 2], top: 0.0 };
        let mut all = vec![[0.0; 2]; (seconds * RATE) as usize];
        for (n, block) in all.chunks_mut(480).enumerate() {
            let now = n as f32 * 0.01;
            contacts.iter().filter(|c| (now..now + 0.01).contains(&c.0)).for_each(|c| cardio.begin(&c.1, 1.0));
            cardio.add(block);
            block.iter_mut().for_each(|x| *x = x.map(|x| x * LOUDER));
        }
        assert!(cardio.grains.rests(), "it is over");
        all
    }

    fn hand(of: &[[f32; 2]], hand: usize) -> Vec<f32> {
        of.iter().map(|x| x[hand]).collect()
    }

    /// Footfalls and strokes have the level of repeated events, 21 to 26 dB, and are stronger on the side of the foot.
    #[test]
    fn levels_are_those_of_repeated_events() {
        for seed in 1..40 {
            for (contact, range) in [(WALK, 29.0..31.5), (Contact { hard: 0.0, ..WALK }, 29.0..31.5), (Contact { on: On::Pedals, ..WALK }, 26.5..29.5)] {
                for right in [true, false] {
                    let of = made(seed, &[(0.0, Contact { right, ..contact })], 0.3);
                    let [left, other] = [0, 1].map(|i| felt::over(&hand(&of, i)));
                    let (own, across) = if right { (other, left) } else { (left, other) };
                    if seed == 1 {
                        println!("{contact:?}: {own:.1} dB, other hand {across:.1} dB");
                    }
                    assert!(range.contains(&own) && (5.0..7.0).contains(&(own - across)), "{contact:?}, {seed}: {own} and {across}");
                }
            }
        }
    }

    /// Footfalls remain separate at the highest cadence: between two of them the level falls by at least 9 dB.
    #[test]
    fn footfalls_remain_separate_while_running() {
        for (apart, hard) in [(0.60, 1.0), (0.37, 0.4), (0.27, 0.0)] {
            let steps: Vec<_> = (0..10).map(|n| (n as f32 * apart, Contact { hard, right: n % 2 == 1, ..WALK })).collect();
            let of = made(3, &steps, 10.0 * apart + 0.3);
            let levels = felt::levels(&hand(&of, 0), 20);
            for n in 2..8 {
                let at = |t: f32| ((n as f32 * apart + t) * 1000.0) as usize;
                let top = levels[at(0.0)..at(0.06)].iter().fold(f32::MIN, |a, x| a.max(*x));
                let gap = levels[at(0.06)..at(apart - 0.01)].iter().fold(f32::MAX, |a, x| a.min(*x));
                assert!(top - gap > 9.0, "{apart} s, no {n}: {top} dB, then {gap}");
            }
        }
    }

    /// Contacts pass the queue unchanged, follow the configured strength, and are discarded if it is 0.
    #[test]
    fn queued_contacts_follow_the_configured_strength() {
        let _alone = super::super::tests::one();
        let mut cardio = Cardio::new(5);
        let all = [Contact { on: On::Belt, right: true, hard: 0.25, after: 0.0125 }, Contact { on: On::Pedals, right: false, hard: 1.0, after: 0.0 }];
        for (share, many) in [(1.0, 4), (0.0, 0)] {
            all.iter().for_each(|c| contact(*c));
            cardio.turn(share);
            assert_eq!(cardio.grains.levels()[1] > 0.0, many > 0, "{share}");
            let mut block = vec![[0.0; 2]; 9600];
            cardio.add(&mut block);
            // The first one is announced 12.5 ms in advance; its sound is stronger on the right.
            assert!(many == 0 || block[..590].iter().all(|x| x[1].abs() <= x[0].abs() + 1e-6));
            assert!(cardio.grains.rests());
        }
        assert!(cardio.told().is_some_and(|line| line.starts_with("cardio: 1 footfalls on a treadmill, 1 pedal strokes, up to 0.")));
        assert_eq!(cardio.told(), None);
    }
}
