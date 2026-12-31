//! Plants that the player's vehicle drives through: a field of maize or other tall crops. The title plays short bursts of leaves for them, two
//! or three a second. They are rendered as they sound (waves.rs), as a soft noise in both hands: leaves give way, they do not knock. The
//! longer it lasts, the weaker it becomes, until only the loudest bursts are left.
//!
//! Their bank contains the sounds of grass and bushes as well, which tyres tear up in a drift and which are not felt. A
//! field is recognized by sounds of its own ([`FIELD`]); while there are any, all leaves belong to it.
//!
//! The script finds each clump of plants as an object that is hit, of a material that it does not know. In a field, such a contact is not felt
//! as a blow, unless the vehicle is slowed down by it (wheels.rs, crash.rs).

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use super::contacts::{Contacts, Group};
use super::heard::What;
use super::rain::RATE;
use super::{scenes, waves};

const SOUNDS: What = What::Bank(886);
/// The sounds of this bank that only a field has.
const FIELD: [u16; 42] = [
    5, 7, 17, 18, 19, 36, 42, 43, 50, 59, 60, 68, 96, 99, 102, 105, 110, 120, 135, 140, 143, 145, 156, 164, 172, 209, 213, 238, 244, 247, 252, 266, 268, 281, 287, 294, 309, 313, 328, 331, 332, 335,
];
/// Their level in the title's mix (dBA) and in the hands (dB above the perception threshold).
const LEAVES: Group = Group { tone: waves::LEAVES, voices: 48, heard: [-42.0, -17.0], felt: [23.0, 36.0], rises: 0.10, tires: 0.0, peaks: 0.9 };
/// By how much they get weaker (dB), and the times among plants at which this begins and is complete (s).
const TIRES: (f32, [f32; 2]) = (7.0, [1.5, 5.0]);
/// For this long after the last sound of a field, which is known some 0.2 s before it is heard, the vehicle is still in it (s).
const BELONGS: f32 = 0.8;

static LISTENS: AtomicBool = AtomicBool::new(false);

pub(super) fn listens() -> bool {
    LISTENS.load(Relaxed)
}

/// For waves.rs: whether the samples of this sound are needed.
pub(super) fn wants(what: What) -> bool {
    what == SOUNDS && listens()
}

pub(super) struct Leaves {
    pieces: waves::Reader,
    sounds: Contacts,
    /// Time since there was a sound of a field, and time in it, which goes back twice as fast (s); and for the log, for how long it lasted.
    since: f32,
    among: f32,
    lasts: f32,
}

impl Leaves {
    pub(super) fn new() -> Self {
        LISTENS.store(false, Relaxed);
        Self { pieces: waves::Reader::new(), sounds: Contacts::new(LEAVES), since: 9.0, among: 0.0, lasts: 0.0 }
    }

    /// Called before each block of `frames`, the first of which has the time `from`. `on`: the player drives; `strong`: as configured.
    pub(super) fn turn(&mut self, from: u64, frames: usize, on: bool, strong: f32) {
        if LISTENS.swap(on, Relaxed) != on {
            self.pieces = waves::Reader::new();
        }
        let took = frames as f32 / RATE;
        self.since = if on { self.since + took } else { 9.0 };
        for piece in self.pieces.by_ref().filter(|piece| piece.what == SOUNDS) {
            if FIELD.binary_search(&piece.wave).is_ok() {
                self.since = 0.0;
            }
            self.sounds.takes(&piece);
        }
        let field = self.around();
        let (less, [begins, all]) = TIRES;
        self.among = (self.among + if field { took } else { -2.0 * took }).clamp(0.0, all);
        self.lasts += if field { took } else { 0.0 };
        let strong = strong * 10f32.powf(-less * ((self.among - begins) / (all - begins)).max(0.0) / 20.0);
        self.sounds.turn(from + scenes::sooner(), frames, if on { strong } else { 0.0 }, 1.0, 0.0, |sound| field && sound.what == SOUNDS);
    }

    /// Whether the vehicle is in a field now.
    pub(super) fn around(&self) -> bool {
        self.since < BELONGS
    }

    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) {
        self.sounds.add(to);
    }

    /// The level that they have now (order.rs).
    pub(super) fn level(&self) -> f32 {
        self.sounds.level()
    }

    /// Summary for the log since the last call; None: there was no field.
    pub(super) fn told(&mut self) -> Option<String> {
        let lasts = std::mem::take(&mut self.lasts);
        (lasts > 0.0).then(|| format!("in a field: {lasts:.1} s"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::tests::{Player, title};
    use super::super::rain::Dice;
    use super::super::{FRAME, LOUDER, RING, ahead, felt, latency};
    use super::*;

    /// A burst of leaves: a noise that rises and falls within this time (s).
    fn burst(seconds: f32, seed: u64) -> Vec<f32> {
        let mut dice = Dice(seed);
        let (n, mut low) = ((seconds * RATE) as usize, [0.0f32; 2]);
        (0..n).map(|i| {
            low[0] += (2.0 * dice.roll() - 1.0 - low[0]) * 0.18;
            low[1] += (low[0] - low[1]) * 0.05;
            (low[0] - low[1]) * (std::f32::consts::PI * i as f32 / n as f32).sin()
        }).collect()
    }

    /// A drive with bursts every 0.4 s, each of them with one of these numbers in the bank in turn.
    fn driven(bank: What, numbers: &[u16], seconds: f32, strong: f32) -> (Vec<f32>, Leaves) {
        let _title = title();
        latency::reset(20.0);
        crate::settings::read_for_tests("haptics_feel = clear\r\n");
        let mut leaves = Leaves::new();
        leaves.turn(RING.got(), 240, true, strong);
        ahead::frame([1, 0, 0], true);
        let mut players: Vec<_> = (0..(2.5 * (seconds - 0.8)) as usize).map(|i| (0.4 + 0.4 * i as f32, Player::one(500 + i as u16, bank, burst(0.3, 7 + i as u64)).numbered(numbers[i % numbers.len()]))).collect();
        let (from, mut fed, mut all) = (RING.got(), RING.got(), vec![]);
        while RING.got() < from + (seconds * RATE) as u64 {
            let now = (RING.got() - from) as f32 / RATE;
            players.iter_mut().filter(|(at, _)| now >= *at).for_each(|(_, player)| _ = player.frame([0.5; 2]));
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            while fed + 480 <= RING.got() {
                let mut block = [[0.0; 2]; 240];
                leaves.turn(fed, block.len(), true, strong);
                leaves.add(&mut block);
                all.extend(block.map(|x| x[0] * LOUDER));
                fed += 240;
            }
        }
        latency::reset(0.0);
        (all, leaves)
    }

    fn top(of: &[f32]) -> f32 {
        of.iter().copied().fold(f32::MIN, f32::max)
    }

    /// Leaves are a soft noise with the course of their sound, which gets weaker.
    #[test]
    fn leaves_rustle_and_do_not_knock() {
        let (all, mut leaves) = driven(SOUNDS, &[5, 81, 156], 6.0, 1.0);
        let db = felt::levels(&all, 25);
        let [before, first, later] = [(0, 350), (400, 1000), (4500, 5300)].map(|(a, b)| top(&db[a..b]));
        assert!(before < 0.0 && (26.0..37.0).contains(&first) && (4.0..9.0).contains(&(first - later)), "{before} {first} {later}");
        // The level over 3 ms exceeds that over 25 ms by no more than in a noise: there is no edge.
        assert!(top(&felt::levels(&all, 3)) < top(&db) + 8.0);
        assert!(leaves.told().is_some_and(|told| told.starts_with("in a field")) && leaves.told().is_none());
    }

    /// Without the effect they are not felt, but a field is known all the same. Grass and bushes, and sounds of another bank, are no field.
    #[test]
    fn grass_is_no_field() {
        let (all, leaves) = driven(SOUNDS, &[5], 2.0, 0.0);
        assert!(top(&felt::levels(&all, 25)) < 0.0 && leaves.around());
        for (bank, numbers) in [(SOUNDS, [72, 304]), (What::Bank(885), [5, 156])] {
            let (all, leaves) = driven(bank, &numbers, 2.0, 1.0);
            assert!(all.iter().all(|x| *x == 0.0) && !leaves.around(), "{numbers:?}");
        }
        assert!(!Leaves::new().around() && FIELD.is_sorted());
    }
}
