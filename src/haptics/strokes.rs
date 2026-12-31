//! The strokes of a pump and of a bolt in the grips, after a shot.
//!
//! The title has a sound for each stroke: one to four clicks of 5 ms at 200 Hz, 24 ms apart, each stronger than the previous
//! one. The shell of the controller hardly moves with them, not even with those of a pump, which use the whole range of the
//! actuators: 0.7 and 1.8 m/s², compared to 6.5 m/s² for the shot. Here the last click of each stroke is replaced by a push
//! of the shell with a metallic click at its peak, where the part reaches its stop: backwards with the first stroke, and
//! forwards, stronger, with the second one. The hand that works the gun has the larger share, the left one for a pump and
//! the right one for a bolt. A bolt has a third stroke, on the right side only, as it locks.
//!
//! Levels in the title's mix: a pump from 0.04 to 0.13; a bolt 0.03 for the first stroke, a series from 0.004 to 0.045 for the
//! second one, and one from 0.007 to 0.13 for its lock. The peak level of a sound is therefore not known at its beginning.
//!
//! Measured in the title's mix, after the round: the strokes of a pump at 390 to 460 and at 530 to 620 ms; those of a bolt at
//! 400 to 610 and at 820 to 1300 ms, its lock at 1010 to 1490 ms. After the last round of a magazine there is none.
//! magic.rs has the strokes on the triggers.

use std::ops::Range;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};

use super::grain::Grains;
use super::heard::{Begun, Reader};
use super::kinds::Kind;
use super::rain::RATE;
use super::push::{Push, Pushes};
use super::recoil::{finger, micros, palm};
use super::LOUDER;

/// What the player works by hand after a round, before the gun can fire again.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum By {
    Pump,
    Bolt,
}

/// Range of time after a round (ms) within which the title's sounds of handling a gun are strokes.
const WITHIN: Range<u64> = 250..1500;
/// Level in the title's mix from which a click belongs to a stroke, and minimum interval between two strokes (ring positions).
const LEAST: f32 = 0.02;
const APART: u64 = 4320;
/// Time after which a sound that has not reached this level is discarded (ring positions).
const LATEST: u64 = 7200;
/// Interval between the clicks of a sound (ring positions). The first click of at least [`LEAST`] is the last but one of its
/// sound, or the only one: the push peaks one interval later.
const NEXT: u64 = 1152;
/// The title's sounds are muted for this range of time after that click (ring positions).
const HUSHED: Range<u64> = 640..2400;

/// A stroke: its push, with the level in the left and in the right hand (negative: forwards), and the click at its peak with
/// its level and its position between the hands. The levels are shares of the range of the actuators, and their sum stays
/// within it.
pub(super) struct Stroke {
    push: Push,
    hands: [f32; 2],
    click: f32,
    side: f32,
}
const fn stroke(push: Push, hands: [f32; 2], click: f32, side: f32) -> Stroke {
    Stroke { push, hands, click, side }
}

impl Stroke {
    /// Schedules it for its peak in `after` frames, or as soon as it can peak, with the strength `strong`. Returns when it peaks (frames).
    pub(super) fn strikes(&self, pushes: &mut Pushes, clicks: &mut Grains, after: i32, strong: f32) -> i32 {
        let after = after.max(self.push.lead());
        if strong > 0.0 {
            pushes.put(self.push, after, self.hands.map(|hand| (hand * strong).clamp(-1.0, 1.0)));
            clicks.click(after as f32 / RATE - SOONER, CLICK, (self.click * strong).min(1.0), self.side, self.hands[0] > 0.0);
        }
        after
    }
}
/// The strokes back and forward, and the lock of a bolt.
const PUMP: [Stroke; 2] = [stroke(Push::Sharp, [0.50, 0.28], 0.25, -0.45), stroke(Push::Heavy, [-0.70, -0.40], 0.30, -0.45)];
const BOLT: [Stroke; 3] = [stroke(Push::Sharp, [0.32, 0.62], 0.26, 0.45), stroke(Push::Heavy, [-0.42, -0.82], 0.36, 0.45), stroke(Push::Sharp, [-0.30, -0.74], 0.60, 0.80)];
/// Those of a gun that is worked outside of a reload (rack.rs): back in the left hand, forward in the right one. Without a shot before them they have
/// the level of the clicks of a reload (reload.rs): 31 and 34 dB above the perception threshold (felt.rs).
pub(super) const RACK: [Stroke; 2] = [stroke(Push::Sharp, [0.14, 0.08], 0.075, -0.45), stroke(Push::Heavy, [-0.095, -0.19], 0.095, 0.45)];
/// A sound whose level in the left hand is a smaller share than this of the one in the right hand is the lock of a bolt.
const LOCKS: f32 = 0.25;
/// Frequency of the click (Hz), and its lead time to its own peak (s).
const CLICK: f32 = 230.0;
const SOONER: f32 = 0.001;
/// Level of the title's remaining clicks for a stroke of a pump. Those of a bolt are fainter and stay as they are.
const EDGE: f32 = 0.25;

/// The player's last round, if a stroke follows it: its time (µs, see [`micros`], upper bits) and what is worked (lowest
/// bit: 1 a bolt). 0: none. And the hash of its gun.
static LAST: AtomicU64 = AtomicU64::new(0);
static GUN: AtomicU32 = AtomicU32::new(0);
/// Number of strokes so far, and the time at which the push of the last one peaks in the hands (µs, see [`micros`]).
static GIVEN: AtomicU32 = AtomicU32::new(0);
static PEAKS: AtomicU64 = AtomicU64::new(0);
/// Range of ring positions for which the title's sounds of handling a gun are muted.
static MUTED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// For the triggers: the number of strokes so far.
pub(crate) fn given() -> u32 {
    GIVEN.load(Acquire)
}

/// Time until the triggers have to be told of the last stroke (ms), so that they move at the peak of its push.
pub(crate) fn behind() -> u16 {
    let at = PEAKS.load(Relaxed).saturating_sub(finger());
    (at.saturating_sub(micros()) / 1000).min(80) as u16
}

/// Called by the script in the frame in which the gun `hash` in the player's hand fires a round.
pub(crate) fn round(hash: u32, by: Option<By>) {
    GUN.store(hash, Relaxed);
    LAST.store(by.map_or(0, |by| micros() << 1 | u64::from(by == By::Bolt)), Relaxed);
}

/// Whether a sound that begins `ms` after a round can be a stroke. In slow motion the gun is worked more slowly.
pub(crate) fn within(ms: u64) -> bool {
    WITHIN.contains(&(ms * u64::from(crate::pace::gun().clamp(10, 100)) / 100))
}

/// The round that is followed by strokes at the time `now` (µs), and what is worked.
fn worked(now: u64) -> Option<(u64, By)> {
    let last = LAST.load(Relaxed);
    let by = if last & 1 == 0 { By::Pump } else { By::Bolt };
    let works = last != 0 && within(now.saturating_sub(last >> 1) / 1000) && !crate::ammo::loading() && !crate::title::driving();
    // Not after a change of the weapon.
    (works && crate::title::gun().0 == GUN.load(Relaxed)).then_some((last, by))
}

/// For reload.rs and rack.rs: whether a stroke can follow at this moment.
pub(super) fn works() -> bool {
    worked(micros()).is_some()
}

/// The configured strength of handling a gun: 1 is 100%, 0 is off.
fn strength() -> f32 {
    crate::settings::haptics_shares()[Kind::Handling as usize]
}

/// For kinds.rs, in each frame of a sound of the title that starts at the ring position `at`: its additional gain.
pub(super) fn share(kind: Kind, at: u64) -> f32 {
    let [from, to] = MUTED.each_ref().map(|p| p.load(Relaxed));
    if kind == Kind::Handling && (from..to).contains(&at) { 0.0 } else { 1.0 }
}

/// For level.rs, when a sound of the title begins: its additional gain.
pub(super) fn edge(kind: Kind) -> f32 {
    let pumps = kind == Kind::Handling && super::is_new() && worked(micros()).is_some_and(|(_, by)| by == By::Pump);
    if pumps { EDGE } else { 1.0 }
}

/// Source of the effect, used on the audio thread.
pub(super) struct Strokes {
    reader: Reader,
    /// Sounds that have not reached [`LEAST`] yet.
    waits: Vec<Begun>,
    pushes: Pushes,
    clicks: Grains,
    /// The round to which the strokes belong, their number so far, and the ring position of the last one.
    round: u64,
    nth: usize,
    last: u64,
}

impl Strokes {
    pub(super) fn new() -> Self {
        Self { reader: Reader::new(), waits: Vec::with_capacity(8), pushes: Pushes::new(), clicks: Grains::new(1), round: 0, nth: 0, last: 0 }
    }

    /// Called before each block, which starts at the ring position `from`. `on`: whether the feel is "clear".
    pub(super) fn turn(&mut self, from: u64, on: bool) {
        if on {
            self.step(from, micros(), strength());
        }
    }

    /// `strong`: configured strength; at 0 the strokes are still detected, for the triggers.
    fn step(&mut self, from: u64, now: u64, strong: f32) {
        let new = self.reader.by_ref().filter(|b| b.kind == Kind::Handling);
        let Some((round, by)) = worked(now) else {
            new.for_each(drop);
            self.waits.clear();
            return;
        };
        if round != self.round {
            (self.round, self.nth, self.last) = (round, 0, 0);
            self.waits.clear();
        }
        self.waits.extend(new);
        let mut found = None;
        self.waits.retain(|sound| {
            let loud = sound.loud();
            if loud[0].max(loud[1]) < LEAST {
                return from.saturating_sub(sound.at) < LATEST;
            }
            let at = sound.grew();
            if found.is_none() && (self.last == 0 || at >= self.last + APART) {
                found = Some((*sound, loud, at));
            }
            false
        });
        let Some((sound, loud, at)) = found else { return };
        self.last = at.max(1);
        if by == By::Bolt && loud[0] < LOCKS * loud[1] {
            self.nth = 2;
        }
        let strokes: &[Stroke] = if by == By::Pump { &PUMP } else { &BOLT };
        let Some(stroke) = strokes.get(self.nth) else { return };
        // Half a frame of the title's mixer is added: the click lies somewhere within the frame.
        let peak = at + NEXT + super::FRAME as u64 / 2;
        let after = stroke.strikes(&mut self.pushes, &mut self.clicks, i32::try_from(peak.saturating_sub(from)).unwrap_or(0), strong);
        if strong > 0.0 {
            MUTED[0].store(at + HUSHED.start, Relaxed);
            MUTED[1].store(at + HUSHED.end, Relaxed);
        }
        PEAKS.store(now + (f64::from(after) / f64::from(RATE) * 1e6) as u64 + palm(), Relaxed);
        GIVEN.fetch_add(1, Release);
        self.tell(by, &sound, loud, (now - (round >> 1)) / 1000, after);
        self.nth += 1;
    }

    /// Diagnostic builds: logs the strokes and the sounds by which they were detected.
    fn tell(&self, by: By, sound: &Begun, loud: [f32; 2], ms: u64, after: i32) {
        static LINES: AtomicU32 = AtomicU32::new(0);
        if super::measure::ON && LINES.fetch_add(1, Relaxed) < 120 {
            tracing::info!("TEST stroke {} of a {by:?}: {ms} ms after the round, {:?} no {}, {:.3}/{:.3} (at first {:.3}/{:.3}) at {:.0} Hz, the push peaks in {:.0} ms", self.nth + 1, sound.what, sound.wave, loud[0], loud[1], sound.loud[0], sound.loud[1], sound.hz, after as f32 / 48.0);
        }
    }

    /// Adds the effect to a block, and returns its level now or soon (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        let loud = self.pushes.loudest() / LOUDER;
        self.pushes.add(to, 1.0 / LOUDER);
        self.clicks.add(to, 1.0 / LOUDER);
        loud
    }
}

#[cfg(test)]
mod tests {
    use super::super::heard::{self, What};
    use super::super::push::tests::played;
    use super::super::{FRAME, tests::one};
    use super::*;

    const BLOCK: usize = 240;
    /// What the mixer is ahead of the start of a block (frames).
    const AHEAD: u64 = 300;

    /// A sound of the title: its clicks, each with its time after the round (ms) and its level in both hands.
    type Sound<'a> = &'a [(u64, [f32; 2])];
    /// The strokes of a pump and of a bolt in the title's mix.
    const PUMPS: [Sound; 2] = [&[(404, [0.041, 0.041]), (428, [0.041, 0.117])], &[(536, [0.047, 0.117]), (560, [0.133, 0.115])]];
    const BOLTS: [Sound; 3] = [
        &[(480, [0.029, 0.029])],
        &[(836, [0.004, 0.004]), (860, [0.017, 0.017]), (884, [0.036, 0.036]), (908, [0.045, 0.045])],
        &[(1085, [0.0, 0.007]), (1109, [0.0, 0.075]), (1133, [0.0, 0.133])],
    ];

    /// A click of the title, 5 ms at 200 Hz with its peak at the time 0.
    fn click(ms: f64) -> f32 {
        let part = (ms / 5.0).abs();
        if part < 0.5 { ((std::f64::consts::TAU * 0.2 * ms).cos() * (std::f64::consts::PI * part).cos()) as f32 } else { 0.0 }
    }

    /// The title's sounds after a round of a gun with `by`, and the actuators (at 100% overall strength): first the effect, then
    /// the title's own signal.
    fn felt(by: Option<By>, sounds: &[Sound], strong: f32) -> [Vec<[f32; 2]>; 2] {
        // Far enough from the positions of other tests, and different in each run, as the sources are shared.
        static FROM: AtomicU64 = AtomicU64::new(40_000_000_000);
        let first = FROM.fetch_add(10_000_000, Relaxed);
        let (mut strokes, mut own, mut title) = (Strokes::new(), vec![], vec![[0.0; 2]; 96_000]);
        round(crate::title::gun().0, by);
        let (began, mut mixed) = (LAST.load(Relaxed) >> 1, 0u64);
        for n in 0..(96_000 / BLOCK) as u64 {
            let from = n * BLOCK as u64;
            while mixed < from + AHEAD {
                for (id, clicks) in (950..).zip(sounds) {
                    let place = |i: u64| i as f64 / 48.0;
                    let (begins, ends) = (clicks[0].0 as f64 - 3.0, clicks[clicks.len() - 1].0 as f64 + 3.0);
                    if place(mixed + FRAME as u64) < begins || place(mixed) > ends {
                        continue;
                    }
                    let samples: [[f32; 2]; FRAME] = std::array::from_fn(|i| {
                        let ms = place(mixed + i as u64);
                        clicks.iter().fold([0.0; 2], |sum, (at, loud)| [0, 1].map(|hand| sum[hand] + loud[hand] * click(ms - *at as f64)))
                    });
                    let loud = [0, 1].map(|hand| samples.iter().fold(0.0f32, |top, x| top.max(x[hand].abs())));
                    let mut gain = 1.0;
                    heard::plays(id, What::Piece(0x0DD5_CAD2), n as u32 / 1000, loud, first + mixed, || {
                        gain = edge(Kind::Handling);
                        (Kind::Handling, 220.0)
                    });
                    let gain = 0.75 * share(Kind::Handling, first + mixed) * if by == Some(By::Pump) { EDGE } else { gain };
                    for (to, x) in title[mixed as usize..].iter_mut().zip(samples) {
                        *to = [0, 1].map(|hand| to[hand] + LOUDER * gain * x[hand]);
                    }
                }
                mixed += FRAME as u64;
            }
            let mut block = [[0.0; 2]; BLOCK];
            strokes.step(first + from, began + from * 1000 / 48, strong);
            strokes.add(&mut block);
            own.extend(block.map(|x| x.map(|x| x * LOUDER)));
        }
        LAST.store(0, Relaxed);
        MUTED.iter().for_each(|p| p.store(0, Relaxed));
        [own, title]
    }

    /// Time (ms) and direction of each push of the shell of more than 1 m/s²: its strongest acceleration, positive backwards;
    /// and the share of the left hand in the drive.
    fn pushes(of: &[[f32; 2]]) -> Vec<(u64, f64, f32)> {
        // Both hands hold the same shell.
        let shell = played(&of.iter().map(|x| 0.5 * (x[0] + x[1])).collect::<Vec<_>>());
        let mut all: Vec<(usize, f64)> = vec![];
        for (i, &x) in shell.iter().enumerate().filter(|(_, x)| x.abs() > 1.0) {
            match all.last_mut() {
                Some((at, top)) if i - *at < 2880 => if x.abs() > top.abs() { (*at, *top) = (i, x) },
                _ => all.push((i, x)),
            }
        }
        all.into_iter().map(|(at, x)| {
            let [left, right] = [0, 1].map(|i| of[at.saturating_sub(1200)..(at + 480).min(of.len())].iter().fold(0.0f32, |top, y| top.max(y[i].abs())));
            (at as u64 / 48, x, left / (left + right))
        }).collect()
    }

    /// Whether the pushes come at the last click of each sound, or one interval after a single one.
    fn in_time(all: &[(u64, f64, f32)], at: &[u64]) -> bool {
        all.len() == at.len() && all.iter().zip(at).all(|(push, at)| (at - 4..at + 10).contains(&push.0))
    }

    #[test]
    fn a_pump_goes_back_and_forward_in_the_left_hand() {
        let _one = one();
        let all = pushes(&felt(Some(By::Pump), &PUMPS, 1.0)[0]);
        println!("{all:.2?}");
        assert!(in_time(&all, &[428, 560]), "{all:?}");
        let [back, forward] = [all[0], all[1]];
        assert!((2.6..3.8).contains(&back.1) && (-5.6..-4.0).contains(&forward.1), "{all:?}");
        assert!(back.2 > 0.6 && forward.2 > 0.6, "{all:?}");
    }

    /// The series of a bolt begin far below the level of a stroke, and the first stroke is a single faint click.
    #[test]
    fn a_bolt_goes_back_and_forward_and_locks_in_the_right_hand() {
        let _one = one();
        let all = pushes(&felt(Some(By::Bolt), &BOLTS, 1.0)[0]);
        println!("{all:.2?}");
        assert!(in_time(&all, &[504, 908, 1133]), "{all:?}");
        assert!((3.2..4.4).contains(&all[0].1) && (-6.2..-5.0).contains(&all[1].1) && (-5.2..-4.0).contains(&all[2].1), "{all:?}");
        assert!(all.iter().all(|p| p.2 < 0.38) && all[2].2 < 0.31, "{all:?}");
        // The lock is recognized by its side, also if a stroke before it is missing.
        let less = pushes(&felt(Some(By::Bolt), &[BOLTS[0], BOLTS[2]], 1.0)[0]);
        assert!(in_time(&less, &[504, 1133]) && (less[1].1 - all[2].1).abs() < 0.3, "{less:?}");
    }

    /// For the triggers: one count for each stroke, also with the effect switched off, and the time of its push.
    #[test]
    fn each_stroke_is_reported_to_the_triggers() {
        let _one = one();
        for strong in [1.0, 0.0] {
            let was = given();
            felt(Some(By::Bolt), &BOLTS, strong);
            assert_eq!(given() - was, 3);
        }
        PEAKS.store(micros() + finger() + 40_000, Relaxed);
        assert!((38..=40).contains(&behind()), "{}", behind());
        PEAKS.store(micros(), Relaxed);
        assert_eq!(behind(), 0);
    }

    /// No push after a change of the weapon.
    #[test]
    fn the_next_weapon_is_drawn_without_a_stroke() {
        let _one = one();
        let now = micros();
        round(crate::title::gun().0, Some(By::Pump));
        assert!(worked(now + 500_000).is_some());
        GUN.store(crate::title::gun().0 ^ 1, Relaxed);
        assert!(worked(now + 500_000).is_none());
        round(0, None);
    }

    /// No push for a gun that is not worked by hand, for a sound that stays faint, for a second sound within a stroke, before
    /// and after the time of the strokes, and with the effect switched off.
    #[test]
    fn nothing_else_is_a_stroke() {
        let _one = one();
        let pushes = |by, sounds: &[Sound], strong| pushes(&felt(by, sounds, strong)[0]).len();
        assert_eq!(pushes(None, &PUMPS, 1.0), 0);
        assert_eq!(pushes(Some(By::Pump), &PUMPS, 0.0), 0);
        assert_eq!(pushes(Some(By::Pump), &[&[(100, [0.1; 2])], &[(420, [0.015; 2]), (444, [0.018; 2])], &[(1600, [0.1; 2])]], 1.0), 0);
        assert_eq!(pushes(Some(By::Pump), &[PUMPS[0], &[(440, [0.1; 2])], PUMPS[1]], 1.0), 2);
        assert_eq!(pushes(Some(By::Pump), &[PUMPS[0], PUMPS[1], &[(800, [0.1; 2])]], 1.0), 2, "a pump has two");
    }

    /// The strength follows the option for handling a gun and stays within the range of the actuators.
    #[test]
    fn the_configured_strength_applies() {
        let _one = one();
        let top = |strong: f32| felt(Some(By::Pump), &PUMPS, strong)[0].iter().flatten().fold(0.0f32, |top, x| top.max(x.abs()));
        let [half, whole, most] = [0.5, 1.0, 3.0].map(top);
        assert!((whole / half - 2.0).abs() < 0.05 && (0.9..=1.05).contains(&whole) && most <= 2.0, "{half} {whole} {most}");
        assert_eq!(strength(), 1.0, "as configured by default");
    }

    /// At the actuators: the title's remaining clicks and the pushes. The sum stays within the range, and the shell moves much
    /// more than with the title's clicks alone. The last click of each stroke is that of the push only.
    #[test]
    fn the_shell_moves_with_the_strokes() {
        use super::super::{Set, shape::Shape};
        let _one = one();
        let out = |all: Vec<[f32; 2]>| {
            let (mut shape, mut out) = (Shape::new(), all);
            out.iter_mut().for_each(|x| *x = x.map(|x| x / LOUDER));
            out.chunks_mut(BLOCK).for_each(|block| shape.step(block, [0.0; 2], Set { gain: LOUDER, rumble: 0.0 }));
            out
        };
        let top = |of: &[[f32; 2]], ms: u64| {
            let shell = played(&of.iter().map(|x| 0.5 * (x[0] + x[1])).collect::<Vec<_>>());
            shell[48 * ms as usize - 960..48 * (ms as usize + 60)].iter().fold(0.0f64, |top, x| top.max(x.abs()))
        };
        for (by, sounds, at, least) in [(By::Pump, &PUMPS[..], &[428, 560][..], 3.0), (By::Bolt, &BOLTS[..], &[504, 908, 1133], 2.0)] {
            let ([own, title], [_, alone]) = (felt(Some(by), sounds, 1.0), felt(None, sounds, 1.0));
            for (ms, sound) in at.iter().zip(sounds) {
                let last = &title[48 * *ms as usize - 240..48 * *ms as usize + 960];
                assert!(sound.len() == 1 || last.iter().flatten().all(|x| *x == 0.0), "{by:?}: the title's last click remains at {ms} ms");
            }
            let (all, alone) = (out(own.iter().zip(&title).map(|(a, b)| [a[0] + b[0], a[1] + b[1]]).collect()), out(alone));
            let peak = all.iter().flatten().fold(0.0f32, |top, x| top.max(x.abs()));
            let moves: Vec<_> = at.iter().map(|ms| [top(&all, *ms), top(&alone, *ms)]).collect();
            println!("{by:?}: peak {peak:.2}, shell with and without the pushes {moves:.1?}");
            assert!(peak <= 1.0 && moves.iter().all(|[own, alone]| *own > least && own > &(1.6 * alone) && *own < 5.6), "{by:?}: {peak} {moves:?}");
        }
    }

    /// The title's first click is reduced for the strokes of a pump alone.
    #[test]
    fn the_titles_click_makes_room_for_the_push() {
        let _one = one();
        assert_eq!(edge(Kind::Handling), 1.0);
        for (by, gain) in [(By::Pump, EDGE), (By::Bolt, 1.0)] {
            round(crate::title::gun().0, Some(by));
            assert_eq!(edge(Kind::Handling), 1.0, "too early for a stroke");
            LAST.store((micros().saturating_sub(500_000)).max(1) << 1 | u64::from(by == By::Bolt), Relaxed);
            if micros() > 600_000 {
                assert_eq!((edge(Kind::Handling), edge(Kind::Doors)), (gain, 1.0), "{by:?}");
            }
        }
        round(0, None);
        assert_eq!(edge(Kind::Handling), 1.0);
        MUTED.iter().zip([500, 600]).for_each(|(to, x)| to.store(x, Relaxed));
        assert_eq!([share(Kind::Handling, 499), share(Kind::Handling, 500), share(Kind::Handling, 600), share(Kind::Doors, 550)], [1.0, 0.0, 1.0, 1.0]);
        MUTED.iter().for_each(|p| p.store(0, Relaxed));
    }
}
