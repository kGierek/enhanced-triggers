//! Bangs of the exhaust as they sound, for engine.rs.
//!
//! As the accelerator is released at high revs or the gear changes, the title plays one to five waves of one bank: a crack of 0.1 s, its
//! body of 0.2 s, a roll that goes on for up to 1.7 s, and single pops up to 0.1 s later. They are rendered (waves.rs) like the sound of an
//! engine that starts: without the resonance of the controller, with what is sharp raised, and with the whole range of the actuators.
//!
//! - The same bank has the sounds of loose ground. A bang is louder, and most of it is lower ([`Shape::bangs`]).
//! - Each bang is as dense as the loudest one, and as strong as it is loud ([`LEVELS`]).
//! - A bang is over at once ([`LONG`]), also if its roll goes on, as a row of them at the rev limiter would merge into a hum. For the same
//!   reason each further one is weaker ([`ROW`]).
//! - Only sounds that the title gives to the controller as well (ahead.rs, `is_players`) are rendered: others have an exhaust, too. The
//!   sounds of a nitrous injection have an effect of their own (flames.rs).

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use super::engine::BANGS;
use super::heard::{Begun, What};
use super::rain::{Dice, RATE, mix};
use super::waves::{self, Piece, Sounds};
use super::{ahead, flames, grain, scenes};

/// Number of sounds at once: also those of loose ground and of others are kept, until they end.
const VOICES: usize = 64;
/// The lowest peak of a bang in the title's mix; and the least energy of its part below 300 Hz relative to that above, with the
/// coefficient of the filter that separates them, at the sampling rate of the pieces.
const LEAST: f32 = 0.10;
const LOW: f32 = 0.35;
const SPLIT: f32 = 0.145;
/// Sounds that begin within this time are one bang (frames).
const ONE: u64 = 1536;
/// Level by ear (dB, see [`waves::Loudest`]) of a small pop and of the loudest bang, and the share of the actuators' range that they get
/// (dB): over 25 ms they are 28 to 32 dB and 41 dB above the perception threshold (felt.rs), and most bangs 36 to 40 dB.
const HEARD: [f32; 2] = [-26.0, -9.0];
const LEVELS: [f32; 2] = [-12.0, -1.0];
/// Peak to which the sounds are raised, 1 being the range of the actuators, to which they are then limited.
const PEAKS: f32 = 6.0;
/// How far ahead they are examined (ms).
const AHEAD: usize = 80;
/// For how long the loudest bang has its full level, and the time constant with which it goes out (s); and by how much both are shorter
/// for the faintest one. Below a share it is over.
const LONG: [f32; 2] = [0.062, 0.026];
const SHORT: f32 = 0.50;
const OVER: f32 = 0.02;
/// Share of its level that a bang has right after another one, and the time after which it has all of it (s).
const ROW: (f32, f32) = (0.50, 0.60);
/// How far a bang can be to one side: the exhaust is behind the player.
const ASIDE: f32 = 0.30;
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

/// What is known of a sound from its samples so far.
#[derive(Clone, Copy, Default)]
struct Shape {
    id: u16,
    run: u16,
    wave: u16,
    /// Its beginning (frames of the ring; 0: there is no sound, or it began before the analysis).
    at: u64,
    /// Peak at the level of the wave itself, energy of the low and of the high part, and the state of the filter.
    peak: f32,
    parts: [f32; 2],
    slow: f32,
}

impl Shape {
    fn takes(&mut self, piece: &Piece) {
        for x in &piece.x[..piece.n] {
            let x = f32::from(*x) / 32768.0;
            self.slow += SPLIT * (x - self.slow);
            self.peak = self.peak.max(x.abs());
            self.parts = [self.parts[0] + self.slow.powi(2), self.parts[1] + (x - self.slow).powi(2)];
        }
    }

    /// Whether it is a bang, at this level in the title's mix.
    fn bangs(&self, level: f32) -> bool {
        level * self.peak >= LEAST && self.parts[0] >= LOW * self.parts[1]
    }
}

pub(super) struct Exhaust {
    pieces: waves::Reader,
    sounds: Sounds,
    /// The latest sounds of the bank, and the place of the next one.
    known: [Shape; VOICES],
    next: usize,
    /// The last bang: the beginning of its sound, and since when it is rendered (frames of the ring; 0: none).
    began: u64,
    since: u64,
    /// Its share of the actuators' range, also relative to the one before it, and its position (-1: left, 1: right).
    loud: f32,
    less: f32,
    side: f32,
    /// Gain with which the sounds reach [`PEAKS`].
    dense: f32,
    /// Time of the title's mix that is rendered next (frames), and the level in each hand up to there.
    at: u64,
    gain: [f32; 2],
    strong: f32,
    dice: Dice,
    /// Number of bangs since the last summary.
    told: u32,
}

impl Exhaust {
    pub(super) fn new(seed: u64) -> Self {
        LISTENS.store(false, Relaxed);
        Self { pieces: waves::Reader::new(), sounds: Sounds::new(waves::SHOT, VOICES), known: [Shape::default(); VOICES], next: 0, began: 0, since: 0, loud: 0.0, less: 1.0, side: 0.0, dense: 0.0, at: 0, gain: [0.0; 2], strong: 0.0, dice: Dice(seed | 1), told: 0 }
    }

    /// Called before each block of `frames`, whose first sample is frame `from` of the title's mixer. `strong`: configured strength, 0: off.
    pub(super) fn hears(&mut self, from: u64, frames: usize, strong: f32) {
        let on = strong > 0.0;
        if LISTENS.swap(on, Relaxed) != on {
            (self.pieces, self.known, self.began) = (waves::Reader::new(), [Shape::default(); VOICES], 0);
            self.sounds.stops();
        }
        for piece in self.pieces.by_ref().filter(|piece| piece.what == What::Bank(BANGS)) {
            let is = self.known.iter().position(|is| is.at == piece.began && (is.id, is.run) == (piece.id, piece.run)).unwrap_or_else(|| {
                let next = self.next;
                self.next = (next + 1) % VOICES;
                self.known[next] = Shape { id: piece.id, run: piece.run, wave: piece.wave, at: piece.began, ..Shape::default() };
                next
            });
            self.known[is].takes(&piece);
            self.sounds.takes(&piece);
        }
        (self.at, self.strong) = (from + scenes::sooner(), strong);
        let (known, before, mut began) = (&self.known, self.sounds.plays(), None);
        self.sounds.begins(self.at, |sound| {
            let level = ahead::gains(sound.id, sound.run, sound.at).map_or(0.0, |[l, r]| l.max(r));
            let bangs = known.iter().any(|is| is.at == sound.at && (is.id, is.run) == (sound.id, sound.run) && is.bangs(level));
            let is = bangs && !flames::WAVES.contains(&sound.wave) && ahead::is_players(sound.id, sound.run);
            if is {
                began = Some(began.map_or(sound.at, |at: u64| at.min(sound.at)));
            }
            is.then_some([1.0; 2])
        });
        if let Some(began) = began {
            self.begins(began, before == 0);
        } else if before == 0 {
            self.dense = 0.0;
        }
        self.sounds.turn(self.at, frames, |_| None, [if self.over() { 0.0 } else { self.dense }; 2]);
    }

    /// A sound of a bang begins, which can be the first one of it. `alone`: nothing else is rendered.
    fn begins(&mut self, began: u64, alone: bool) {
        let ago = began.saturating_sub(self.began);
        if ago > ONE {
            (self.began, self.since, self.loud, self.told) = (began, began.max(self.at), 0.0, self.told + 1);
            self.less = mix([ROW.0, 1.0], (ago as f32 / RATE / ROW.1).min(1.0));
            self.side = ASIDE * (2.0 * self.dice.roll() - 1.0);
        }
        let found = self.sounds.loudest(AHEAD);
        let part = ((found.heard - HEARD[0]) / (HEARD[1] - HEARD[0])).clamp(0.0, 1.0);
        self.loud = self.loud.max(self.less * 10f32.powf(mix(LEVELS, part) / 20.0));
        self.dense = PEAKS / found.peak.max(1e-6);
        if alone {
            self.sounds.starts([self.dense; 2]);
        }
    }

    /// Level of the bang at the time that is rendered next, relative to its highest one.
    fn left(&self) -> f32 {
        let after = self.at.saturating_sub(self.since) as f32 / RATE;
        let part = mix([SHORT, 1.0], self.loud.min(1.0));
        (-(after - LONG[0] * part).max(0.0) / (LONG[1] * part)).exp()
    }

    fn over(&self) -> bool {
        self.began == 0 || self.left() < OVER
    }

    /// Whether this sound, as heard on the pad, is analysed here: then it is rendered, or it is no bang.
    pub(super) fn has(&self, sound: &Begun) -> bool {
        self.known.iter().any(|is| is.at != 0 && is.wave == sound.wave && is.at.abs_diff(sound.at) <= ONE)
    }

    /// Adds the bangs to a part of the block, at the level of the title's mix.
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) {
        for piece in to.chunks_mut(STEP) {
            let mut own = [[0.0; 2]; STEP];
            self.sounds.add(&mut own[..piece.len()], 1.0);
            self.at += piece.len() as u64;
            let level = if self.over() { 0.0 } else { (self.strong * self.loud * self.left()).min(1.0) };
            let (from, to) = (self.gain, grain::hands(self.side).map(|hand| hand * level));
            for (i, (sum, x)) in piece.iter_mut().zip(own).enumerate() {
                let part = (i + 1) as f32 / STEP as f32;
                *sum = [0, 1].map(|hand| sum[hand] + x[hand] * mix([from[hand], to[hand]], part));
            }
            self.gain = to;
        }
    }

    /// Level of the last block, at the level of the title's mix (for order.rs).
    pub(super) fn level(&self) -> f32 {
        self.sounds.level() * self.gain[0].max(self.gain[1])
    }

    /// Number of bangs since the last call.
    pub(super) fn told(&mut self) -> u32 {
        std::mem::take(&mut self.told)
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::tests::title;
    use super::super::contacts::tests::{Sound, clangs, plays};
    use super::super::engine::{Engine, Strong};
    use super::super::kinds::Kind;
    use super::super::{FRAME, RING, felt, heard, latency};
    use super::*;

    const BANK: What = What::Bank(BANGS);

    /// The signal of a hand while these sounds play. `pad`: the time (s) at which a sound of the pad is reported as well, whose voice may
    /// be missing. Also returned: the summary for the log.
    fn felt_of(seconds: f32, sounds: Vec<Sound>, pad: Option<f32>, strong: f32) -> (Vec<f32>, Option<String>) {
        let _title = title();
        latency::reset(20.0);
        let (mut engine, mut reader) = (Engine::new(3), heard::Reader::new());
        let strong = Strong { bangs: strong, exhaust: strong };
        engine.listens(RING.got(), 240, strong.exhaust);
        ahead::frame([1, 0, 0], true);
        let begin = RING.got();
        let mut pad = pad.map(|at| begin + (at * RATE) as u64);
        let all = plays(seconds, sounds, |from, block| {
            if let Some(at) = pad.take_if(|at| *at <= from) {
                heard::plays(900, BANK, 9, [0.6; 2], at, || (Kind::Road, 180.0));
            }
            engine.listens(from, block.len(), strong.exhaust);
            reader.by_ref().for_each(|sound| engine.hears(sound));
            engine.turn(block.len(), strong);
            engine.add(block);
        });
        engine.listens(RING.got(), 240, 0.0);
        (0..3).for_each(|_| { ahead::frame([0, 0, 0], true); RING.push(&[0.0; FRAME], &[0.0; FRAME]) });
        latency::reset(0.0);
        assert!(!listens() && all.iter().flatten().all(|x| x.abs() <= 1.0));
        (all.iter().map(|x| x[0]).collect(), engine.told())
    }

    /// A bang whose roll goes on for `seconds`.
    fn bang(seconds: f32) -> Vec<f32> {
        clangs(seconds, 0.0, &[(0.0, 1.0)]).iter().zip(rolls(seconds)).map(|(x, roll)| x + 0.3 * roll).collect()
    }

    /// Noise below about 200 Hz, with a peak of 1; and noise above 2 kHz, the hiss of loose ground.
    fn rolls(seconds: f32) -> Vec<f32> {
        let (mut dice, mut slow) = (Dice(11), [0.0; 2]);
        let x: Vec<f32> = (0..(seconds * RATE) as usize).map(|_| { slow[0] += 0.026 * (2.0 * dice.roll() - 1.0 - slow[0]); slow[1] += 0.026 * (slow[0] - slow[1]); slow[1] }).collect();
        let top = most(&x);
        x.iter().map(|x| x / top).collect()
    }
    fn hisses(seconds: f32) -> Vec<f32> {
        let (mut dice, mut slow) = (Dice(5), 0.0);
        (0..(seconds * RATE) as usize).map(|_| { let x = 2.0 * dice.roll() - 1.0; slow += 0.3 * (x - slow); 0.6 * (x - slow) }).collect()
    }

    fn most(of: &[f32]) -> f32 {
        of.iter().fold(f32::MIN, |top, x| top.max(*x))
    }

    /// The louder a bang is, the stronger and the longer it is; its roll is cut off.
    #[test]
    fn a_bang_is_as_strong_as_it_is_loud_and_over_at_once() {
        let of = |gain: f32| {
            let (all, told) = felt_of(0.8, vec![(0.1, BANK, bang(0.6), gain, true)], None, 1.0);
            assert!(told.is_some_and(|told| told.contains(" 0 bangs") && told.ends_with("and 1 as they sound")));
            let (db, fine) = (felt::levels(&all, 25), felt::levels(&all, 3));
            let begins = fine.iter().position(|db| *db > 20.0).unwrap();
            assert!((90..125).contains(&begins) && most(&fine[begins..begins + 12]) > most(&fine) - 4.0, "{begins}");
            assert!(most(&db[begins + 160..]) < 12.0, "{}", most(&db[begins + 160..]));
            [most(&db), fine.iter().filter(|db| **db > 20.0).count() as f32]
        };
        let [faint, middle, loud] = [0.13, 0.4, 1.0].map(of);
        println!("{faint:?} {middle:?} {loud:?}");
        assert!((26.0..34.0).contains(&faint[0]) && (34.0..40.0).contains(&middle[0]) && (38.0..42.5).contains(&loud[0]));
        assert!(faint[1] < loud[1] && loud[1] < 130.0);
    }

    /// Loose ground, faint sounds, the exhaust of another vehicle and the pops of the nitrous injection.
    #[test]
    fn nothing_but_the_own_bangs_is_rendered() {
        let sounds = [(0.1, BANK, hisses(0.4), 0.5, true), (0.1, BANK, bang(0.2), 0.08, true), (0.1, BANK, bang(0.2), 0.8, false), (0.1, What::Bank(45), bang(0.2), 0.8, true)];
        for sound in sounds {
            let (all, told) = felt_of(0.5, vec![sound], None, 1.0);
            assert!(all.iter().all(|x| *x == 0.0) && told.is_none());
        }
        assert!([52, 74].iter().all(|wave| flames::WAVES.contains(wave)) && !flames::WAVES.contains(&9));
    }

    /// In a row, each is weaker than the first one, and there is a pause between them.
    #[test]
    fn a_row_does_not_merge_into_a_hum() {
        let row = [0.10, 0.23, 0.36, 0.49, 0.62];
        let (all, _) = felt_of(0.9, row.iter().map(|at| (*at, BANK, bang(0.2), 0.8, true)).collect(), None, 1.0);
        let db = felt::levels(&all, 10);
        let at = |from: f32, to: f32| &db[(1000.0 * from) as usize..(1000.0 * to) as usize];
        let each = row.map(|row| most(at(row - 0.01, row + 0.06)));
        assert!(each[1..].iter().all(|db| (1.5..8.0).contains(&(each[0] - db))), "{each:?}");
        let pauses: Vec<f32> = row[1..].iter().map(|row| at(row - 0.05, row + 0.01).iter().copied().fold(f32::MAX, f32::min)).collect();
        assert!(pauses.iter().zip(&each).all(|(pause, db)| *pause < db - 12.0), "{pauses:?} {each:?}");
    }

    /// A bang is generated only if the title's sound of it is not found within 0.1 s, or not analysed.
    #[test]
    fn what_is_not_found_is_generated() {
        let one = || vec![(0.1, BANK, bang(0.2), 0.8, true)];
        let (_, told) = felt_of(0.6, one(), Some(0.1), 1.0);
        assert!(told.is_some_and(|told| told.contains(" 0 bangs") && told.ends_with("and 1 as they sound")));
        let (all, told) = felt_of(0.6, vec![], Some(0.1), 1.0);
        let begins = all.iter().position(|x| x.abs() > 0.05).unwrap() as f32 / RATE;
        assert!((0.185..0.215).contains(&begins) && told.is_some_and(|told| told.contains(" 1 bangs") && told.ends_with("and 0 as they sound")), "{begins}");
        assert!(felt_of(0.6, one(), Some(0.1), 0.0).0.iter().all(|x| *x == 0.0));
    }
}
