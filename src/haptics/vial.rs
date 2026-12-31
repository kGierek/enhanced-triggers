//! Taking cocaine: powder falls from a vial onto the back of the hand three times. Each time is one soft contact, followed by a few
//! fine grains.
//!
//! First the vial is tipped over, then it is shaken twice. The title gives the controller a sound for each shake, but only 14 to 15 dB
//! above the perception threshold (felt.rs), no more than a slow footstep. The contact generated here replaces it ([`instead`]) and
//! starts where that sound is at its loudest. There is no sound for tipping the vial over: src/vial.rs determines when that happens and
//! announces it ([`tips`]).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use super::grain::{Grains, Shape::*};
use super::heard::{Begun, Reader, What};
use super::rain::RATE;
use super::{LOUDER, RING};

/// The sounds of a vial that is shaken: the title uses this bank only while cocaine is taken, twice each time and 0.26 s apart.
const SHAKES: What = What::Bank(1643);

// Levels are shares of the actuators' full scale at 100 %. In the left hand the contact is 32 dB above the threshold (felt.rs) and the
// grains 26 to 30 dB.
/// The contact: frequency (Hz) and level of a soft touch and of the lower pulse behind it, and the delay of that pulse (s).
const TOUCH: [(f32, f32); 2] = [(118.0, 0.28), (72.0, 0.14)];
const BEHIND: f32 = 0.0035;
/// The grains of the powder: time after the contact (s), frequency (Hz) and level.
const GRAINS: [(f32, f32, f32); 3] = [(0.022, 216.0, 0.30), (0.036, 242.0, 0.28), (0.052, 200.0, 0.21)];
/// The powder falls on the left hand. The right one, which holds the vial, gets 6 dB less.
const SIDE: f32 = -0.62;
/// Random variation of pitch, level and time.
const UNLIKE: [f32; 3] = [0.06, 0.10, 0.10];
/// Shortest time between two contacts (frames).
const APART: u64 = 5760;
/// A sound starts a contact after this time (frames) even if it has not reached its loudest point, unless it is below this level.
const LATEST: u64 = 1440;
const LEAST: f32 = 0.002;
/// An announcement older than this (frames) is outdated.
const STALE: u64 = 4800;

/// Mixer time (`Ring::got`) at which the vial is tipped over, plus 1. 0: not announced.
static TIPS: AtomicU64 = AtomicU64::new(0);
/// Mixer time at which the last sound of a shake began, plus 1. 0: none so far.
static SHAKEN: AtomicU64 = AtomicU64::new(0);
/// The effect is enabled.
static ON: AtomicBool = AtomicBool::new(false);

/// Called by the script: the vial is tipped over in `after` seconds.
pub(crate) fn tips(after: f32) {
    TIPS.store(RING.got() + 1 + (after.max(0.0) * RATE) as u64, Relaxed);
}

/// Seconds since the last sound of a shake began; None: there was none.
pub(crate) fn shaken() -> Option<f32> {
    SHAKEN.load(Relaxed).checked_sub(1).map(|at| RING.got().saturating_sub(at) as f32 / RATE)
}

/// Whether a contact from here replaces this sound of the title's (level.rs).
pub(super) fn instead(what: What) -> bool {
    what == SHAKES && ON.load(Relaxed)
}

/// Audio thread only.
pub(super) struct Vial {
    grains: Grains,
    heard: Reader,
    /// Sounds of a shake that have not reached their loudest point.
    waiting: [Option<Begun>; 4],
    /// Mixer time of the last contact (0: none), and the number of contacts for the log.
    last: u64,
    contacts: u32,
}

impl Vial {
    pub(super) fn new(seed: u64) -> Self {
        Self { grains: Grains::new(seed), heard: Reader::new(), waiting: [None; 4], last: 0, contacts: 0 }
    }

    /// Called before each block of `frames` frames, which contains the title's mix from `from` on. `strength`: 0 if disabled.
    pub(super) fn hears(&mut self, from: u64, frames: usize, strength: f32) {
        let until = from + frames as u64;
        ON.store(strength > 0.0, Relaxed);
        for sound in self.heard.by_ref().filter(|sound| sound.what == SHAKES) {
            SHAKEN.store(sound.at + 1, Relaxed);
            // The vial is tipped over before the first shake or not at all.
            TIPS.store(0, Relaxed);
            if let Some(free) = self.waiting.iter_mut().find(|w| w.is_none()) {
                *free = Some(sound);
            }
        }
        if let Some(at) = TIPS.load(Relaxed).checked_sub(1).filter(|at| *at < until) {
            TIPS.store(0, Relaxed);
            self.contact(at, from, strength);
        }
        for i in 0..self.waiting.len() {
            let Some(sound) = self.waiting[i] else { continue };
            let at = sound.struck().unwrap_or(sound.at + LATEST);
            if at < until {
                self.waiting[i] = None;
                if sound.loud().into_iter().any(|loud| loud >= LEAST) {
                    self.contact(at, from, strength);
                }
            }
        }
    }

    /// Powder falls on the hand at `at`.
    fn contact(&mut self, at: u64, from: u64, strength: f32) {
        if strength <= 0.0 || from > at + STALE || self.last != 0 && at < self.last + APART {
            return;
        }
        (self.last, self.contacts) = (at.max(1), self.contacts + 1);
        let (g, after) = (&mut self.grains, at.saturating_sub(from) as f32 / RATE);
        let (pitch, level) = (g.unlike(UNLIKE[0]), strength * g.unlike(UNLIKE[1]));
        let [touch, pulse] = TOUCH.map(|(hz, loud)| (hz * pitch, Round, loud * level));
        g.strike(after, touch, pulse, BEHIND, SIDE);
        for (then, hz, loud) in GRAINS {
            let (then, hz, loud) = (then * g.unlike(UNLIKE[2]), hz * g.unlike(UNLIKE[0]), loud * level * g.unlike(UNLIKE[1]));
            g.hit(after + then, hz, Crisp, loud, SIDE);
        }
    }

    /// Adds the contacts to a piece of the block and returns their level in the near future (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.grains.add(to, 1.0 / LOUDER);
        self.grains.soon(super::order::AHEAD) / LOUDER
    }

    /// For the log: the contacts since the last call. None: none.
    pub(super) fn told(&mut self) -> Option<String> {
        let contacts = std::mem::take(&mut self.contacts);
        (contacts > 0).then(|| format!("vial: {contacts} contacts"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::kinds::Kind::Other;
    use super::super::{FRAME, felt, heard, level, tests::one};
    use super::*;

    /// Source numbers that no other test uses.
    const ID: u16 = 3450;
    /// Delay of the output after the mixer in these tests (s).
    const LAG: f32 = 2.0 * FRAME as f32 / RATE;

    /// The output while the vial is tipped over at `tipped` (s), announced 40 ms before, and sounds of shakes begin at `shakes` (s).
    /// `sound`: level per frame of the mixer. The first frame of the title's sound is almost silent. The caller holds the lock
    /// of the haptics' tests.
    fn output(tipped: Option<f32>, shakes: &[f32], sound: &[f32], strength: f32) -> Vec<[f32; 2]> {
        (0..8).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
        let (mut vial, mut tipped, mut all) = (Vial::new(77), tipped, vec![]);
        [&TIPS, &SHAKEN].iter().for_each(|x| x.store(0, Relaxed));
        for n in 0..300usize {
            let now = (n * FRAME) as f32 / RATE;
            if let Some(at) = tipped.take_if(|at| now >= *at - 0.040) {
                tips(at - now);
            }
            for (id, &from) in (ID..).zip(shakes) {
                let Some(&loud) = n.checked_sub((from * RATE) as usize / FRAME).and_then(|i| sound.get(i)) else { continue };
                // A wave of the bank reaches 0.8 of the full scale; the title plays it at this gain.
                let (gain, at) = (0.011 / 0.8, RING.got());
                heard::plays(id, SHAKES, 7, [loud; 2], at, || (level::begins(id, SHAKES, Other, loud, 8000.0), 8000.0));
                if level::step(id, true, &[loud / gain; FRAME], loud / gain, [gain; 2], &mut [0.0; FRAME]).unwrap().strikes {
                    heard::strikes(id, at);
                }
            }
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            let mut block = [[0.0; 2]; FRAME];
            vial.hears(RING.got() - 3 * FRAME as u64, FRAME, strength);
            block.chunks_mut(128).for_each(|piece| _ = vial.add(piece));
            all.extend(block.map(|x| x.map(|x| x * LOUDER)));
        }
        all
    }

    const SHAKE: [f32; 6] = [0.0004, 0.011, 0.006, 0.004, 0.002, 0.001];

    fn hand(of: &[[f32; 2]], i: usize) -> Vec<f32> {
        of.iter().map(|x| x[i]).collect()
    }

    /// Start of each contact (s): output after at least 80 ms of silence.
    fn starts(of: &[[f32; 2]]) -> Vec<f32> {
        let (mut all, mut last) = (vec![], None::<usize>);
        for i in (0..of.len()).filter(|&i| of[i][0].abs() > 0.004) {
            if last.is_none_or(|last| i - last > 3840) {
                all.push(i as f32 / RATE - LAG);
            }
            last = Some(i);
        }
        all
    }

    fn part(of: &[[f32; 2]], from: f32, to: f32) -> &[[f32; 2]] {
        &of[((from + LAG) * RATE) as usize..((to + LAG) * RATE) as usize]
    }

    /// One contact as the vial is tipped over and one at the loudest point of each sound, felt in both hands and followed by grains.
    #[test]
    fn powder_falls_three_times() {
        let _one = one();
        let of = output(Some(0.300), &[0.610, 0.870], &SHAKE, 1.0);
        let at = starts(&of);
        assert!(at.len() == 3 && (at[0] - 0.300).abs() < 0.002, "{at:.3?}");
        // The second frame of the sound, to which its start is rounded.
        assert!((0.608..0.620).contains(&at[1]) && (0.868..0.880).contains(&at[2]), "{at:.3?}");
        for at in at {
            let [left, right] = [0, 1].map(|i| hand(part(&of, at - 0.002, at + 0.110), i));
            let [strong, weak] = [&left, &right].map(|of| felt::over(of));
            let by_ms = felt::levels(&left, 3);
            let top = |from: usize, to: usize| by_ms[from + 2..to + 2].iter().copied().fold(f32::MIN, f32::max);
            // Separate peaks: at least 22 dB, and 3 dB above the lowest level before and after them.
            let (mut peaks, mut low, mut high) = (0, f32::INFINITY, None::<f32>);
            for &x in &by_ms[..100] {
                match high {
                    None if x >= 22.0 && x > low + 3.0 => high = Some(x),
                    None => low = low.min(x),
                    Some(top) if x > top => high = Some(x),
                    Some(top) if x < top - 3.0 => (peaks, low, high) = (peaks + 1, x, None),
                    _ => {}
                }
            }
            println!("at {at:.3} s: {strong:.1} and {weak:.1} dB, {peaks} peaks; {:.0?}", by_ms.iter().step_by(3).take(34).collect::<Vec<_>>());
            assert!((30.5..34.5).contains(&strong) && (4.5..7.5).contains(&(strong - weak)), "{strong} {weak}");
            assert!(top(0, 14) > 30.5 && (24.0..strong).contains(&top(16, 70)) && (3..=5).contains(&peaks) && top(80, 104) < 14.0, "{peaks}: {by_ms:.0?}");
        }
    }

    #[test]
    fn without_an_announcement_there_are_two_and_after_the_first_shake_none_is_added() {
        let _one = one();
        assert_eq!(starts(&output(None, &[0.610, 0.870], &SHAKE, 1.0)).len(), 2);
        // Due after the first shake: only the shakes.
        assert_eq!(starts(&output(Some(0.625), &[0.610, 0.870], &SHAKE, 1.0)).len(), 2);
        assert_eq!(starts(&output(Some(0.300), &[], &SHAKE, 1.0)).len(), 1);
    }

    /// Two sounds at the same time are one contact. A sound without a distinct loudest point starts one after 30 ms, a silent one none.
    #[test]
    fn a_shake_is_one_contact() {
        let _one = one();
        assert_eq!(starts(&output(None, &[0.610, 0.640], &SHAKE, 1.0)).len(), 1);
        let at = starts(&output(None, &[0.610], &[0.003; 40], 1.0));
        assert!(at.len() == 1 && (0.636..0.642).contains(&at[0]), "{at:.3?}");
        assert!(starts(&output(None, &[0.610], &[0.0004; 40], 1.0)).is_empty() && shaken().is_some());
    }

    /// The title's own sound is replaced only while the effect is enabled.
    #[test]
    fn the_strength_applies_and_off_leaves_the_titles_own_sound() {
        let _one = one();
        let top = |of: &[[f32; 2]]| of.iter().flatten().fold(0.0f32, |top, x| top.max(x.abs()));
        let [whole, half] = [1.0, 0.5].map(|strength| top(&output(Some(0.300), &[0.610, 0.870], &SHAKE, strength)));
        assert!((half / whole - 0.5).abs() < 0.001 && instead(SHAKES) && !instead(What::Bank(1653)), "{whole} {half}");
        assert!(top(&output(Some(0.300), &[0.610, 0.870], &SHAKE, 0.0)) == 0.0 && !instead(SHAKES));
    }

    #[test]
    fn no_two_contacts_are_alike() {
        let _one = one();
        let of = output(Some(0.300), &[0.610, 0.870], &SHAKE, 1.0);
        let parts: Vec<_> = starts(&of).iter().map(|at| part(&of, *at, at + 0.080).to_vec()).collect();
        assert!(parts[0] != parts[1] && parts[1] != parts[2]);
    }
}
