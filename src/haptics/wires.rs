//! The ignition wires of a vehicle that is started without its key, as they sound.
//!
//! The left stick moves the wire in the left hand, the right stick the other one. As long as they are moved, the title plays one sound
//! with three tracks: the sparks, which are heard, and a track for each hand, which it gives to the controller only. A track for a hand
//! has a knock for each contact of the wire in that hand. With the wires together it ends in a hum that rises until the engine catches.
//! At the title's level the tracks are hardly noticed.
//!
//! All three are rendered (waves.rs) instead: the knocks of each wire in its own hand, and the sparks on top of them, mostly in the hand
//! whose wire makes contact. The hum is lowered: without a pause it would cover the sparks.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use super::ahead::{self, TRACKS};
use super::heard::What;
use super::waves::{self, Sounds};

/// The title's sound for the wires.
const WIRES: What = What::Piece(0x2B09_9F7A);
/// Level at the actuators for the tracks of the hands and for the sparks, relative to that in the title's mix, where a wave at full scale
/// has 0.104 and 0.097. Above the perception threshold (felt.rs): 34 dB for a knock, up to 38 dB for sparks, and 23 dB for the hum.
const LEVELS: [f32; 2] = [3.2, 9.3];
/// Share of the sparks in a hand whose wire makes no contact.
const OTHER: f32 = 0.5;
/// A wire makes contact if the wave of its track exceeds this level (1: full scale), and for this time after that (frames).
const TOUCHES: i16 = 1000;
const LASTS: u64 = 7200;
/// The sound is known only as it is mixed. It is rendered this much later than the title's mix (frames), so that its last samples are
/// always known.
const BEHIND: u64 = 48;
/// For how long the actuators have their full power after a block with an audible level (ms).
const POWERED: u32 = 250;
const AUDIBLE: f32 = 0.002;

/// Whether the effect is enabled.
static ON: AtomicBool = AtomicBool::new(false);

pub(super) fn listens() -> bool {
    ON.load(Relaxed)
}

/// Whether this sound is rendered here: its samples are needed (waves.rs), and the title's own rendering is muted (level.rs).
pub(super) fn wants(what: What) -> bool {
    what == WIRES && listens()
}

/// Audio thread only.
pub(super) struct Wires {
    pieces: waves::Reader,
    hands: Sounds,
    sparks: Sounds,
    /// Until when the wire in each hand makes contact (frames of the ring).
    until: [u64; 2],
    /// For the log: how long they were rendered (s), and the highest level.
    told: (f32, f32),
}

impl Wires {
    pub(super) fn new() -> Self {
        ON.store(false, Relaxed);
        Self { pieces: waves::Reader::new(), hands: Sounds::new(waves::WIRE, 4), sparks: Sounds::new(waves::SPARK, 2), until: [0; 2], told: (0.0, 0.0) }
    }

    /// Called before each block of `frames`, whose first sample is frame `from` of the title's mixer. `strength`: 0 if disabled.
    pub(super) fn hears(&mut self, from: u64, frames: usize, strength: f32) {
        let on = strength > 0.0;
        if ON.swap(on, Relaxed) != on {
            (self.pieces, self.until) = (waves::Reader::new(), [0; 2]);
        }
        if !on {
            self.hands.stops();
            return self.sparks.stops();
        }
        for piece in self.pieces.by_ref().filter(|piece| piece.what == WIRES) {
            let Some(hand) = usize::from(piece.id).checked_sub(TRACKS) else {
                self.sparks.takes(&piece);
                continue;
            };
            if piece.x[..piece.n].iter().any(|x| x.saturating_abs() > TOUCHES) {
                self.until[hand] = piece.at + LASTS;
            }
            self.hands.takes(&piece);
        }
        let (at, levels) = (from.saturating_sub(BEHIND), LEVELS.map(|level| level * strength));
        self.hands.turn(at, frames, |_| Some([1.0; 2]), [levels[0]; 2]);
        // Wires that somebody else joins are heard, but not given to the controller.
        let shares = self.until.map(|until| levels[1] * if at < until { 1.0 } else { OTHER });
        self.sparks.turn(at, frames, |sound| ahead::is_players(sound.id, sound.run).then_some([1.0; 2]), shares);
        let level = self.hands.level().max(self.sparks.level());
        if level > AUDIBLE {
            super::power::full(POWERED);
            self.told = (self.told.0 + frames as f32 / super::rain::RATE, self.told.1.max(level * super::LOUDER));
        }
    }

    /// Adds the haptics to a part of the block, and returns their level (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.hands.add(to, 1.0);
        self.sparks.add(to, 1.0);
        self.hands.level().max(self.sparks.level())
    }

    /// For the log: how long the wires were rendered since the last call (s), and their highest level.
    pub(super) fn told(&mut self) -> Option<(f32, f32)> {
        Some(std::mem::take(&mut self.told)).filter(|told| told.0 > 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::tests::{Player, title};
    use super::super::{FRAME, LOUDER, RING, felt, latency};
    use super::*;

    const RATE: usize = 48_000;

    /// Knocks at these times (s) in a wave of this length (s): a tone that begins at once and decays within 0.1 s.
    fn knocks(hz: f32, level: f32, long: f32, at: &[f32]) -> Vec<f32> {
        (0..(long * RATE as f32) as usize).map(|i| {
            let t = i as f32 / RATE as f32;
            at.iter().filter(|at| t >= **at).map(|at| level * (-(t - at) / 0.03).exp() * (std::f32::consts::TAU * hz * (t - at)).cos()).sum()
        }).collect()
    }

    /// Haptics of both hands for these tracks: those of the hands (left, right), and what is heard. `own`: the title gives the sound
    /// to the controller as well.
    fn plays(strength: f32, long: f32, [left, right, heard]: [Vec<f32>; 3], own: bool) -> [Vec<f32>; 2] {
        let _title = title();
        latency::reset(20.0);
        let mut wires = Wires::new();
        wires.hears(RING.got(), 240, strength);
        for _ in 0..4 {
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
        }
        let mut players = [left, right, heard].map(|wave| Player::one(700, WIRES, wave));
        let (mut all, mut fed) = ([vec![], vec![]], RING.got());
        let start = fed;
        while RING.got() < start + (long * RATE as f32) as u64 {
            let [left, right, heard] = &mut players;
            if own {
                ahead::on_pad(700);
                left.felt([0.104, 0.0]);
                right.felt([0.0, 0.104]);
            }
            heard.frame([0.097; 2]);
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            while fed + 240 <= RING.got() {
                let mut block = [[0.0; 2]; 240];
                wires.hears(fed, 240, strength);
                wires.add(&mut block);
                all.iter_mut().enumerate().for_each(|(hand, all)| all.extend(block.iter().map(|x| x[hand] * LOUDER)));
                fed += 240;
            }
        }
        assert_eq!((wires.told().is_some(), listens()), (all.iter().flatten().any(|x| x.abs() > 0.05), strength > 0.0));
        wires.hears(fed, 240, 0.0);
        assert!(!listens());
        (0..3).for_each(|_| { ahead::frame([0, 0, 0], true); RING.push(&[0.0; FRAME], &[0.0; FRAME]) });
        latency::reset(0.0);
        all
    }

    /// Highest level over `ms` between two times (s), in dB above the perception threshold.
    fn top(of: &[f32], ms: usize, from: f32, to: f32) -> f32 {
        felt::levels(of, ms)[(1000.0 * from) as usize..(1000.0 * to) as usize].iter().copied().fold(f32::MIN, f32::max)
    }

    /// First time (s) from `from` on at which the signal is noticeable.
    fn begins(of: &[f32], from: f32) -> f32 {
        of.iter().skip((from * RATE as f32) as usize).position(|x| x.abs() > 0.05).unwrap() as f32 / RATE as f32 + from
    }

    /// Each contact of a wire is one knock at the time at which it is heard, in the hand that holds this wire, also if the wires of both
    /// hands move at the same time.
    #[test]
    fn each_contact_is_felt_in_the_hand_that_holds_the_wire() {
        let (first, second) = ([0.10, 0.25, 0.40, 0.55], [0.32, 0.80, 0.86, 0.92]);
        let heard = knocks(4000.0, 0.3, 1.2, &[0.10, 0.25, 0.32, 0.40, 0.55, 0.80, 0.86, 0.92]);
        let [left, right] = plays(1.0, 1.2, [knocks(205.0, 0.58, 1.2, &second), knocks(90.0, 0.62, 1.2, &first), heard], true);
        for (own, other, at) in [(&right, &left, first), (&left, &right, second)] {
            for at in at {
                let (own, other) = (top(own, 3, at - 0.005, at + 0.03), top(other, 3, at - 0.005, at + 0.03));
                assert!((31.0..39.0).contains(&own) && own > other + 4.0, "at {at} s: {own} and {other} dB");
            }
        }
        for at in first {
            assert!((begins(&right, at - 0.03) - at).abs() < 0.004, "at {at} s: {}", begins(&right, at - 0.03));
        }
        // Between two knocks it is over.
        assert!(top(&right, 3, 0.70, 0.78) < 15.0 && top(&left, 3, 0.45, 0.53) < 15.0);
    }

    /// The hum of the wires that are joined is much weaker than a knock, and the sparks are felt above it.
    #[test]
    fn a_hum_does_not_cover_the_sparks() {
        let hum: Vec<f32> = (0..RATE).map(|i| i as f32 / RATE as f32).map(|t| ((t - 0.2) / 0.1).clamp(0.0, 1.0) * (std::f32::consts::TAU * 100.0 * t).sin()).collect();
        let [_, alone] = plays(1.0, 1.0, [vec![0.0; RATE], hum.clone(), vec![0.0; RATE]], true);
        let [left, right] = plays(1.0, 1.0, [vec![0.0; RATE], hum, knocks(300.0, 0.95, 1.0, &[0.6])], true);
        let (hum, spark) = (top(&alone, 25, 0.5, 0.95), top(&right, 25, 0.59, 0.65));
        assert!((18.0..29.0).contains(&hum) && spark > hum + 4.0 && top(&left, 25, 0.59, 0.65) > 20.0, "{hum} {spark} {}", top(&left, 25, 0.59, 0.65));
    }

    /// Wires that somebody else joins are only heard. Switched off, nothing is rendered, and the title's own haptics remain.
    #[test]
    fn only_the_wires_of_the_player_are_felt() {
        let of = || [vec![0.0; RATE], knocks(90.0, 0.6, 0.6, &[0.2]), knocks(300.0, 0.9, 0.6, &[0.2])];
        for (strength, own) in [(1.0, false), (0.0, true)] {
            assert!(plays(strength, 0.6, of(), own).iter().flatten().all(|x| *x == 0.0), "{strength} {own}");
        }
        assert!(!wants(WIRES) && !wants(What::Bank(42)));
        let [half, whole] = [0.5, 1.0].map(|strength| top(&plays(strength, 0.6, [vec![0.0; RATE], knocks(90.0, 0.6, 0.6, &[0.2]), vec![0.0; RATE]], true)[1], 3, 0.19, 0.25));
        assert!((whole - half - 6.0).abs() < 1.0, "{whole} {half}");
    }
}
