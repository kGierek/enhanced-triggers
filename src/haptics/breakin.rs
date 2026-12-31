//! Breaking in: contacts for the pins of a lock, for the lock that opens and for the tool that slips off it, for the
//! keys of a keypad, for the detents of a dial, and for cash that is counted. Each contact is a click or a knock, or a
//! group of them of at most 0.21 s; nothing is continuous. wires.rs renders the wires of an ignition that is bridged.
//!
//! src/breakin.rs detects when the lock of a vehicle, a door or a safe opens and announces it ([`does`]). Sounds that a
//! script plays for a keypad, a lock or an amount of cash are recognized by name in menus.rs, which owns the
//! [`BreakIn`] and calls [`BreakIn::plays`].

use std::sync::atomic::{AtomicU64, Ordering::{Acquire, Relaxed, Release}};

use super::grain::{Grains, Shape::{self, *}};
use super::rain::RATE;
use super::wires::Wires;
use super::{LOUDER, RING};

/// A contact.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Does {
    /// The lock opens: the bolt is released, then strikes its stop.
    Opens,
    /// A pin of the lock is set, and the tool springs back. Each further pin of the same lock has a higher pitch.
    Pin,
    /// The tool slips off the lock, or breaks.
    Slips,
    /// A key of a keypad: pressed, then released.
    Key,
    /// The next detent of a dial.
    Detent,
    /// Notes are counted: four light clicks.
    Notes,
    /// The amount of cash changes.
    Booked,
}
use Does::*;

const ALL: [Does; 7] = [Opens, Pin, Slips, Key, Detent, Notes, Booked];

/// One part of a contact: its delay (s), then frequency (Hz), shape and level of the click and of the pulse that
/// follows it after [`BEHIND`]. Levels are shares of the actuators' full scale at a strength of 100 %.
type Part = (f32, (f32, Shape, f32), (f32, Shape, f32));
/// The parts of each contact, in the order of [`Does`]. Above the perception threshold (felt.rs), in the right hand:
/// 36 dB for a lock that opens, 32 dB for a pin and for a tool that slips, 30 dB for a key and for an amount, 25 dB for
/// a detent and for a note, which are repeated.
const PARTS: [&[Part]; 7] = [
    &[(0.0, (205.0, Crisp, 0.30), (122.0, Crisp, 0.20)), (0.044, (158.0, Crisp, 0.46), (84.0, Round, 0.40))],
    &[(0.0, (200.0, Crisp, 0.42), (112.0, Round, 0.26)), (0.030, (248.0, Crisp, 0.17), (150.0, Crisp, 0.05))],
    &[(0.0, (104.0, Round, 0.34), (68.0, Round, 0.24))],
    &[(0.0, (188.0, Crisp, 0.33), (116.0, Round, 0.18)), (0.058, (236.0, Crisp, 0.20), (150.0, Crisp, 0.06))],
    &[(0.0, (214.0, Crisp, 0.20), (130.0, Crisp, 0.06))],
    &[
        (0.0, (226.0, Crisp, 0.20), (140.0, Crisp, 0.07)),
        (0.068, (240.0, Crisp, 0.19), (146.0, Crisp, 0.07)),
        (0.131, (220.0, Crisp, 0.21), (138.0, Crisp, 0.07)),
        (0.202, (200.0, Crisp, 0.24), (124.0, Crisp, 0.10)),
    ],
    &[(0.0, (192.0, Crisp, 0.33), (112.0, Round, 0.20)), (0.036, (232.0, Crisp, 0.18), (144.0, Crisp, 0.06))],
];
const BEHIND: f32 = 0.003;
/// The tool is in the right hand: the left one gets 6 dB less.
const SIDE: f32 = 0.625;
/// Random variation of pitch, level and delay.
const UNLIKE: [f32; 3] = [0.03, 0.06, 0.08];
/// Pins with less than this between them belong to the same lock (frames); pitch of each further one, relative to the
/// one before, and the number of pins after which it stays the same.
const LOCK: u64 = 192_000;
const HIGHER: f32 = 1.06;
const HIGHEST: u32 = 6;

/// The sound of a lock starts 36 to 67 ms after the script has reported it. The contact is delayed by as much (frames).
const LATER: u64 = 2304;
/// An announcement older than this (frames) is outdated.
const STALE: u64 = 9600;

/// Announced contacts: the ring position at that time, and which one. Written by the script's thread only.
static EVENTS: [[AtomicU64; 2]; 8] = [const { [const { AtomicU64::new(0) }; 2] }; 8];
static COUNT: AtomicU64 = AtomicU64::new(0);

/// Called by the script only.
pub(crate) fn does(what: Does) {
    let n = COUNT.load(Relaxed);
    EVENTS[n as usize % EVENTS.len()].iter().zip([RING.got(), what as u64]).for_each(|(to, x)| to.store(x, Relaxed));
    COUNT.store(n + 1, Release);
}

/// Audio thread only.
pub(super) struct BreakIn {
    grains: Grains,
    strength: f32,
    read: u64,
    wires: Wires,
    /// Ring position of the last pin, from 1 on (0: none), and the number of pins of the same lock before it.
    pin: (u64, u32),
    /// For the log: the number of each contact.
    made: [u32; ALL.len()],
}

impl BreakIn {
    pub(super) fn new(seed: u64) -> Self {
        Self { grains: Grains::new(seed), strength: 0.0, read: COUNT.load(Acquire), wires: Wires::new(), pin: (0, 0), made: [0; ALL.len()] }
    }

    /// Called before each block of `frames` frames, which contains the title's mix from ring position `from` on.
    /// `strength`: 0 if disabled.
    pub(super) fn hears(&mut self, from: u64, frames: usize, strength: f32) {
        self.strength = strength;
        self.wires.hears(from, frames, strength);
        let count = COUNT.load(Acquire);
        if !(strength > 0.0) {
            self.read = count;
            return;
        }
        for n in self.read.max(count.saturating_sub(EVENTS.len() as u64))..count {
            let [at, what] = EVENTS[n as usize % EVENTS.len()].each_ref().map(|e| e.load(Relaxed));
            if at + STALE > from && let Some(&what) = ALL.get(what as usize) {
                self.plays(what, at + LATER, from);
            }
        }
        self.read = count;
    }

    /// Generates a contact at ring position `at`; the next block starts at `from`.
    pub(super) fn plays(&mut self, what: Does, at: u64, from: u64) {
        if !(self.strength > 0.0) {
            return;
        }
        let mut pitch = 1.0;
        if what == Pin {
            let same = self.pin.0 != 0 && at + 1 < self.pin.0 + LOCK;
            self.pin = (at + 1, if same { self.pin.1 + 1 } else { 0 });
            pitch = HIGHER.powi(self.pin.1.min(HIGHEST) as i32);
        }
        self.made[what as usize] += 1;
        let g = &mut self.grains;
        let after = at.saturating_sub(from) as f32 / RATE;
        let (pitch, level) = (pitch * g.unlike(UNLIKE[0]), self.strength * g.unlike(UNLIKE[1]));
        for (delay, crack, weight) in PARTS[what as usize] {
            let of = |(hz, shape, loud): (f32, Shape, f32)| (hz * pitch, shape, loud * level);
            let delay = delay * g.unlike(UNLIKE[2]);
            // Cash is not held by a tool: its clicks alternate between the hands.
            let side = match what { Notes => SIDE * (2.0 * g.dice.roll() - 1.0), Booked => 0.0, _ => SIDE };
            g.strike(after + delay, of(*crack), of(*weight), BEHIND, side);
        }
    }

    /// Adds the contacts to a block; returns their level in the near future (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.grains.add(to, 1.0 / LOUDER);
        (self.grains.soon(super::order::AHEAD) / LOUDER).max(self.wires.add(to))
    }

    /// For the log: counts since the last call. None: nothing happened.
    pub(super) fn told(&mut self) -> Option<String> {
        let made = std::mem::take(&mut self.made);
        let mut all: Vec<String> = made.iter().zip(ALL).filter(|(n, _)| **n > 0).map(|(n, what)| format!("{n}x {what:?}")).collect();
        if let Some((long, top)) = self.wires.told() {
            all.push(format!("wires for {long:.1} s, up to {top:.2}"));
        }
        (!all.is_empty()).then(|| format!("breaking in: {}", all.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{FRAME, felt, tests::one};
    use super::*;

    /// Frames of the title's mixer with the output two frames behind it. Returns the signal of both hands at 100 %.
    fn plays(n: u64, announced: &[(u64, Does)]) -> [Vec<f32>; 2] {
        let mut breakin = BreakIn::new(5);
        breakin.hears(RING.got(), FRAME, 1.0);
        let (start, mut out) = (RING.got(), [vec![], vec![]]);
        for i in 0..n {
            announced.iter().filter(|a| a.0 * 48 / FRAME as u64 == i).for_each(|a| does(a.1));
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            if i >= 2 {
                breakin.hears(start + (i - 2) * FRAME as u64, FRAME, 1.0);
                let mut block = [[0.0; 2]; FRAME];
                breakin.add(&mut block);
                out.iter_mut().enumerate().for_each(|(hand, out)| out.extend(block.iter().map(|x| x[hand] * LOUDER)));
            }
        }
        out
    }

    /// Start of each group of clicks that are less than `gap` apart (ms), its length (ms) and its level above the
    /// threshold (dB).
    fn contacts(of: &[f32], gap: usize) -> Vec<(f32, f32, f32)> {
        let on: Vec<usize> = (0..of.len()).filter(|&i| of[i].abs() > 0.004).collect();
        let mut all: Vec<[usize; 2]> = vec![];
        for i in on {
            match all.last_mut() {
                Some(last) if i - last[1] < gap * 48 => last[1] = i,
                _ => all.push([i, i]),
            }
        }
        all.iter().map(|&[a, b]| (a as f32 / 48.0, (b - a) as f32 / 48.0, felt::over(&of[a.saturating_sub(48)..(b + 2400).min(of.len())]))).collect()
    }

    #[test]
    fn contacts_have_the_intended_levels_in_both_hands() {
        let _one = one();
        let wants = [(Opens, 33.0..37.0), (Pin, 30.5..33.5), (Slips, 28.5..32.5), (Key, 28.5..31.5), (Detent, 23.0..26.5), (Notes, 23.5..28.0), (Booked, 28.5..32.0)];
        for (what, db) in wants {
            let [left, right] = plays(120, &[(50, what)]);
            let is = [&left, &right].map(|hand| contacts(hand, 100));
            println!("{what:?}: left {:.1?}, right {:.1?}", is[0], is[1]);
            assert!(is.iter().all(|c| c.len() == 1), "{what:?}: {is:?}");
            // The contact coincides with the sound; what is announced once is felt once.
            assert!((is[1][0].0 - 98.0).abs() < 8.0, "{what:?}: {is:?}");
            let top = is[0][0].2.max(is[1][0].2);
            assert!(db.contains(&top) && is[0][0].2.min(is[1][0].2) > top - 8.5, "{what:?}: {is:?}");
        }
    }

    #[test]
    fn each_further_pin_is_higher_until_the_next_lock() {
        let _one = one();
        let mut breakin = BreakIn::new(5);
        breakin.hears(RING.got(), FRAME, 1.0);
        let mut pitch = |at: f32| { breakin.plays(Pin, (at * RATE) as u64, 0); breakin.pin.1 };
        assert_eq!([1.0, 1.8, 2.9, 4.0].map(&mut pitch), [0, 1, 2, 3]);
        assert_eq!([12.0, 12.7].map(&mut pitch), [0, 1], "another lock");
    }

    #[test]
    fn nothing_is_rendered_while_it_is_disabled() {
        let _one = one();
        let mut off = BreakIn::new(1);
        off.hears(RING.got(), FRAME, 0.0);
        off.plays(Opens, RING.got(), RING.got());
        assert!(off.grains.rests() && off.told().is_none());
    }
}
