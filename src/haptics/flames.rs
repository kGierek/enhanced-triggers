//! The nitrous injection as it sounds, for nitrous.rs.
//!
//! The title plays a blast of a quarter of a second as the gas ignites, and then, for as long as it burns, about 50 short pops per second:
//! a flame that flutters. Both are rendered (waves.rs) like the sound of an engine that starts: without the resonance of the controller, and
//! with what is sharp raised.
//!
//! - The blast has the whole range of the actuators, in both hands.
//! - The flame becomes weaker while it burns ([`COURSE`]), and each of its hits stands out from what surrounds it: an even one would be felt
//!   as a hum. The pops are alternately nearer to one hand and to the other.
//! - The title does not give these sounds to the controller, so it is not known whose they are. They are taken for those of the player's
//!   vehicle while gas is injected there.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use super::engine::BANGS;
use super::heard::What;
use super::rain::{Dice, RATE, mix};
use super::waves::{self, Sounds};
use super::{LOUDER, ahead, grain, scenes};

/// The waves of the blast and of the pops, in the bank of the exhaust.
const BLAST: u16 = 74;
const POPS: [u16; 2] = [52, 314];
pub(super) const WAVES: [u16; 3] = [BLAST, POPS[0], POPS[1]];
/// Number of blasts and of pops at once, those included that are known ahead.
const VOICES: [usize; 2] = [3, 48];
/// Gain of the blast relative to the wave itself, 1 being the range of the actuators, to which it is then limited; and its share of that
/// range.
const PEAKS: f32 = 6.0;
const LOUD: f32 = 0.95;
/// Gain of the flame relative to the title's mix, and the level of the blast there with which it applies: the effects of the title can be
/// set to be louder or quieter. The lowest level of the blast.
const GAIN: f32 = 2.5;
const AS_IS: f32 = 0.316;
const FAINT: f32 = 0.04;
/// Course of the flame: time since the beginning of the injection (s), and level (dB).
const COURSE: [(f32, f32); 4] = [(0.15, -7.0), (0.35, 0.0), (1.00, -5.0), (3.00, -10.0)];
/// Time constant with which the flame goes out at the end of the injection (s), and the level below which it is over.
const OUT: f32 = 0.05;
const OVER: f32 = 0.02;
/// Range of the position of a pop between the hands.
const SIDES: [f32; 2] = [0.10, 0.45];
/// Number of frames over which the level changes.
const STEP: usize = 48;

/// Whether the sounds are analysed now.
static LISTENS: AtomicBool = AtomicBool::new(false);

pub(super) fn listens() -> bool {
    LISTENS.load(Relaxed)
}

/// For waves.rs: whether the samples of this sound are needed.
pub(super) fn wants(what: What) -> bool {
    what == What::Bank(BANGS) && listens()
}

pub(super) struct Flames {
    pieces: waves::Reader,
    blast: Sounds,
    flame: Sounds,
    /// Level of the last blast in the title's mix.
    mixed: f32,
    /// The injection: its beginning (frames of the ring), and the time since its end (s; below 0: it goes on).
    began: Option<u64>,
    ended: f32,
    /// The present frame of the ring, and the level of the flame up to there.
    at: u64,
    level: f32,
    strong: f32,
    side: f32,
    dice: Dice,
    /// Number of blasts and of pops since the last summary.
    told: [u32; 2],
}

impl Flames {
    pub(super) fn new(seed: u64) -> Self {
        LISTENS.store(false, Relaxed);
        Self { pieces: waves::Reader::new(), blast: Sounds::new(waves::BLAST, VOICES[0]), flame: Sounds::new(waves::FLAME, VOICES[1]), mixed: AS_IS, began: None, ended: 0.0, at: 0, level: 0.0, strong: 0.0, side: 1.0, dice: Dice(seed | 1), told: [0; 2] }
    }

    /// Called before each block of `frames`, whose first sample is frame `from` of the title's mixer. `strong`: configured strength, 0: off.
    /// `burns`: the beginning of the present injection.
    pub(super) fn hears(&mut self, from: u64, frames: usize, strong: f32, burns: Option<u64>) {
        let on = strong > 0.0;
        if LISTENS.swap(on, Relaxed) != on {
            (self.pieces, self.began) = (waves::Reader::new(), None);
            self.blast.stops();
            self.flame.stops();
        }
        for piece in self.pieces.by_ref().filter(|piece| piece.what == What::Bank(BANGS)) {
            match piece.wave {
                BLAST => self.blast.takes(&piece),
                wave if POPS.contains(&wave) => self.flame.takes(&piece),
                _ => {}
            }
        }
        (self.at, self.strong) = (from, strong);
        match burns {
            Some(_) => (self.began, self.ended) = (burns, -1.0),
            None if self.ended < 0.0 => self.ended = 0.0,
            None => self.ended += frames as f32 / RATE,
        }
        let (at, burns) = (from + scenes::sooner(), burns.is_some());
        let (many, mixed) = (&mut self.told, &mut self.mixed);
        self.blast.begins(at, |sound| burns.then(|| {
            many[0] += 1;
            *mixed = ahead::gains(sound.id, sound.run, sound.at).map_or(AS_IS, |[l, r]| l.max(r)).max(FAINT);
            [1.0 / *mixed; 2]
        }));
        self.blast.starts([PEAKS; 2]);
        self.blast.turn(at, frames, |_| None, [PEAKS; 2]);
        let (side, dice) = (&mut self.side, &mut self.dice);
        self.flame.begins(at, |_| burns.then(|| {
            many[1] += 1;
            *side = -side.signum() * mix(SIDES, dice.roll());
            grain::hands(*side)
        }));
        self.flame.turn(at, frames, |_| None, [if self.now() > 0.0 { GAIN * AS_IS / self.mixed } else { 0.0 }; 2]);
        if self.now() == 0.0 {
            self.flame.stops();
        }
    }

    /// Whether the title's sound of the injection is rendered.
    pub(super) fn plays(&self) -> bool {
        self.blast.plays() + self.flame.plays() > 0
    }

    /// Level of the flame at the present frame, relative to [`GAIN`].
    fn now(&self) -> f32 {
        let Some(began) = self.began else { return 0.0 };
        let after = self.at.saturating_sub(began) as f32 / RATE;
        let last = COURSE[COURSE.len() - 1];
        let db = COURSE.windows(2).find(|two| after < two[1].0).map_or(last.1, |two| {
            let part = ((after - two[0].0) / (two[1].0 - two[0].0)).clamp(0.0, 1.0);
            mix([two[0].1, two[1].1], part)
        });
        let left = (-self.ended.max(0.0) / OUT).exp();
        if left < OVER { 0.0 } else { left * 10f32.powf(db / 20.0) }
    }

    /// Adds the sounds to a part of the block, at the level of the title's mix.
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) {
        for piece in to.chunks_mut(STEP) {
            let mut parts = [[[0.0; 2]; STEP]; 2];
            self.blast.add(&mut parts[0][..piece.len()], (LOUD * self.strong).min(1.0));
            self.flame.add(&mut parts[1][..piece.len()], 1.0);
            self.at += piece.len() as u64;
            let (was, is) = (self.level, (self.now() * self.strong).min(1.0));
            for (i, sum) in piece.iter_mut().enumerate() {
                let level = mix([was, is], (i + 1) as f32 / STEP as f32);
                // Together they stay within the range of the actuators.
                *sum = [0, 1].map(|hand| sum[hand] + grain::bends((parts[0][i][hand] + level * parts[1][i][hand]) * LOUDER) / LOUDER);
            }
            self.level = is;
        }
    }

    /// Level of the last block, at the level of the title's mix (for order.rs).
    pub(super) fn loud(&self) -> f32 {
        (self.blast.level() * self.strong.min(1.0)).max(self.flame.level() * self.level)
    }

    /// Number of blasts and of pops since the last call.
    pub(super) fn told(&mut self) -> [u32; 2] {
        std::mem::take(&mut self.told)
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::tests::{Player, title};
    use super::super::{FRAME, RING, felt, latency};
    use super::*;

    const BANK: What = What::Bank(BANGS);

    /// The effect of an injection between these times (s), whose sounds have this gain in the title's mix: the blast, and a pop every 18 ms,
    /// each with other noise. `ours`: the injection is known.
    fn burns(lasts: [f32; 2], seconds: f32, gain: f32, strong: f32, ours: bool) -> (Vec<[f32; 2]>, [u32; 2]) {
        let _title = title();
        latency::reset(20.0);
        let mut dice = Dice(77);
        let mut noise = |seconds: f32, hz: f32, course: &dyn Fn(f32) -> f32| {
            let (mut slow, by) = ([0.0f32; 2], 1.0 - (-std::f32::consts::TAU * hz / RATE).exp());
            let x: Vec<f32> = (0..(seconds * RATE) as usize).map(|_| { slow[0] += by * (2.0 * dice.roll() - 1.0 - slow[0]); slow[1] += by * (slow[0] - slow[1]); slow[1] }).collect();
            let top = x.iter().fold(0.0f32, |top, x| top.max(x.abs()));
            x.iter().enumerate().map(|(i, x)| x / top * course(i as f32 / RATE)).collect::<Vec<f32>>()
        };
        let blast = noise(0.6, 160.0, &|t| if t < 0.05 { 0.02 } else if t < 0.25 { 1.0 } else { (-(t - 0.25) / 0.06).exp() });
        let mut players = vec![(lasts[0] + 0.05, Player::one(600, BANK, blast).numbered(BLAST))];
        let many = ((lasts[1] - lasts[0]) / 0.018) as usize;
        for n in 0..many {
            let pop = noise(0.09, 300.0, &|t| 0.7 * (t / 0.01).min(1.0) * (-(t - 0.02).max(0.0) / 0.01).exp());
            players.push((lasts[0] + 0.07 + 0.018 * n as f32, Player::one(601 + (n % 200) as u16, BANK, pop).numbered(POPS[n % 2])));
        }
        let (mut of, begin) = (Flames::new(3), RING.got());
        let (mut fed, mut all) = (begin, vec![]);
        while RING.got() < begin + (seconds * RATE) as u64 {
            let now = (RING.got() - begin) as f32 / RATE;
            players.iter_mut().filter(|(at, _)| (*at..*at + 0.7).contains(&now)).for_each(|(_, player)| _ = player.frame([gain; 2]));
            ahead::frame([usize::from(listens()), 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            while fed + 480 <= RING.got() {
                let mut block = [[0.0; 2]; 240];
                let time = (fed - begin) as f32 / RATE;
                let since = (ours && (lasts[0]..lasts[1]).contains(&time)).then_some(begin + (lasts[0] * RATE) as u64);
                of.hears(fed, block.len(), strong, since);
                of.add(&mut block);
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
                fed += 240;
            }
        }
        of.hears(fed, 240, 0.0, None);
        (0..3).for_each(|_| { ahead::frame([0, 0, 0], true); RING.push(&[0.0; FRAME], &[0.0; FRAME]) });
        latency::reset(0.0);
        assert!(!listens() && all.iter().flatten().all(|x| x.abs() <= 1.0));
        (all, of.told())
    }

    fn top(of: &[[f32; 2]], from: f32, to: f32, ms: usize) -> f32 {
        let part = &of[(from * RATE) as usize..((to * RATE) as usize).min(of.len())];
        (0..2).map(|hand| felt::levels(&part.iter().map(|x| x[hand]).collect::<Vec<_>>(), ms).into_iter().fold(f32::MIN, f32::max)).fold(f32::MIN, f32::max)
    }

    /// A strong blast, then a flame that becomes weaker, and is over with the injection.
    #[test]
    fn a_blast_and_then_a_flame_that_becomes_weaker() {
        let (all, told) = burns([0.3, 3.1], 3.8, 0.3, 1.0, true);
        let [before, blast, flame, later, last, after] = [(0.0, 0.31), (0.3, 0.6), (0.75, 1.0), (1.4, 1.9), (2.6, 3.05), (3.4, 3.8)].map(|(from, to)| top(&all, from, to, 25));
        println!("blast {blast:.1} dB, flame {flame:.1}, {later:.1}, {last:.1}, after it {after:.1}; {told:?}");
        assert!(before < 1.0 && blast > 38.0 && blast > flame + 2.0 && flame > later + 1.0 && later > last + 1.0 && last > 20.0 && after < 1.0);
        assert!(told[0] == 1 && told[1] > 140);
    }

    /// The sounds of other vehicles are not rendered; and the strength applies.
    #[test]
    fn only_the_own_injection_with_its_strength() {
        let (all, told) = burns([0.3, 1.0], 1.4, 0.3, 1.0, false);
        assert!(all.iter().flatten().all(|x| *x == 0.0) && told == [0; 2]);
        let [half, whole] = [0.5, 1.0].map(|strong| top(&burns([0.3, 1.0], 1.4, 0.3, strong, true).0, 0.3, 1.0, 25));
        // Together the blast and the flame reach the limit of the range.
        assert!((3.0..7.5).contains(&(whole - half)), "{half} {whole}");
    }
}
