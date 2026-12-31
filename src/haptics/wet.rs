//! The water that the player moves on foot, by the title's own sounds of it: the splash of a step into a puddle, and the water that a
//! leg pushes aside. The sounds themselves are rendered (waves.rs), at the level at which the title plays them.
//!
//! The title plays the same sounds for everybody. The script reports when a foot or a leg of the player meets the water, and a sound
//! that begins around that time is the player's. As long as such sounds are found, the splashes of tread.rs are left out; the contact of
//! the sole remains.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use super::heard::What;
use super::waves::{self, Began, Sounds};
use super::{RING, measure, scenes};

/// All sounds of water around a person.
const SOUNDS: What = What::Bank(50);
/// Level of the actuators for a sound at full scale.
const LEVEL: f32 = 4.0;
/// Share of the other hand.
const OTHER: f32 = 0.45;

/// Whether the sounds are analysed now.
static LISTENS: AtomicBool = AtomicBool::new(false);

pub(super) fn listens() -> bool {
    LISTENS.load(Relaxed)
}

/// For waves.rs: whether the samples of this sound are needed.
pub(super) fn wants(what: What) -> bool {
    what == SOUNDS && listens()
}

/// How a part of the player meets the water, and the times (frames of the ring) by which a sound of it can begin before and after that:
/// the sound of a leg that wades begins at any time of its way.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Way {
    Step,
    Wade,
}
impl Way {
    fn around(self) -> [u64; 2] {
        match self {
            Way::Step => [4800, 7200],
            Way::Wade => [7200, 28_800],
        }
    }
}
/// Number of events that are kept, and of sounds that are rendered at once.
const MEETS: usize = 6;
const VOICES: usize = 16;

#[derive(Clone, Copy)]
struct Meet {
    at: u64,
    way: Way,
    right: bool,
    /// A sound has been found for it. `told`: that has already been taken into account.
    heard: bool,
    told: bool,
}

pub(super) struct Wet {
    pieces: waves::Reader,
    sounds: Sounds,
    meets: [Option<Meet>; MEETS],
    next: usize,
    /// How sure it is that the title has such sounds, for each [`Way`]: 0 not at all, 2 the last event had one.
    sure: [u8; 2],
}

/// The share in each hand if a sound belongs to one of the events: to the one that is the closest in time.
fn whose(meets: &mut [Option<Meet>; MEETS], sure: &mut [u8; 2], sound: &Began) -> Option<[f32; 2]> {
    let near = |m: &Meet| (m.at.saturating_sub(m.way.around()[0])..=m.at + m.way.around()[1]).contains(&sound.at);
    let meet = meets.iter_mut().flatten().filter(|m| near(m)).min_by_key(|m| m.at.abs_diff(sound.at))?;
    (meet.heard, sure[meet.way as usize]) = (true, 2);
    if measure::ON {
        tracing::info!("TEST water: no {}, {:+.0} ms from the {} of the {} side", sound.wave, (sound.at as f32 - meet.at as f32) / 48.0, if meet.way == Way::Step { "step" } else { "way" }, if meet.right { "right" } else { "left" });
    }
    Some(if meet.right { [OTHER, 1.0] } else { [1.0, OTHER] })
}

impl Wet {
    pub(super) fn new() -> Self {
        LISTENS.store(false, Relaxed);
        Self { pieces: waves::Reader::new(), sounds: Sounds::new(waves::WATER, VOICES), meets: [None; MEETS], next: 0, sure: [0; 2] }
    }

    /// Whether the title's sounds give the splashes, so that no others are needed.
    pub(super) fn found(&self, way: Way) -> bool {
        self.sure[way as usize] > 0
    }

    /// Called before each block of `frames`, whose first sample is frame `from` of the title's mixer. `strong`: the configured strength;
    /// 0 if it is off, in a cutscene and in a vehicle.
    pub(super) fn hears(&mut self, from: u64, frames: usize, strong: f32) {
        let on = strong > 0.0;
        let was = LISTENS.swap(on, Relaxed);
        if was != on {
            (self.pieces, self.meets, self.sure) = (waves::Reader::new(), [None; MEETS], [0; 2]);
        } else if !on {
            // They have faded out in the last block.
            return self.sounds.stops();
        }
        for piece in self.pieces.by_ref().filter(|piece| piece.what == SOUNDS) {
            self.sounds.takes(&piece);
        }
        let Self { sounds, meets, sure, .. } = self;
        sounds.turn(from + scenes::sooner(), frames, |sound| if on { whose(meets, sure, sound) } else { None }, [LEVEL * strong; 2]);
        // An event that is over has had a sound, or not.
        let now = RING.got();
        for meet in self.meets.iter_mut().flatten().filter(|m| !m.told && m.at + m.way.around()[1] < now) {
            meet.told = true;
            let sure = &mut self.sure[meet.way as usize];
            *sure = if meet.heard { 2 } else { sure.saturating_sub(1) };
        }
    }

    /// A foot or a leg of the player meets the water in `after` frames.
    pub(super) fn meets(&mut self, way: Way, right: bool, after: u64) {
        if listens() {
            self.meets[self.next % MEETS] = Some(Meet { at: RING.got() + after, way, right, heard: false, told: false });
            self.next += 1;
        }
    }

    /// Adds the haptics to a part of the block, `gain` times as loud as at the level of the title's mix, and returns the highest level.
    pub(super) fn add(&mut self, to: &mut [[f32; 2]], gain: f32) -> f32 {
        self.sounds.add(to, gain);
        self.sounds.level() * gain
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::{self, tests::{Player, title}};
    use super::super::felt::levels;
    use super::super::rain::RATE;
    use super::super::{FRAME, LOUDER, latency};
    use super::*;

    /// A splash: noise that rises within 8 ms and decays within `long`.
    fn splash(long: f32) -> Vec<f32> {
        let mut dice = 7u32;
        (0..(long * RATE) as usize)
            .map(|i| {
                dice = dice.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let (t, x) = (i as f32 / RATE, (dice >> 16) as f32 / 32768.0 - 1.0);
                x * (t / 0.008).min(1.0) * (-4.0 * t / long).exp()
            })
            .collect()
    }

    /// An event: when it is reported (s), after how long the water is met (s), how, and whether at the right side.
    type Met = (f32, f32, Way, bool);

    /// The haptics for these sounds (when each begins, its bank, its level) and events, at the scale of the actuators.
    fn plays(delay: f32, sounds: &[(f32, u32, f32)], met: &[Met], seconds: f32, mut each: impl FnMut(f32, &Wet)) -> Vec<[f32; 2]> {
        let _title = title();
        latency::reset(delay);
        let mut wet = Wet::new();
        for _ in 0..40 {
            ahead::frame([0, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
        }
        wet.hears(RING.got(), 480, 1.0);
        let mut sounds: Vec<_> = sounds.iter().enumerate().map(|(i, &(at, bank, gain))| (at, Player::one(20 + i as u16, What::Bank(bank), splash(0.22)), gain)).collect();
        let (from, mut fed, mut all, mut met) = (RING.got(), RING.got(), Vec::new(), met.iter().peekable());
        while RING.got() < from + (seconds * RATE) as u64 {
            let at = RING.got();
            let t = (at - from) as f32 / RATE;
            for (begins, player, gain) in &mut sounds {
                if t >= *begins {
                    player.frame([*gain, 0.8 * *gain]);
                }
            }
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            // The sound's thread is 9 ms behind the mixer.
            while fed + 480 + 432 <= at + FRAME as u64 {
                while let Some((_, after, way, right)) = met.next_if(|m| m.0 <= t) {
                    wet.meets(*way, *right, (after * RATE) as u64);
                }
                let mut block = [[0.0; 2]; 480];
                wet.hears(fed, 480, 1.0);
                wet.add(&mut block, 1.0);
                each(t, &wet);
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
                fed += 480;
            }
        }
        wet.hears(fed, 480, 0.0);
        assert!(!listens());
        ahead::frame([0, 0, 0], true);
        latency::reset(0.0);
        all
    }

    fn db(all: &[[f32; 2]], hand: usize) -> Vec<f32> {
        levels(&all.iter().map(|x| x[hand]).collect::<Vec<_>>(), 3)
    }

    #[test]
    fn a_step_has_the_splash_of_the_title() {
        // Five steps, right and left in turn. The sound of each begins 25 ms after the foot has met the water.
        let steps: Vec<f32> = (0..5).map(|i| 0.3 + 0.4 * i as f32).collect();
        let met: Vec<Met> = steps.iter().enumerate().map(|(i, at)| (at - 0.05, 0.05, Way::Step, i % 2 == 0)).collect();
        let sounds: Vec<_> = steps.iter().map(|at| (at + 0.025, 50, 0.12)).collect();
        for delay in [31.0, 72.0] {
            let mut found = Vec::new();
            let all = plays(delay, &sounds, &met, 2.4, |t, wet| if wet.found(Way::Step) && found.is_empty() { found.push(t) } else { assert!(!wet.found(Way::Wade)) });
            assert!(found.len() == 1 && (0.3..0.36).contains(&found[0]), "{found:?}");
            let hands = [db(&all, 0), db(&all, 1)];
            for (i, at) in steps.iter().enumerate() {
                let ms = |s: f32| ((at + s) * 1000.0) as usize;
                let of = |hand: usize, from: f32, to: f32| hands[hand][ms(from)..ms(to)].iter().copied().fold(f32::MIN, f32::max);
                let (own, other) = (usize::from(i % 2 == 0), usize::from(i % 2 == 1));
                let (top, less, before, after) = (of(own, 0.0, 0.2), of(other, 0.0, 0.2), of(own, -0.09, -0.02), of(own, 0.24, 0.28));
                println!("step {i}: {top:.1} dB, the other hand {less:.1}, before it {before:.1}, after it {after:.1}");
                assert!((22.0..34.0).contains(&top) && (3.0..10.5).contains(&(top - less)) && before < 8.0 && after < 12.0, "{i}: {top} {less} {before} {after}");
            }
        }
    }

    #[test]
    fn the_sound_of_another_ped_is_not_felt() {
        // One at a time without an event, another bank at a time with one, and one that begins long after a step.
        let met = [(0.75, 0.05, Way::Step, true), (1.45, 0.05, Way::Step, false)];
        let all = plays(31.0, &[(0.2, 50, 0.12), (0.81, 52, 0.12), (1.8, 50, 0.12)], &met, 2.4, |_, wet| assert!(!wet.found(Way::Step)));
        assert!(all.iter().all(|x| *x == [0.0; 2]));
    }

    #[test]
    fn an_event_can_be_reported_after_its_sound_has_begun() {
        // By 60 ms; and a leg that wades: its sound begins in the middle of its way.
        let all = plays(31.0, &[(0.3, 50, 0.12), (1.2, 50, 0.12)], &[(0.36, 0.0, Way::Step, true), (0.8, 0.02, Way::Wade, false)], 1.8, |_, _| {});
        let [left, right] = [db(&all, 0), db(&all, 1)];
        let top = |of: &[f32]| of.iter().copied().fold(f32::MIN, f32::max);
        let [step, wade] = [top(&right[300..500]), top(&left[1150..1400])];
        println!("reported late: {step:.1} dB; wading {wade:.1} dB");
        assert!((18.0..34.0).contains(&step) && (22.0..34.0).contains(&wade), "{step} {wade}");
    }

    /// The level follows that of the title's sound.
    #[test]
    fn a_quiet_splash_is_weak() {
        let of = |gain: f32| {
            let all = plays(31.0, &[(0.3, 50, gain)], &[(0.28, 0.0, Way::Step, true)], 0.8, |_, _| {});
            db(&all, 1).iter().copied().fold(f32::MIN, f32::max)
        };
        let [loud, half] = [of(0.12), of(0.06)];
        assert!((5.0..7.0).contains(&(loud - half)), "{loud} {half}");
    }
}
