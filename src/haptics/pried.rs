//! The lock of a vehicle that is forced with a tool. The tool is set, the metal cracks under the load, the lock gives way, and
//! the latch jumps. Each of these is one dry contact, and nothing is generated between them.
//!
//! The title gives the controller a copy of every sound of the tool and pulses of its own, about 15 within 3 s: scratches,
//! creaks and rattling metal, which blur into a rumble. They are muted ([`instead`]).
//!
//! The sounds of the tool are in a bank of their own ([`TOOL`]). ahead.rs analyses them, and things.rs finds the impacts in them.
//! What an impact is follows from its loudness and from its place in the course ([`Pried::impact`]).

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::ahead;
use super::grain::{Grains, Shape::Crisp};
use super::heard::What;
use super::items::listens;
use super::rain::RATE;
use super::push::{Push, Pushes};
use super::things::{Sort, Thing, Things};
use super::{RING, measure, scenes};

/// The bank of the tool at the lock, and that of the tool as it is taken out and put away.
const TOOL: u32 = 796;
const TAKEN: u32 = 725;
/// What the title plays on the controller together with the tool, for [`WITH`] frames after each of its sounds: a pulse of its
/// own; rattling metal; the latch and the body of the vehicle.
const BESIDE: [What; 3] = [What::Piece(0x13BB_2756), What::Bank(704), What::Bank(40)];
const WITH: u64 = 57_600;

/// Time of the last sound of the tool (frames of the ring); 0: none.
static HEARD: AtomicU64 = AtomicU64::new(0);

/// For ahead.rs: the sounds that are analysed.
pub(super) fn sort(what: What) -> Option<Sort> {
    (what == What::Bank(TOOL)).then_some(Sort::Thing)
}

/// Whether contacts from here replace the title's own copy of this sound on the controller (level.rs).
pub(super) fn instead(what: What) -> bool {
    let heard = HEARD.load(Relaxed);
    listens() && (matches!(what, What::Bank(TOOL | TAKEN)) || heard != 0 && BESIDE.contains(&what) && RING.got() < heard + WITH)
}

// Loudness of an impact, as mixed (peak).
/// Minimum for things.rs, in general and later in a sound than a second.
const FOUND: [f32; 2] = [0.03, 0.05];
/// Metal that cracks under the load; scratches of the tool are quieter. The lock that gives way. The latch.
const CRACKS: f32 = 0.05;
const GIVES: f32 = 0.33;
const JUMPS: f32 = 0.12;

// Times in frames of the ring.
/// After a pause of this length, the next sound belongs to another lock.
const PAUSE: u64 = 144_000;
/// Minimum time between two contacts: a crack consists of several sounds. The latch follows the lock within this range.
const APART: u64 = 4800;
const LATCH: std::ops::Range<u64> = 6000..28_800;

/// A contact: frequency (Hz) and level of a click and of the lower one behind it ([`BEHIND`] seconds later).
type Contact = [(f32, f32); 2];
const BEHIND: f32 = 0.003;
// Levels are shares of the actuators' full scale at 100 %. In the stronger hand they are above the perception threshold by 28 dB
// for the tool that is set, 26 to 32 dB for a crack, 28 dB for the latch, and 45 dB for the lock (felt.rs).
/// The tool that is set, in the hand that holds it.
const SET: Contact = [(214.0, 0.30), (134.0, 0.10)];
/// A crack: the contact, and a push towards the player, as the tool yields a little. Level and pitch of the first ones relative to
/// the last ones: the load rises.
const CRACK: Contact = [(200.0, 0.25), (126.0, 0.10)];
const YIELDS: f32 = 0.14;
const RISES: [(f32, f32); 3] = [(0.70, 0.88), (0.84, 0.94), (1.0, 1.0)];
/// The lock gives way: a push towards the player with the whole range of the actuators, and the metal that breaks: delay (s),
/// frequency (Hz) and level of three clicks.
const JOLT: f32 = 0.74;
const BREAKS: [(f32, f32, f32); 3] = [(-0.001, 186.0, 0.36), (0.009, 232.0, 0.32), (0.021, 262.0, 0.22)];
/// The latch jumps open.
const JUMP: Contact = [(206.0, 0.29), (128.0, 0.12)];
/// Side of the tool's contacts (the left hand gets 6 dB less), and the level of a push in the left hand relative to the right one.
const SIDE: f32 = 0.625;
const LEFT: f32 = 0.5;
/// Random variation of pitch and level.
const UNLIKE: [f32; 2] = [0.03, 0.06];

/// What an impact is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Is {
    Set,
    Crack,
    Gives,
    Jumps,
}

/// Generates the contacts. Used on the sound thread.
pub(super) struct Pried {
    things: Things,
    sounds: ahead::Reader,
    grains: Grains,
    pushes: Pushes,
    on: bool,
    /// The last sound and the last contact (frames of the ring); 0: none.
    latest: u64,
    last: u64,
    /// Number of cracks; when the lock gave way (0: not yet), and whether the latch has jumped.
    cracks: usize,
    gave: u64,
    jumped: bool,
    /// For the log: the number of each kind.
    made: [u32; 4],
}

impl Pried {
    pub(super) fn new(seed: u64) -> Self {
        Self { things: Things::of(sort, FOUND), sounds: ahead::Reader::new(), grains: Grains::new(seed), pushes: Pushes::new(), on: false, latest: 0, last: 0, cracks: 0, gave: 0, jumped: false, made: [0; 4] }
    }

    /// Called before each block, after items.rs, whose first sample is frame `from` of the title's mixer and which has `frames`
    /// frames. `strong`: the configured strength; 0 if the option is off, in a cutscene and in a vehicle.
    pub(super) fn hears(&mut self, from: u64, frames: usize, strong: f32) {
        let on = strong > 0.0;
        if std::mem::replace(&mut self.on, on) != on || !on {
            if on || self.latest != 0 {
                self.things.forget();
                (self.sounds, self.latest) = (ahead::Reader::new(), 0);
            }
            if !on {
                return;
            }
        }
        while let Some(told) = self.sounds.next() {
            if sort(told.what).is_some() && ahead::is_players(told.id, told.run) {
                HEARD.store(told.at.max(1), Relaxed);
            }
        }
        let sooner = scenes::sooner();
        self.things.looks();
        while let Some(t) = self.things.next(from + frames as u64 + sooner) {
            let is = self.impact(&t);
            if let Some(is) = is {
                self.does(is, t.at.saturating_sub(from + sooner) as f32 / RATE, strong);
            }
            if measure::ON {
                tracing::info!("pried: {is:?}: no {}, {:.3} at {:.0} Hz{}", t.wave, t.loud[0].max(t.loud[1]), t.hz, if t.players { "" } else { ", not the player's" });
            }
        }
    }

    /// Determines what an impact is. None: it has no contact.
    fn impact(&mut self, t: &Thing) -> Option<Is> {
        if !t.players {
            return None;
        }
        let loud = t.loud[0].max(t.loud[1]);
        let first = self.latest == 0 || t.at > self.latest + PAUSE;
        self.latest = t.at;
        let is = if first {
            (self.cracks, self.gave, self.jumped) = (0, 0, false);
            Is::Set
        } else if self.gave != 0 {
            if self.jumped || loud < JUMPS || !LATCH.contains(&t.at.saturating_sub(self.gave)) {
                return None;
            }
            self.jumped = true;
            Is::Jumps
        } else if loud >= GIVES {
            self.gave = t.at;
            Is::Gives
        } else if loud >= CRACKS && t.at >= self.last + APART {
            self.cracks += 1;
            Is::Crack
        } else {
            return None;
        };
        self.last = t.at;
        Some(is)
    }

    /// Schedules a contact in `after` seconds.
    fn does(&mut self, is: Is, after: f32, strong: f32) {
        self.made[is as usize] += 1;
        let (hz, by) = (self.grains.unlike(UNLIKE[0]), strong * self.grains.unlike(UNLIKE[1]));
        let grains = &mut self.grains;
        let mut contact = |[click, low]: Contact, hz: f32, by: f32, side: f32| {
            grains.strike(after, (click.0 * hz, Crisp, click.1 * by), (low.0 * hz, Crisp, low.1 * by), BEHIND, side);
        };
        let push = match is {
            Is::Set => return contact(SET, hz, by, SIDE),
            Is::Jumps => return contact(JUMP, hz, by, 0.0),
            Is::Crack => {
                let (level, high) = RISES[(self.cracks.max(1) - 1).min(RISES.len() - 1)];
                contact(CRACK, high * hz, level * by, SIDE);
                [LEFT * YIELDS * level * by, YIELDS * level * by]
            }
            Is::Gives => [(JOLT * by).min(1.0); 2],
        };
        let peak = after.max(Push::Sharp.lead() as f32 / RATE);
        self.pushes.put(Push::Sharp, (peak * RATE) as i32, push);
        if is == Is::Gives {
            for (later, high, level) in BREAKS {
                self.grains.click(peak + later, high * hz, level * by, 0.0, true);
            }
        }
    }

    /// Adds the contacts to a part of the block. Returns the highest level that is due soon (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        super::canopy::blend(&mut self.pushes, &mut self.grains, to)
    }

    /// Statistics since the last call. None: nothing was generated.
    pub(super) fn told(&mut self) -> Option<String> {
        let [set, cracks, gives, jumps] = std::mem::take(&mut self.made);
        (set + cracks + gives + jumps > 0).then(|| format!("a lock under a tool: set {set}x, {cracks} cracks, gave way {gives}x, the latch {jumps}x"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::tests::{Player, title};
    use super::super::felt::best;
    use super::super::push::tests::{played, side, ways};
    use super::super::things::tests::{THINGS, sound};
    use super::super::{FRAME, LOUDER, items, latency};
    use super::*;

    /// Plays impacts of the tool: time (s) and loudness. Returns the signal at the actuators, and the number of each kind.
    fn plays(impacts: &[(f32, f32)], pad: bool, seconds: f32) -> (Vec<[f32; 2]>, [u32; 4]) {
        let _title = title();
        latency::reset(60.0);
        HEARD.store(0, Relaxed);
        let (mut items, mut pried) = (items::Items::new(3), Pried::new(5));
        for _ in 0..40 {
            ahead::frame([0, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
        }
        let wave = || sound(0.2, |t, d| THINGS[6].1(t, d));
        let mut sounds: Vec<_> = impacts.iter().enumerate().map(|(i, (at, loud))| (*at, Player::one(20 + i as u16, What::Bank(TOOL), wave()), *loud)).collect();
        let (from, mut fed, mut all) = (RING.got(), RING.got(), Vec::new());
        while RING.got() < from + (seconds * RATE) as u64 {
            let t = (RING.got() - from) as f32 / RATE;
            for (i, (begins, player, loud)) in sounds.iter_mut().enumerate() {
                if t >= *begins && player.frame([*loud, 0.7 * *loud]) && pad {
                    ahead::on_pad(20 + i as u16);
                }
            }
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            while fed + 480 + 432 <= RING.got() {
                let mut block = [[0.0; 2]; 480];
                items.hears(fed, 480, 1.0);
                pried.hears(fed, 480, 1.0);
                if t > 0.5 {
                    // The title's own copies are muted as long as the tool is in use.
                    assert!(instead(What::Bank(TOOL)) && (!pad || t > impacts[impacts.len() - 1].0 + 1.0 || BESIDE.iter().all(|w| instead(*w))));
                }
                pried.add(&mut block);
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
                fed += 480;
            }
        }
        let quiet = RING.got() > HEARD.load(Relaxed) + WITH;
        assert_eq!(BESIDE.iter().any(|w| instead(*w)), pad && !quiet);
        items.hears(fed, 480, 0.0);
        pried.hears(fed, 480, 0.0);
        ahead::frame([0, 0, 0], true);
        assert!(!instead(What::Bank(TOOL)) && all.iter().flatten().all(|x| x.abs() < 1.0));
        (all, pried.made)
    }

    fn of(all: &[[f32; 2]], from: f32, to: f32) -> &[[f32; 2]] {
        &all[(from * RATE) as usize..(to * RATE) as usize]
    }

    /// A boot and a door that are forced, with the sounds as they are in the title: the tool is set, scratches, cracks, the lock
    /// gives way, and the latch.
    #[test]
    fn a_lock_cracks_and_gives_way() {
        let boot = [(0.2, 0.040), (0.31, 0.028), (0.50, 0.03), (0.57, 0.03), (0.97, 0.036), (1.13, 0.07), (1.71, 0.046), (2.08, 0.035), (2.12, 0.095), (2.17, 0.113), (2.24, 0.146), (2.39, 0.03), (2.63, 0.44), (2.66, 0.2), (2.73, 0.174), (2.82, 0.227), (3.06, 0.096)];
        let door = [(0.2, 0.049), (0.29, 0.042), (0.50, 0.042), (0.69, 0.045), (0.86, 0.036), (1.13, 0.046), (2.15, 0.107), (2.70, 0.042), (2.93, 0.060), (3.06, 0.055), (3.16, 0.090), (3.57, 0.48), (3.61, 0.51), (3.78, 0.246), (3.86, 0.17), (3.99, 0.09)];
        for (name, sounds, gives, cracks) in [("boot", &boot[..], 2.63, 3..=4), ("door", &door[..], 3.57, 4..=5)] {
            let (all, made) = plays(sounds, true, 4.6);
            let level = |from: f32, to: f32| best(of(&all, from, to));
            let shell = |from: f32, to: f32| ways(&played(&side(of(&all, from, to), 1)));
            println!("{name}: {made:?}; set {:.1} dB, cracks {:.1} to {:.1} dB, {:.1?} m/s²; gives way {:.1} dB, {:.1?} m/s²; latch {:.1} dB", level(0.1, 0.4), level(0.9, 1.5), level(gives - 0.7, gives - 0.08), shell(gives - 0.7, gives - 0.08), level(gives - 0.08, gives + 0.08), shell(gives - 0.08, gives + 0.08), level(gives + 0.12, gives + 0.4));
            assert!(made[0] == 1 && cracks.contains(&made[1]) && made[2..] == [1, 1], "{made:?}");
            // Nothing between them, and nothing after the latch.
            assert!(of(&all, gives + 0.09, gives + 0.11).iter().chain(of(&all, gives + 0.32, 4.5)).all(|x| *x == [0.0; 2]));
            assert!((26.0..30.0).contains(&level(0.1, 0.4)) && (25.0..32.0).contains(&level(gives - 0.7, gives - 0.08)) && (26.0..31.0).contains(&level(gives + 0.12, gives + 0.4)));
            assert!((42.0..47.0).contains(&level(gives - 0.08, gives + 0.08)));
            let [back, forth] = shell(gives - 0.08, gives + 0.08);
            assert!(back > 5.5 && back > 1.8 * forth, "{back} {forth}");
        }
    }

    #[test]
    fn sounds_of_others_have_no_effect() {
        let (all, made) = plays(&[(0.2, 0.05), (0.6, 0.1), (1.0, 0.5)], false, 1.4);
        assert!(made == [0; 4] && all.iter().all(|x| *x == [0.0; 2]));
    }
}
