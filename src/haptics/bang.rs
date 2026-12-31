//! The sound of the player's shots, which is kept for the next rounds of the same gun (metal.rs).
//!
//! - The title plays four to ten waves of the gun's own bank for a round: the crack, the slide, the ring of the barrel. They are rendered
//!   (waves.rs) without the resonance of the controller, like the sound of an engine that starts (starter.rs), but not output: a shot is
//!   felt at once (recoil.rs), and its sound begins later.
//! - A sound that the title gives to the controller as well (ahead.rs, `is_players`), and those that begin together with it, are those of
//!   the player's gun: others fire nearby.
//! - The time from a round to its sound differs from gun to gun and from round to round, by up to 60 ms. [`Bang::hears`] determines to
//!   which round a sound belongs.

use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::{Acquire, Relaxed, Release}};

use super::contacts::{Contacts, Group};
use super::heard::What;
use super::rain::RATE;
use super::{RING, ahead, waves};

/// The banks of the guns: one for each, or for two that are alike.
const GUNS: RangeInclusive<u32> = 1769..=1802;
const MORE: [u32; 10] = [426, 427, 428, 429, 431, 432, 433, 438, 439, 747];
/// Sounds that begin within this time belong together (frames).
const TOGETHER: u64 = 600;
/// Time from a round to its sound (frames): 15 to 140 ms. Minimum time between the sounds of two rounds, as a share of that between the
/// rounds: further sounds of a round, such as its echo, begin up to 0.14 s after the first one.
const AFTER: RangeInclusive<u64> = 720..=6720;
const APART: f32 = 0.6;
/// A shot has -20 to -5 dB by ear, and is kept as strong as every other one, with its own course. The shots of all guns nearby occupy voices
/// until it is known whose they are, and until they end.
const SHOT: Group = Group { tone: waves::SHOT, voices: 112, heard: [-34.0, -6.0], felt: [54.0, 54.0], rises: 0.5, tires: 0.0, peaks: 6.0 };
/// For how long a sound is kept, and the time constant with which it goes out then (s). Below the last share of its level it is over.
const LASTS: f32 = 0.17;
const GOES: f32 = 0.005;
const OVER: f32 = 0.03;

/// Whether the sounds are analysed now.
static LISTENS: AtomicBool = AtomicBool::new(false);
/// The player's latest rounds, each as its position in the title's mix (0: its sound is not needed), and the number of rounds so far, as
/// counted by recoil.rs.
static FIRED: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
static MANY: AtomicU64 = AtomicU64::new(0);

pub(super) fn listens() -> bool {
    LISTENS.load(Relaxed)
}

/// For waves.rs: whether the samples of this sound are needed.
pub(super) fn wants(what: What) -> bool {
    listens() && matches!(what, What::Bank(bank) if GUNS.contains(&bank) || MORE.contains(&bank))
}

/// Called by recoil.rs in the frame of the script in which the player's gun fires the round `n`. `on`: whether its kind of gun is felt.
pub(super) fn fires(n: u64, on: bool) {
    FIRED[n as usize % FIRED.len()].store(if on { RING.got().max(1) } else { 0 }, Relaxed);
    MANY.store(n + 1, Release);
}

pub(super) struct Bang {
    pieces: waves::Reader,
    sounds: Contacts,
    /// Beginnings of the latest sounds that the title gives to the controller as well, and of the sound of the last round (frames of the
    /// ring; 0: none).
    own: [u64; 4],
    began: u64,
    /// Whether that sound is kept, and since when (frames of the ring).
    keeps: bool,
    since: u64,
    /// Number of rounds that have been read, the numbers and positions of those whose sound has not begun yet, and the position of the last
    /// one with a sound.
    read: u64,
    due: Vec<(u64, u64)>,
    last: u64,
    /// For the log: number of rounds with a sound, and the time from the round to it (frames: sum, shortest, longest).
    told: (u32, [u64; 3]),
}

impl Bang {
    pub(super) fn new() -> Self {
        LISTENS.store(false, Relaxed);
        Self { pieces: waves::Reader::new(), sounds: Contacts::new(SHOT), own: [0; 4], began: 0, keeps: false, since: 0, read: MANY.load(Acquire), due: Vec::with_capacity(FIRED.len()), last: 0, told: (0, [0; 3]) }
    }

    /// Called before each block of `frames`, whose first sample is frame `from` of the title's mixer. `on`: whether the sounds are needed.
    /// `comes` is called as the sound of a round begins, with the number of the round; it returns whether the sound is kept.
    pub(super) fn hears(&mut self, from: u64, frames: usize, on: bool, mut comes: impl FnMut(u64) -> bool) {
        if LISTENS.swap(on, Relaxed) != on {
            (self.pieces, self.own, self.began, self.keeps) = (waves::Reader::new(), [0; 4], 0, false);
        }
        if !on {
            self.read = MANY.load(Acquire);
            self.due.clear();
        }
        for piece in self.pieces.by_ref().filter(|piece| wants(piece.what)) {
            self.sounds.takes(&piece);
        }
        self.rounds(from);
        let (own, due, last, mut began) = (&mut self.own, &mut self.due, &mut self.last, self.began);
        let mut found = None;
        self.sounds.begins(from, |sound| {
            let there = wants(sound.what);
            if there && ahead::is_players(sound.id, sound.run) && !own.contains(&sound.at) {
                own.rotate_right(1);
                own[0] = sound.at;
            }
            let is = there && own.iter().any(|own| own.abs_diff(sound.at) <= TOGETHER);
            let apart = |round: u64| sound.at.saturating_sub(began) as f32 >= APART * round.saturating_sub(*last) as f32;
            if is && let Some(i) = due.iter().position(|(_, round)| AFTER.contains(&sound.at.saturating_sub(*round)) && apart(*round)) {
                let (n, round) = due.remove(i);
                (began, *last, found) = (sound.at, round, Some((n, sound.at - round)));
            }
            is
        });
        self.began = began;
        if let Some((round, late)) = found {
            self.keeps = comes(round);
            // Each round has a gain of its own.
            self.sounds.sets(SHOT);
            // The sound is rendered from its beginning on, even if that is reported late.
            self.since = began.max(from);
            let (n, [sum, least, most]) = self.told;
            self.told = (n + 1, [sum + late, if n == 0 { late } else { least.min(late) }, most.max(late)]);
        }
        // The level at the end of the block.
        let after = (from + frames as u64).saturating_sub(self.since) as f32 / RATE;
        let level = (-(after - LASTS).max(0.0) / GOES).exp();
        self.sounds.turn(from, frames, if self.keeps && level >= OVER { level } else { 0.0 }, 1.0, 0.0, |_| false);
    }

    /// Reads the rounds that have been fired since the last call. One without a sound is dropped after a while.
    fn rounds(&mut self, from: u64) {
        let many = MANY.load(Acquire);
        for n in self.read.max(many.saturating_sub(FIRED.len() as u64))..many {
            let at = FIRED[n as usize % FIRED.len()].load(Relaxed);
            if at != 0 && self.due.len() < self.due.capacity() {
                self.due.push((n, at));
            }
        }
        self.read = many;
        self.due.retain(|(_, round)| from < round + AFTER.end() + 2400);
    }

    /// Summary for the log since the last call. None: no rounds.
    pub(super) fn told(&mut self) -> Option<String> {
        let (n, [sum, least, most]) = std::mem::take(&mut self.told);
        let ms = |frames: u64| frames as f32 / 48.0;
        (n > 0).then(|| format!("sounds of shots: {n} are kept, {:.0} ms after the round ({:.0} to {:.0})", ms(sum) / n as f32, ms(least), ms(most)))
    }

    /// Fills `to` with the next frames of the sound that is kept.
    pub(super) fn kept(&mut self, to: &mut [[f32; 2]]) {
        to.fill([0.0; 2]);
        self.sounds.add(to);
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::tests::title;
    use super::super::contacts::tests::{Sound, clangs, plays};
    use super::super::{FRAME, felt, latency};
    use super::*;

    const GUN: What = What::Bank(1776);

    /// What is kept while these sounds play, with rounds fired at these times (s), and the times at which a round's sound was reported (s).
    fn played(sounds: Vec<Sound>, rounds: &[f32], on: bool) -> (Vec<f32>, Vec<f32>) {
        let _title = title();
        latency::reset(20.0);
        let (mut bang, first) = (Bang::new(), MANY.load(Relaxed));
        bang.hears(RING.got(), 240, true, |_| false);
        ahead::frame([1, 0, 0], true);
        let (begin, mut fired, mut found) = (RING.got(), 0, vec![]);
        let all = plays(0.9, sounds, |from, block| {
            while rounds.get(fired).is_some_and(|at| begin + (at * RATE) as u64 <= RING.got()) {
                fires(first + fired as u64, on);
                fired += 1;
            }
            bang.hears(from, block.len(), true, |n| {
                assert_eq!(n, first + found.len() as u64);
                found.push((from - begin) as f32 / RATE);
                true
            });
            bang.kept(block);
        });
        bang.hears(RING.got(), 240, false, |_| false);
        (0..3).for_each(|_| { ahead::frame([0, 0, 0], true); RING.push(&[0.0; FRAME], &[0.0; FRAME]) });
        latency::reset(0.0);
        (all.iter().map(|x| x[0]).collect(), found)
    }

    fn top(of: &[f32]) -> f32 {
        of.iter().copied().fold(f32::MIN, f32::max)
    }

    /// The sound of a round is kept from its beginning on, for 0.17 s, although the title's goes on.
    #[test]
    fn the_sound_of_a_shot_is_kept() {
        let shot = |at: f32| (at, GUN, clangs(0.5, 0.05, &[(0.0, 1.0)]), 0.6, true);
        let (all, found) = played(vec![shot(0.15)], &[0.10], true);
        assert!(found.len() == 1 && (0.145..0.170).contains(&found[0]), "{found:?}");
        let db = felt::levels(&all, 3);
        let from = (1000.0 * found[0]) as usize;
        println!("{found:?}: {:.1} dB, 0.15 s later {:.1} dB", top(&db[from..from + 40]), top(&db[from + 140..from + 160]));
        assert!(top(&db[..from - 5]) < 0.0 && top(&db[from..from + 40]) > 36.0 && top(&db[from + 140..from + 160]) > 25.0 && top(&db[from + 215..]) < 5.0);
        // A kind of gun that is switched off, and a gun that is not the player's.
        assert!(played(vec![shot(0.15)], &[0.10], false).1.is_empty());
        let other = (0.15, GUN, clangs(0.5, 0.05, &[(0.0, 1.0)]), 0.6, false);
        assert!(played(vec![other], &[0.10], true).1.is_empty());
    }

    /// Each round of a burst is reported once, not again for its echo.
    #[test]
    fn each_round_is_found_by_its_sound() {
        let shot = |at: f32, loud: f32| (at, GUN, clangs(0.12, 0.05, &[(0.0, 1.0)]), loud, true);
        let rounds = [0.10, 0.17, 0.24, 0.31];
        let sounds: Vec<Sound> = rounds.iter().flat_map(|at| [shot(at + 0.05, 0.6), shot(at + 0.09, 0.2)]).collect();
        let (all, found) = played(sounds, &rounds, true);
        assert!(found.len() == 4 && found.iter().zip(rounds).all(|(found, at)| (0.040..0.072).contains(&(found - at))), "{found:?}");
        let db = felt::levels(&all, 3);
        assert!(found.iter().all(|at| top(&db[(1000.0 * at) as usize..][..30]) > 34.0));
        assert!(played(vec![], &rounds, true).1.is_empty());
    }
}
