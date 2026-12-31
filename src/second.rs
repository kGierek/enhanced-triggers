//! Second stage of L2 with a gun in hand: Focus.
//!
//! L2 has a wall on its way ([`Wall`]). Up to it the player aims. Pulled through it, L2 starts Focus, and eased again, it ends it. While Focus
//! lasts, L2 pushes back harder the less of it is left, and is thrown out to the wall as it runs out.
//!
//! The title aims from a certain position of L2 on, which differs between launchers and can be behind that wall. It therefore receives L2
//! as fully pressed from a quarter of the travel on. It has no input of its own for Focus on L2: it receives L3 and R3 together, which is
//! the player's own combination for it. Both are only possible while the controller's reports pass through this mod ([`can_tell`]).
//!
//! A finger that eases L2 hardly stops at the wall: it moves on to the end within 50 ms. As L2 ends Focus, the player therefore keeps aiming for a
//! moment ([`KEEPS`]) in which L2 can be pulled up to the wall again, unless another button is pressed. And the title does not start Focus with every
//! press of the combination, so that it is pressed once more if nothing has happened.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::pad::{A, B, L1, L3, R3, X, Y};
use crate::trigger::Trigger;

/// The wall: L2 resists from the first zone on and gives way in the second one, and with which strength (1 to 8).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Wall {
    from: u8,
    to: u8,
    hard: u8,
}

impl Wall {
    /// `at`: 0 for a wall at 30% of the travel, to 4 for one at 70%; `level`: 0 light to 3 extra firm.
    fn new((at, level): (u8, u8)) -> Self {
        let from = 2 + at.min(4);
        Self { from, to: from + 2, hard: 2 + 2 * level.min(3) }
    }

    fn trigger(self) -> Trigger {
        Trigger::Weapon { start: self.from, end: self.to, strength: self.hard }
    }

    /// Positions of L2 (0 to 255). From the first one on it is reported as fully pressed, below the second one no more; from the third one on it is
    /// through the wall, and below the last one it has been eased. In Focus it pushes back only behind that last position ([`Stage::effect`]), so that it
    /// does not end Focus by itself.
    fn marks(self) -> [u8; 4] {
        let at = |zone: u8| (51 * u16::from(zone) / 2) as u8;
        let aims = (at(self.from) - 6).min(64);
        [aims, aims - 19, (at(self.to) + 47).min(238), at(self.to) - 8]
    }
}

/// For how long the combination is pressed, and the shortest time from its release to the next one (ms).
const PRESS: u64 = 150;
const APART: u64 = 120;
/// After this time without Focus it is pressed a second time; for how long the start of Focus is waited for in all, and how long its end may take
/// to be recognized (ms).
const AGAIN: u64 = 450;
const STARTS: u64 = 1000;
const ENDS: u64 = 500;
/// For so long after L2 has ended Focus the player keeps aiming, wherever L2 is; and for so long the wall does not push it out (ms).
const KEEPS: u64 = 500;
const RESTS: u64 = 300;
/// For so long L2 is thrown out as Focus runs out (ms).
const THROWS: u64 = 180;
/// Share of Focus that counts as left until it is known (percent).
const USUAL: u8 = 80;
/// The effects thread reports at least this often that L2 has this function (ms).
const STALE: u64 = 300;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    /// L2 is in front of the wall.
    Aims,
    /// It is through it, and Focus is expected to start since that time (ms); whether the combination has been pressed a second time.
    Asks(u64, bool),
    /// Focus is active; whether L2 has started it.
    Focus(bool),
    /// Focus has ended, or has not started, at that time (ms), and L2 is still pressed.
    Over(u64),
}

struct Stage {
    phase: Phase,
    wall: Wall,
    /// The last position of L2; and it is reported as fully pressed.
    l2: u8,
    full: bool,
    /// How much of Focus was left when that was last known, in percent.
    left: u8,
    /// L2 has started the Focus that is active, or that is about to end.
    own: bool,
    /// Until when the combination is pressed; the time at which L2 has last ended Focus; and until when the player keeps aiming after that (ms; 0:
    /// never).
    press: u64,
    ended: u64,
    keeps: u64,
}

impl Stage {
    const NEW: Self = Self { phase: Phase::Aims, wall: Wall { from: 4, to: 6, hard: 8 }, l2: 0, full: false, left: USUAL, own: false, press: 0, ended: 0, keeps: 0 };

    /// One report of the controller at `ms` with L2 at `l2`. `focus`: whether Focus is active; `others`: another button is pressed that ends an aim.
    /// Returns the position of L2 for the title, and whether the combination is pressed.
    fn step(&mut self, ms: u64, l2: u8, focus: bool, others: bool) -> (u8, bool) {
        let [aims, lets_go, through, eased] = self.wall.marks();
        self.l2 = l2;
        if others {
            self.keeps = 0;
        }
        // Focus that L2 has just ended may still count as active.
        let focus = focus && (self.ended == 0 || ms.saturating_sub(self.ended) >= ENDS);
        let free = ms >= self.press + APART;
        self.own &= focus || !matches!(self.phase, Phase::Aims) || ms.saturating_sub(self.ended) < ENDS;
        self.phase = match self.phase {
            // If the title has not ended the Focus that L2 has started, L2 can still end it.
            Phase::Aims if l2 >= through && focus => Phase::Focus(self.own),
            Phase::Aims if l2 >= through && free => {
                (self.press, self.left) = (ms + PRESS, USUAL);
                Phase::Asks(ms, false)
            }
            Phase::Asks(..) if focus => {
                self.own = true;
                Phase::Focus(true)
            }
            // Until then nothing is ended either: Focus could still start after that.
            Phase::Asks(since, _) if ms.saturating_sub(since) >= STARTS => Phase::Over(ms),
            Phase::Asks(since, false) if ms.saturating_sub(since) >= AGAIN && l2 >= eased && free => {
                self.press = ms + PRESS;
                Phase::Asks(since, true)
            }
            Phase::Focus(_) if !focus => Phase::Over(ms),
            Phase::Focus(false) if l2 < eased => Phase::Aims,
            Phase::Focus(true) if l2 < eased && free => {
                (self.press, self.ended, self.keeps) = (ms + PRESS, ms, if others { 0 } else { ms + KEEPS });
                Phase::Aims
            }
            Phase::Over(_) if l2 < eased => Phase::Aims,
            phase => phase,
        };
        self.full = l2 >= if self.full { lets_go } else { aims } || self.full && ms < self.keeps;
        (if self.full { u8::MAX } else { l2 }, ms < self.press)
    }

    /// The effect on L2. `left`: how much of Focus is left, in percent, if known.
    fn effect(&mut self, ms: u64, wall: Wall, left: Option<u8>) -> Trigger {
        self.left = left.unwrap_or(self.left);
        self.wall = wall;
        let Wall { from, to, hard } = wall;
        match self.phase {
            // The wall would push a finger behind it out of the aim.
            Phase::Aims if self.ended != 0 && ms.saturating_sub(self.ended) < RESTS && 2 * u16::from(self.l2) > 51 * u16::from(from) => Trigger::Off,
            Phase::Aims => wall.trigger(),
            Phase::Asks(..) => Trigger::Off,
            Phase::Focus(_) => Trigger::Feedback { position: to, strength: pushes(self.left, hard) },
            Phase::Over(since) if ms.saturating_sub(since) < THROWS => Trigger::Feedback { position: from, strength: (hard + 2).min(8) },
            Phase::Over(_) => Trigger::Off,
        }
    }
}

/// Resistance of L2 in Focus: light while most of it is left, and that of the wall (`hard`) at its end.
fn pushes(left: u8, hard: u8) -> u8 {
    let used = 1.0 - f32::from(left.min(100)) / 100.0;
    (1.0 + f32::from(hard - 1) * used * used).round() as u8
}

static STAGE: Mutex<Stage> = Mutex::new(Stage::NEW);
/// Until when L2 has this function (ms).
static UNTIL: AtomicU64 = AtomicU64::new(0);
static PRESSES: AtomicBool = AtomicBool::new(false);

fn ticks() -> u64 {
    // SAFETY: only reads the clock.
    unsafe { GetTickCount64() }
}

/// Whether the title can receive L2 and the combination from this mod.
pub(crate) fn can_tell() -> bool {
    crate::pad::layer_reads(500) && crate::sear::can_tell()
}

/// Called every few ms by the thread that sends to the controller, while a gun is in hand and the option is on. Returns the effect on L2.
pub(crate) fn effect() -> Trigger {
    let ms = ticks();
    UNTIL.store(ms + STALE, Relaxed);
    STAGE.lock().unwrap_or_else(|e| e.into_inner()).effect(ms, Wall::new(crate::settings::aim_focus_wall()), crate::focus::left().flatten())
}

/// The same thread, while L2 does not have this function.
pub(crate) fn rests() {
    UNTIL.store(0, Relaxed);
}

/// Processes L2 from one report of the controller before the title receives it; `buttons`: those that are pressed. Returns its position for the title
/// and the buttons to add.
pub(crate) fn on_report(l2: u8, buttons: u32) -> (u8, u32) {
    let ms = ticks();
    if ms >= UNTIL.load(Relaxed) && !PRESSES.load(Relaxed) {
        return (l2, 0);
    }
    let mut stage = STAGE.lock().unwrap_or_else(|e| e.into_inner());
    if ms >= UNTIL.load(Relaxed) {
        // The function has ended in the middle of a press: only that is completed.
        let presses = ms < stage.press;
        PRESSES.store(presses, Relaxed);
        if !presses {
            *stage = Stage { press: stage.press, ended: stage.ended, ..Stage::NEW };
        }
        return (l2, if presses { L3 | R3 } else { 0 });
    }
    let was = stage.phase;
    let (to, presses) = stage.step(ms, l2, crate::focus::left().is_some(), buttons & (A | B | X | Y | L1) != 0);
    PRESSES.store(presses, Relaxed);
    if crate::haptics::measure::ON && stage.phase != was {
        LAST.store((ms << 8) | u64::from(match stage.phase { Phase::Aims => 0, Phase::Asks(_, false) => 1, Phase::Focus(_) => 2, Phase::Over(_) => 3, Phase::Asks(_, true) => 4u8 }), Relaxed);
    }
    (to, if presses { L3 | R3 } else { 0 })
}

/// Diagnostic builds: the last change of the phase, for the log. The thread that reads the controller does not write files.
static LAST: AtomicU64 = AtomicU64::new(0);

/// Diagnostic builds: called by the script, logs each change of the phase.
pub(crate) fn logs() {
    static TOLD: AtomicU64 = AtomicU64::new(0);
    let last = LAST.load(Relaxed);
    if last != 0 && TOLD.swap(last, Relaxed) != last {
        tracing::info!("TEST second stage: {}, focus left {:?}", ["aims", "through the wall, asks for Focus", "in Focus", "Focus is over", "asks for Focus again"][(last & 7) as usize], crate::focus::left());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WALL: Wall = Wall { from: 4, to: 6, hard: 8 };

    /// The title: the combination switches Focus after 120 ms, as long as there is some left; it lasts `most` ms at a time. It ignores the presses
    /// with the numbers in `deaf`.
    struct Title {
        on: bool,
        left: i64,
        held: bool,
        due: Option<u64>,
        deaf: &'static [usize],
        heard: usize,
    }

    /// One report: the value for the title, the combination, whether Focus is active, and the effect.
    type Look = (u8, bool, bool, Trigger);

    /// Runs L2 through `pulls` in reports every 4 ms, against this wall.
    fn runs_with(wall: Wall, ms: u64, most: i64, deaf: &'static [usize], others: impl Fn(u64) -> bool, pulls: impl Fn(u64) -> u8) -> Vec<Look> {
        let (mut stage, mut title) = (Stage::NEW, Title { on: false, left: most, held: false, due: None, deaf, heard: 0 });
        (0..ms / 4).map(|i| {
            let at = 1000 + 4 * i;
            let (l2, presses) = stage.step(at, pulls(4 * i), title.on, others(4 * i));
            if presses && !std::mem::replace(&mut title.held, presses) {
                title.heard += 1;
                title.due = (!title.deaf.contains(&title.heard)).then_some(at + 120);
            }
            title.held = presses;
            if title.due.is_some_and(|due| at >= due) {
                title.due = None;
                title.on = !title.on && title.left > 0;
            }
            if title.on {
                title.left -= 4;
                title.on = title.left > 0;
            }
            let left = (100 * title.left / most.max(1)).clamp(0, 100) as u8;
            (l2, presses, title.on, stage.effect(at, wall, title.on.then_some(left)))
        }).collect()
    }

    fn runs(ms: u64, most: i64, pulls: impl Fn(u64) -> u8) -> Vec<Look> {
        runs_with(WALL, ms, most, &[], |_| false, pulls)
    }

    fn presses(all: &[Look]) -> usize {
        (1..all.len()).filter(|&i| all[i].1 && !all[i - 1].1).count()
    }

    #[test]
    fn half_of_l2_aims_and_the_rest_is_focus() {
        // Up to the wall for one second, through it for two, back to it.
        let all = runs(4500, 10_000, |ms| match ms { 0..200 => 0, 200..1200 => 100, 1200..3200 => 255, _ => 100 });
        assert_eq!((all[40].0, all[60].0, all[700].0, all[1000].0), (0, 255, 255, 255), "the title aims all the time");
        assert_eq!(presses(&all), 2, "once for the start and once for the end");
        let focus: Vec<usize> = (0..all.len()).filter(|&i| all[i].2).collect();
        assert!((1200..1400).contains(&(4 * focus[0])) && (3200..3400).contains(&(4 * focus[focus.len() - 1])), "{focus:?}");
        assert_eq!((all[250].3, all[1100].3), (WALL.trigger(), WALL.trigger()));
        assert!(matches!(all[600].3, Trigger::Feedback { position: 6, strength: 1..=2 }));
    }

    /// Wherever the wall is and however hard: a finger in front of it aims, one behind it is in Focus, and the pushes in Focus act only where they
    /// cannot end it.
    #[test]
    fn the_wall_can_be_moved() {
        for at in 0..5 {
            for level in 0..4 {
                let wall = Wall::new((at, level));
                let [aims, lets_go, through, eased] = wall.marks();
                let zone = |zone: u8| 25.5 * f32::from(zone);
                assert!(lets_go < aims && f32::from(aims) < zone(wall.from) && f32::from(through) > zone(wall.to) && through < 255, "{wall:?} {:?}", wall.marks());
                assert!(f32::from(eased) < zone(wall.to) && f32::from(eased) > zone(wall.from), "{wall:?} {:?}", wall.marks());
                let front = zone(wall.from) as u8 - 2;
                let all = runs_with(wall, 4000, 10_000, &[], |_| false, |ms| match ms { 0..200 => 0, 200..1000 => front, 1000..2500 => 255, _ => front });
                assert!(all[60..].iter().all(|x| x.0 == 255) && presses(&all) == 2 && all[600].2 && !all[999].2, "{wall:?}");
                let hard: Vec<u8> = all.iter().filter_map(|x| match x.3 { Trigger::Weapon { strength, .. } | Trigger::Feedback { strength, .. } => Some(strength), _ => None }).collect();
                assert!(hard.iter().all(|x| (1..=8).contains(x)) && hard.iter().max() == Some(&wall.hard), "{wall:?}");
            }
        }
        assert_eq!(Wall::new((2, 3)), WALL);
    }

    /// The less is left the harder L2 pushes; at the end it is thrown out once, and nothing is pressed any more.
    #[test]
    fn l2_pushes_harder_towards_the_end_and_is_pushed_out() {
        let all = runs(4000, 2000, |ms| if ms < 200 { 0 } else { 255 });
        let hard: Vec<u8> = all.iter().filter_map(|x| match x.3 { Trigger::Feedback { position: 6, strength } => Some(strength), _ => None }).collect();
        assert!(hard.windows(2).all(|w| w[1] >= w[0]) && hard[0] == 1 && hard.iter().max() == Some(&8), "{hard:?}");
        let thrown = all.iter().filter(|x| x.3 == Trigger::Feedback { position: 4, strength: 8 }).count() as u64 * 4;
        assert!((THROWS - 8..=THROWS + 8).contains(&thrown), "{thrown}");
        assert_eq!((presses(&all), all[all.len() - 1].3), (1, Trigger::Off));
        // The next pull has the wall again.
        let all = runs(5000, 2000, |ms| match ms { 0..200 => 0, 200..4000 => 255, _ => 60 });
        assert_eq!(all[all.len() - 1].3, WALL.trigger());
        // With a light wall all of it is light.
        let light = Wall::new((2, 0));
        let all = runs_with(light, 4000, 2000, &[], |_| false, |ms| if ms < 200 { 0 } else { 255 });
        assert!(all.iter().all(|x| !matches!(x.3, Trigger::Feedback { strength, .. } | Trigger::Weapon { strength, .. } if strength > 4)));
    }

    /// Nothing is left: L2 is thrown out after a while, and stays free until it is released.
    #[test]
    fn without_focus_left_l2_is_pushed_out_and_stays_free() {
        let all = runs(3000, 0, |ms| if ms < 200 { 0 } else { 255 });
        assert_eq!((presses(&all), all.iter().any(|x| x.2)), (2, false), "it asks twice");
        assert!(all.iter().any(|x| x.3 == Trigger::Feedback { position: 4, strength: 8 }));
    }

    /// L2 is back before Focus has begun: it ends as soon as it has. And a quick second pull starts it again.
    #[test]
    fn a_short_pull_leaves_nothing_on() {
        let all = runs(3000, 10_000, |ms| if (200..260).contains(&ms) { 255 } else { 0 });
        assert_eq!((presses(&all), all[all.len() - 1].2), (2, false));
        let all = runs(4000, 10_000, |ms| match ms { 0..200 => 0, 200..1200 => 255, 1200..1600 => 60, 1600..3000 => 255, _ => 0 });
        assert_eq!((presses(&all), all[600].2, all[all.len() - 1].2), (4, true, false));
    }

    /// A finger that lets L2 go altogether ends Focus. The gun stays up long enough for another pull to the wall, but not if another button is pressed, and
    /// not after an aim without Focus.
    #[test]
    fn the_gun_stays_up_as_focus_ends() {
        let flick = |back: u64| move |ms: u64| match ms { 0..200 => 0, 200..2000 => 255, 2000..2050 => (255 - 5 * (ms - 2000)) as u8, _ if ms < back => 0, _ => 100 };
        let all = runs(4000, 10_000, flick(2400));
        assert!(all[60..].iter().all(|x| x.0 == 255) && !all[600].2 && presses(&all) == 2, "pulled again in time");
        assert_eq!(all[999].3, WALL.trigger());
        let all = runs(4000, 10_000, flick(9999));
        let down = all.iter().skip(500).position(|x| x.0 == 0).unwrap() as u64 * 4;
        assert!((KEEPS..KEEPS + 40).contains(&down) && all[700..].iter().all(|x| x.0 == 0), "{down} ms");
        let all = runs_with(WALL, 4000, 10_000, &[], |ms| ms >= 2100, flick(9999));
        assert_eq!(all.iter().skip(500).position(|x| x.0 == 0), Some(25), "another button ends it at once");
        let all = runs(1000, 10_000, |ms| if (200..600).contains(&ms) { 100 } else { 0 });
        assert_eq!((all[149].0, all[150].0), (255, 0));
        // Meanwhile the wall does not push a finger that is behind it.
        let all = runs(4000, 10_000, |ms| match ms { 0..200 => 0, 200..2000 => 255, _ => 130 });
        assert_eq!((all[505].3, all[560].3, all[999].3), (Trigger::Off, Trigger::Off, WALL.trigger()));
    }

    /// The title has missed the first press: the second one starts Focus. It has missed the one that was to end it: the next time L2 is eased ends it.
    #[test]
    fn a_missed_press_is_corrected_by_the_next_one() {
        let all = runs_with(WALL, 3000, 10_000, &[1], |_| false, |ms| match ms { 0..200 => 0, 200..2000 => 255, _ => 100 });
        assert_eq!((presses(&all), all[400].2, all[749].2), (3, true, false));
        let on = all.iter().position(|x| x.2).unwrap() as u64 * 4;
        assert!((200 + AGAIN..200 + STARTS).contains(&on), "{on} ms");
        let all = runs_with(WALL, 6000, 60_000, &[2], |_| false, |ms| match ms { 0..200 => 0, 200..1500 => 255, 1500..3000 => 100, 3000..4500 => 255, _ => 100 });
        assert_eq!((all[700].2, all[1100].2, all[1499].2, presses(&all)), (true, true, false, 3));
    }
}
