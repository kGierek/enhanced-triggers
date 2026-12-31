//! Simulated gun trigger between the finger and the title, for the guns with an effect sequence (magic.rs).
//!
//! The title registers R2 as the attack input from a certain position on and releases it at the same position. That
//! position depends on the launcher: three quarters of the travel, or 40%. A real trigger works differently: it breaks
//! at one position and resets at another one further out, with a click, and being pushed out by the recoil kick is not
//! a release. While such a gun is in hand, the title therefore receives the state of the simulated trigger instead of
//! R2: almost nothing until it breaks, the full value from then on, and almost nothing again once R2 is released to the
//! reset point. As a result:
//!
//! - The break is the shot, with every launcher.
//! - The pull can be as long as the effect sequence requires.
//! - A kick can have the controller's maximum strength.
//!
//! The kick of a shotgun pushes R2 out past the reset point. As long as it may have moved the finger ([`kicks`]), the title
//! is not told of a release; if R2 has not been pulled through the break point again by then, the release counts from
//! that time on.
//!
//! The controller's reports pass through this mod on their way to the layer: pad.rs removes the menu's buttons from
//! them, swipe.rs adds some. If they do not pass through it, or if a condition is not met ([`can_tell`]), the title
//! receives R2 unchanged, and this module only provides the effects with the state of the simulated trigger.
//!
//! The simulated trigger is not replaced in the middle of a pull if that would fire the gun; only its removal does not
//! wait longer than [`WAITS`]. With R2 fully pressed, every gun fires.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// Break point and reset point of a trigger, as positions of R2 (0 to 255).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Sear {
    pub breaks: u8,
    pub catches: u8,
    /// Whether the title receives the state of this trigger. Otherwise it receives R2 unchanged and fires at its own
    /// position.
    pub tells: bool,
}

/// State of the simulated trigger.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Did {
    /// The trigger is broken, as the title has it.
    pub broken: bool,
    /// It is, but R2 has been out to the reset point since: pushed by a kick, or released during it.
    pub out: bool,
    /// Number of breaks and of resets so far.
    pub breaks: u32,
    pub catches: u32,
}

/// Below this position R2 counts as released.
const REST: u8 = 25;
/// Highest value that the title receives before the trigger breaks: too low for any launcher to register.
const FAINT: u8 = 20;
/// Maximum time for which a break directly after a reset is held back until the title has seen the release (ms). At low
/// frame rates, the title would otherwise register both pulls as one.
const UNSEEN: u64 = 70;
/// Time after a kick within which a finger that it has pushed out is back (ms).
const RETURNS: u64 = 45;
/// Maximum time for which the removal of the simulated trigger waits for the end of the current pull (ms).
const WAITS: u64 = 1000;
/// The full travel of R2 counts as available once R2 has reached [`WHOLE`]. The trigger stops of the DualSense Edge
/// shorten the travel: if three consecutive pulls end within [`STOP`] of each other without a break, such a stop is
/// assumed until R2 is pulled further again.
const WHOLE: u8 = 230;
const STOP: u8 = 8;
/// If the attack input is active in the title for [`DEAF`] ms although it was sent a released R2, and this happens
/// [`DEAFS`] times, the title does not receive the values from here.
const DEAF: u64 = 200;
const DEAFS: u8 = 3;

pub(crate) struct Works {
    is: Option<Sear>,
    /// The requested trigger, and since when it differs from the current one (ms).
    pub(crate) next: Option<Sear>,
    asked: u64,
    pub(crate) did: Did,
    /// Until then a kick may have pushed R2 out (ms).
    kick: u64,
    /// Time of the last reset, until the title has seen the release (ms).
    unseen: Option<u64>,
    /// Highest position of R2 so far; its highest position in the current pull, and whether that pull broke the
    /// trigger; and the highest positions of the last pulls that did not.
    most: u8,
    pull: (u8, bool),
    short: [u8; 3],
    /// Since when the title has been sent a released R2 while the finger holds it (ms); and how often the attack input
    /// was active nevertheless.
    out: Option<u64>,
    deaf: u8,
}

impl Works {
    pub(crate) const NEW: Self = Self { is: None, next: None, asked: 0, did: Did { broken: false, out: false, breaks: 0, catches: 0 }, kick: 0, unseen: None, most: 0, pull: (0, false), short: [0; 3], out: None, deaf: 0 };

    /// Whether the title can receive the state of the simulated trigger: the full travel of R2 is available, and the
    /// title does receive the values.
    pub(crate) fn can_tell(&self) -> bool {
        self.most >= WHOLE && self.deaf < DEAFS
    }

    /// Processes R2 from one report of the controller, at `ms`. Returns the value for the title.
    pub(crate) fn step(&mut self, ms: u64, r2: u8) -> u8 {
        if let Some(is) = self.is {
            if !self.did.broken {
                if r2 >= is.breaks {
                    self.did.broken = true;
                    self.did.breaks += 1;
                    self.pull.1 = true;
                }
            } else if r2 <= is.catches && !self.did.out {
                self.did.out = true;
                self.did.catches += 1;
            }
            // A release counts for the title at once, but not before the end of a kick, and not if R2 has passed the break
            // point again by then.
            if self.did.out && ms >= self.kick {
                self.did.out = false;
                self.did.broken = r2 >= is.breaks;
                self.unseen = (!self.did.broken && is.tells && self.can_tell()).then_some(ms);
            }
        }
        self.whole(r2);
        self.changes(ms, r2);
        let Some(is) = self.is.filter(|is| is.tells && self.can_tell()) else {
            self.out = None;
            return r2;
        };
        if self.unseen.is_some_and(|since| ms.saturating_sub(since) >= UNSEEN) {
            self.unseen = None;
        }
        if self.did.broken && self.unseen.is_none() {
            self.out = None;
            return u8::MAX;
        }
        // From half of the break point on, some launchers would register a pull.
        if r2 < is.breaks / 2 {
            self.out = None;
        } else {
            self.out.get_or_insert(ms);
        }
        r2.min(FAINT)
    }

    /// See the function of the same name.
    pub(crate) fn kicks(&mut self, ms: u64, throws: bool) {
        self.kick = if throws { ms + RETURNS } else { 0 };
    }

    /// Updates whether the full travel of R2 is available ([`WHOLE`]).
    fn whole(&mut self, r2: u8) {
        self.most = self.most.max(r2);
        if r2 >= REST {
            self.pull.0 = self.pull.0.max(r2);
            return;
        }
        let (far, broke) = std::mem::take(&mut self.pull);
        if broke {
            self.short = [0; 3];
        } else if far >= 60 && self.is.is_some_and(|is| is.tells) {
            self.short = [self.short[1], self.short[2], far];
            let [least, most] = [self.short.iter().min(), self.short.iter().max()].map(|s| *s.unwrap_or(&0));
            if least > 0 && most - least <= STOP {
                self.most = most;
                tracing::info!("weapon: R2 ended at {most} of 255 three times: as if there were a stop. The title has it as it is, until it is in further");
            }
        }
    }

    /// Replaces the current trigger with the requested one, unless that would cause a break or a reset in the current
    /// pull.
    fn changes(&mut self, ms: u64, r2: u8) {
        if self.next == self.is {
            self.asked = ms;
            return;
        }
        let may = r2 < REST
            || match (self.is, self.next) {
                (Some(_), Some(next)) => if self.did.broken { r2 > next.catches } else { r2 < next.breaks },
                // From then on the title receives R2 unchanged. That fires nothing if it did so before, or if the
                // attack input is active already. After `WAITS` the trigger is removed in any case.
                (Some(is), None) => !is.tells || self.did.broken || ms.saturating_sub(self.asked) >= WAITS,
                _ => false,
            };
        if may {
            self.is = self.next;
            if self.is.is_none() || r2 < REST {
                (self.did.broken, self.did.out) = (false, false);
            }
        }
    }

    /// Called once per frame of the title's script. `has`: the attack input is active in the title.
    pub(crate) fn heard(&mut self, ms: u64, has: bool) {
        if !has {
            self.unseen = None;
        } else if self.out.is_some_and(|since| ms.saturating_sub(since) >= DEAF) {
            (self.out, self.deaf) = (None, self.deaf.saturating_add(1));
            if self.deaf == DEAFS {
                tracing::info!("weapon: the title does not get R2 from here: it has it as it is");
            }
        }
    }
}

static WORKS: Mutex<Works> = Mutex::new(Works::NEW);
/// A simulated trigger is active or requested. Otherwise only the highest position of R2 is stored.
static ON: AtomicBool = AtomicBool::new(false);
static MOST: AtomicU8 = AtomicU8::new(0);

/// Time in ms, from a clock with a finer resolution than the title's.
fn ticks() -> u64 {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    BEGAN.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn works() -> std::sync::MutexGuard<'static, Works> {
    WORKS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Called with R2 from each report of the controller. Returns the value for the title.
pub(crate) fn told(r2: u8) -> u8 {
    if !ON.load(Relaxed) {
        MOST.fetch_max(r2, Relaxed);
        return r2;
    }
    works().step(ticks(), r2)
}

/// Sets the simulated trigger for the gun in hand, at once or as soon as no pull is in progress. None: the title
/// receives R2 unchanged.
pub(crate) fn set(to: Option<Sear>) {
    if to.is_none() && !ON.load(Relaxed) {
        return;
    }
    let mut works = works();
    works.next = to;
    let on = to.is_some() || works.is.is_some();
    if on && !ON.swap(on, Relaxed) {
        works.most = works.most.max(MOST.swap(0, Relaxed));
    }
    ON.store(on, Relaxed);
}

/// Called in every step in which the kick of the gun in hand pushes R2. `throws`: it may push the finger out, which is not a
/// release for the title until the finger has had time to return. Otherwise the finger moves R2 by itself, and a release
/// counts at once.
pub(crate) fn kicks(throws: bool) {
    works().kicks(ticks(), throws);
}

/// Current state of the simulated trigger.
pub(crate) fn did() -> Did {
    works().did
}

/// Whether the title receives the values from here, as far as is known.
pub(crate) fn is_heard() -> bool {
    works().deaf < DEAFS
}

/// Whether the title can receive the state of the simulated trigger.
pub(crate) fn can_tell() -> bool {
    let works = works();
    works.can_tell() || works.deaf < DEAFS && MOST.load(Relaxed) >= WHOLE
}

/// Whether the title receives R2 from here now. The position at which it fires by itself cannot be determined then
/// (shot.rs).
pub(crate) fn tells() -> bool {
    ON.load(Relaxed) && works().is.is_some_and(|is| is.tells)
}

/// Called by the script in each frame. `has`: the attack input is active in the title.
pub(crate) fn heard(has: bool) {
    if ON.load(Relaxed) {
        works().heard(ticks(), has);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Break point behind the seventh zone, reset point at about half of the travel.
    const GUN: Sear = Sear { breaks: 200, catches: 134, tells: true };

    fn works(is: Option<Sear>) -> Works {
        Works { is, next: is, most: 255, ..Works::NEW }
    }

    /// Position of R2 (0 to 255) every 5 ms, interpolated linearly between the given points (ms, position).
    fn finger(ways: &[(u64, u8)]) -> Vec<(u64, u8)> {
        let between = |w: &[(u64, u8)]| {
            let [(from, a), (to, b)] = [w[0], w[1]];
            (from..to).step_by(5).map(move |ms| (ms, (f32::from(a) + (f32::from(b) - f32::from(a)) * (ms - from) as f32 / (to - from) as f32) as u8))
        };
        ways.windows(2).flat_map(between).collect()
    }

    /// The title receives nothing of a pull until the trigger breaks, then the full value until R2 is released to the
    /// reset point, which is a different position.
    #[test]
    fn it_breaks_at_one_place_and_catches_at_another() {
        let mut w = works(Some(GUN));
        let has: Vec<(u8, u8)> = finger(&[(0, 0), (400, 255), (600, 255), (1000, 0), (1100, 0)]).into_iter().map(|(ms, r2)| (r2, w.step(ms, r2))).collect();
        let first = has.iter().position(|h| h.1 == 255).unwrap();
        let last = has.iter().rposition(|h| h.1 == 255).unwrap();
        assert!(has[..first].iter().chain(&has[last + 1..]).all(|h| h.1 <= FAINT) && has[first..=last].iter().all(|h| h.1 == 255));
        assert!(has[first].0 >= 200 && has[first - 1].0 < 200 && has[last].0 > 134 && has[last + 1].0 <= 134);
        assert_eq!(w.did, Did { broken: false, out: false, breaks: 1, catches: 1 });
        // If the title receives R2 unchanged, the breaks and resets are still counted.
        let mut w = works(Some(Sear { tells: false, ..GUN }));
        assert!(finger(&[(0, 0), (400, 255), (1000, 0), (1100, 0)]).into_iter().all(|(ms, r2)| w.step(ms, r2) == r2));
        assert_eq!((w.did.breaks, w.did.catches), (1, 1));
    }

    /// A kick from 120 to 180 ms pushes R2 out past the reset point. The title is not told of a release if R2 is back behind
    /// the break point in time. Otherwise it is one from then on, whether R2 is still out or rests in front of the break
    /// point, and the next break is another pull. If the finger moves R2 by itself, the release counts at the reset point.
    #[test]
    fn pushed_out_by_a_kick_is_not_released() {
        let run = |throws: bool, then: &[(u64, u8)]| {
            let (mut w, mut had, mut turns) = (works(Some(GUN)), false, Vec::new());
            for (ms, r2) in finger(&[&[(0, 0), (100, 255), (120, 255), (170, 10)], then].concat()) {
                if (120..=180).contains(&ms) {
                    w.kicks(ms, throws);
                }
                let has = w.step(ms, r2) == u8::MAX;
                w.heard(ms, has);
                if std::mem::replace(&mut had, has) != has {
                    turns.push(ms);
                }
            }
            (turns, w.did.catches)
        };
        let until = 180 + RETURNS;
        assert_eq!(run(true, &[(180, 10), (220, 255), (600, 255)]), (vec![80], 1), "back in time");
        assert_eq!(run(true, &[(600, 0)]), (vec![80, until], 1), "still out");
        assert_eq!(run(true, &[(220, 170), (400, 170), (450, 255), (600, 255)]), (vec![80, until, 420], 1), "in front of the break point");
        assert_eq!(run(false, &[(180, 10), (220, 255), (600, 255)]), (vec![80, 145, 215], 1), "moved by the finger");
    }

    /// R2 is released just to the reset point and pulled again at once: at every frame rate, the title registers each
    /// pull exactly once.
    #[test]
    fn the_title_registers_every_pull_once() {
        for fps in [20u64, 30, 45, 60, 144] {
            for (out, back) in [(40, 40), (25, 25), (15, 15), (60, 20)] {
                let mut w = works(Some(GUN));
                let mut ways = vec![(0, 0), (60, 230)];
                // At least two frames of the title per pull; it cannot register more than that.
                let stays = (2500 / fps).saturating_sub(out + back).max(60);
                for _ in 0..12 {
                    let at = ways.last().unwrap().0 + stays;
                    ways.extend([(at, 230), (at + out, 120), (at + out + back, 230)]);
                }
                ways.extend([(3000, 230), (3100, 0), (3300, 0)]);
                let (mut next, mut has, mut pulls, mut seen) = (3, false, 0, 0u8);
                for (ms, r2) in finger(&ways) {
                    seen = w.step(ms, r2);
                    while ms >= next {
                        // The title reads R2 once per frame, and its script reports whether the attack input is active.
                        next += 1000 / fps + next % 3;
                        let now = seen >= 101;
                        pulls += u32::from(now && !has);
                        has = now;
                        w.heard(ms, has);
                    }
                }
                assert_eq!((pulls, w.did.breaks, seen), (13, 13, 0), "{fps} fps, out in {out} ms and back in {back}");
            }
        }
    }

    /// For any request at any time: the title receives a pull only if the finger has broken a trigger, or if it has
    /// received R2 unchanged since the beginning of the pull. So no gun fires because another trigger is requested.
    /// With R2 fully pressed, the gun always fires.
    #[test]
    fn nothing_changes_in_the_middle_of_a_pull() {
        let mut dice = 7u32;
        let mut roll = |n: u32| { dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (dice >> 16) % n };
        let all = [None, Some(GUN), Some(Sear { breaks: 144, catches: 80, tells: true }), Some(Sear { breaks: 230, catches: 60, tells: true })];
        let (mut w, mut ms, mut r2, mut own, mut before) = (works(None), 0u64, 0i32, true, 0u8);
        for _ in 0..3000 {
            let to = roll(256) as i32;
            let speed = 1 + roll(30) as i32;
            // R2 rests for a while, then moves on.
            for step in 0..60 {
                if step > 10 {
                    r2 += (to - r2).clamp(-speed, speed);
                }
                if roll(40) == 0 {
                    w.next = all[roll(4) as usize];
                }
                ms += 5;
                let (was, asked) = (w.is, w.asked);
                let out = w.step(ms, r2 as u8);
                if r2 < i32::from(REST) {
                    own = w.is.is_none() || !w.can_tell();
                }
                let late = was.is_some() && w.is.is_none() && ms - asked >= WAITS;
                if out > FAINT && before <= FAINT && r2 >= i32::from(REST) {
                    let broke = w.did.broken || was.is_some_and(|is| r2 >= i32::from(is.breaks));
                    assert!(broke || own || late, "{was:?} {:?} at {r2}", w.is);
                }
                if r2 == 255 && step > 40 {
                    assert_eq!(out, 255, "all the way in");
                }
                before = out;
                own &= w.is.is_none() || !w.can_tell();
            }
        }
    }

    /// With a stop that shortens the travel, guns can still be fired. The simulated trigger is active again as soon as
    /// the stop is gone.
    #[test]
    fn guns_fire_with_a_trigger_stop() {
        let mut w = works(Some(GUN));
        let mut pull = |far: u8, from: u64| finger(&[(from, 0), (from + 80, far), (from + 250, far), (from + 330, 0), (from + 400, 0)]).into_iter().map(|(ms, r2)| w.step(ms, r2)).max().unwrap();
        assert_eq!([0, 500, 1000, 1500, 2000].map(|from| pull(152, from)), [FAINT, FAINT, FAINT, 152, 152]);
        assert_eq!((pull(240, 2500), pull(150, 3000), pull(255, 3500)), (255, FAINT, 255));
        // Occasional pulls that end at the wall do not count as a stop.
        assert_eq!([150, 180, 255, 170, 171, 255, 172].map(|far| pull(far, 5000 + 500 * u64::from(far))).iter().filter(|m| **m == 255).count(), 2);
        // Not active before R2 has been fully pressed once.
        let mut new = Works { most: 0, ..works(Some(GUN)) };
        assert_eq!([(0, 0), (5, 150), (10, 229), (15, 0), (20, 240), (25, 150), (30, 0), (150, 150)].map(|(ms, r2)| new.step(ms, r2)), [0, 150, 229, 0, 255, 255, 0, FAINT]);
    }

    /// A layer that reads the controller in a way that bypasses this module: detected by the attack input being active
    /// although the title was sent a released R2.
    #[test]
    fn a_layer_that_bypasses_this_module_is_detected() {
        let mut w = works(Some(GUN));
        for (ms, r2) in finger(&[(0, 0), (100, 150), (900, 150), (1000, 0)]) {
            w.step(ms, r2);
            if ms % 30 == 0 {
                w.heard(ms, r2 >= 101);
            }
        }
        assert!(!w.can_tell() && w.step(1100, 150) == 150);
        // The attack input from the mouse, with R2 released, does not count.
        let mut w = works(Some(GUN));
        for ms in (0..5000).step_by(5) {
            w.step(ms, 0);
            w.heard(ms, true);
        }
        assert!(w.can_tell());
    }
}
