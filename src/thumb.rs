//! The player's phone under a finger on the touchpad: the selection follows the finger, entry by entry, without lifting it, and at an
//! edge of the touchpad it goes on by itself. A click of the touchpad or a tap selects; a click at the left edge, or a slide from that
//! edge to the right, goes back.
//!
//! The title moves the selection: each step is a short press of the directional pad, inserted into the report that the launcher has
//! just read (pad.rs), as the buttons of a swipe. The title's own sound for a step is felt as a click (haptics/menus.rs), so there is one
//! for each step that the title really makes, and none at the end of a list.
//!
//! The title reports whether the phone is in the hand, and for what ([`poll`]). While it is used the touchpad belongs to it, and swipes
//! do nothing.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::ammo::PLAYER_PED_ID;
use crate::haptics::measure::ON;
use crate::haptics::recoil::micros;
use crate::pad::{A, B, DOWN, LEFT, RIGHT, TOUCH, UP};
use crate::swipe::{FINGERS, Finger, finger};
use crate::vh::Api;

/// The title's numbers for a phone that is looked at: its menu and its apps, and a call that has not been answered yet.
const USED: [i32; 2] = [9, 15];
/// The title's answer applies for this long (ms): a script that is suspended does not renew it.
const LASTS: u64 = 300;

/// Units of the touchpad per millimetre, and its size (mm).
const PER_MM: f32 = 31.0;
const SIZE: [f32; 2] = [62.0, 34.8];
/// Distance of one step, across and down (mm).
const STEP: [f32; 2] = [7.5, 6.0];
/// A touch that has moved less than this (mm), and that is shorter than this (ms), is a tap.
const MOVES: f32 = 2.0;
const TAP: u64 = 220;
/// Distance from an edge (mm) at which a finger that has moved there goes on by itself, the time until the first such step, and between
/// the following ones (ms).
const EDGE: f32 = 5.0;
const WAITS: u64 = 380;
const REPEATS: u64 = 140;
/// Back: a click this close to the left edge, or a slide that begins this close to it, and its length (mm).
const LEFT_EDGE: f32 = 8.0;
const BACK: f32 = 14.0;
/// After a click the finger may slip for this long (ms) without a step.
const SLIPS: u64 = 120;
/// Duration of a press and of the pause after it (ms), each longer than a frame of the title at 30 FPS; and the number of presses that
/// may wait.
const PRESS: u64 = 50;
const GAP: u64 = 45;
const MOST: usize = 4;
/// Reports of another controller do not count until the finger's one has been silent for this long (ms).
const LOST: u64 = 500;

/// The last frame in which the phone was used (ms; 0: it is not), and the last report with a finger that moves its selection.
static IN_HAND: AtomicU64 = AtomicU64::new(0);
static TOUCHED: AtomicU64 = AtomicU64::new(0);

/// The time (ms). GetTickCount64 has steps of 16 ms, which is too coarse for [`PRESS`] and [`GAP`].
fn ticks() -> u64 {
    micros() / 1000 + 1
}

fn recently(at: &AtomicU64) -> bool {
    let at = at.load(Relaxed);
    at != 0 && ticks().saturating_sub(at) < LASTS
}

/// Called by the script once per frame.
pub(crate) fn poll(api: &Api) {
    let used = crate::settings::phone_finger().is_some() && api.has(crate::phone::STATE) && api.has(PLAYER_PED_ID) && {
        let player = api.ask(PLAYER_PED_ID, &[]);
        player != [0; 2] && USED.contains(&(api.ask(crate::phone::STATE, &player)[0] as i32))
    };
    IN_HAND.store(if used { ticks() } else { 0 }, Relaxed);
    if ON && let Some(told) = TOLD.lock().unwrap_or_else(|e| e.into_inner()).take() {
        tracing::info!("phone: {told}");
    }
}

/// Whether a finger moves the selection now.
pub(crate) fn touches() -> bool {
    recently(&TOUCHED)
}

/// Diagnostic builds: a touch, for the log.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
struct Told {
    ms: u64,
    /// Steps up, down, to the left and to the right; those that the edge has made, and those that were too many.
    steps: [u32; 4],
    edge: u32,
    lost: u32,
    selects: u32,
    backs: u32,
}

impl std::fmt::Display for Told {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let [up, down, left, right] = self.steps;
        write!(f, "a touch of {} ms: {up} up, {down} down, {left} left, {right} right ({} at an edge, {} too many), {} selected, {} back", self.ms, self.edge, self.lost, self.selects, self.backs)
    }
}

static TOLD: Mutex<Option<Told>> = Mutex::new(None);

struct Touch {
    id: u8,
    began: u64,
    first: [f32; 2],
    /// From here on the next step is counted (mm).
    from: [f32; 2],
    /// It has moved, or has clicked: it is no tap.
    moved: bool,
    /// It began at the left edge, and may still be a slide back.
    back: bool,
    /// The direction of the last step, and when it was (ms).
    way: Option<(u32, u64)>,
    /// The edge makes steps.
    runs: bool,
    /// Until then the finger may slip (ms).
    slips: u64,
}

struct Thumb {
    /// The handle from which the reports are read (0: none yet), and the time of the last one (ms).
    of: usize,
    seen: u64,
    touch: Option<Touch>,
    /// Two fingers, or one that was there before the phone: they do nothing until all are lifted.
    others: bool,
    clicked: bool,
    /// The presses that wait, the one that is under way with its beginning, and the end of the pause after the last one (ms).
    queue: [u32; MOST],
    press: Option<(u32, u64)>,
    free: u64,
    told: Told,
}

static THUMB: Mutex<Thumb> = Mutex::new(Thumb::NEW);

/// Tests only: the state before the first report, with the phone in the pocket.
#[cfg(test)]
pub(crate) fn forget() {
    *THUMB.lock().unwrap() = Thumb::NEW;
    IN_HAND.store(0, Relaxed);
    TOUCHED.store(0, Relaxed);
}

/// Tests only: the title has just reported that the phone is used, or that it is not.
#[cfg(test)]
pub(crate) fn in_hand(is: bool) {
    IN_HAND.store(if is { ticks() } else { 0 }, Relaxed);
}

impl Thumb {
    const NEW: Self = Self {
        of: 0,
        seen: 0,
        touch: None,
        others: false,
        clicked: false,
        queue: [0; MOST],
        press: None,
        free: 0,
        told: Told { ms: 0, steps: [0; 4], edge: 0, lost: 0, selects: 0, backs: 0 },
    };

    fn push(&mut self, button: u32) -> bool {
        let free = self.queue.iter_mut().find(|b| **b == 0);
        let fits = free.is_some();
        free.into_iter().for_each(|b| *b = button);
        match button {
            _ if !fits => self.told.lost += 1,
            A => self.told.selects += 1,
            B => self.told.backs += 1,
            _ => self.told.steps[[UP, DOWN, LEFT, RIGHT].iter().position(|b| *b == button).unwrap_or(0)] += 1,
        }
        fits
    }

    /// Follows the finger at the time `ms`; returns the buttons that are down now. `click`: the touchpad is pressed; `reversed`: the list
    /// follows the finger instead of the selection.
    fn step(&mut self, of: usize, ms: u64, fingers: [Option<Finger>; 2], click: bool, reversed: bool) -> u32 {
        if self.of != of && self.of != 0 && ms.saturating_sub(self.seen) < LOST {
            return 0;
        }
        if self.of != of || ms.saturating_sub(self.seen) > LOST {
            // A finger that is there already belongs to something else.
            *self = Self { of, others: fingers != [None, None] || click, clicked: click, ..Self::NEW };
        }
        self.seen = ms;
        let clicks = click && !std::mem::replace(&mut self.clicked, click);
        match fingers {
            [None, None] => {
                self.others &= click;
                if let Some(t) = self.touch.take() {
                    if !t.moved && ms.saturating_sub(t.began) <= TAP {
                        self.push(A);
                    }
                    self.told.ms = ms - t.began;
                    if ON {
                        *TOLD.lock().unwrap_or_else(|e| e.into_inner()) = Some(self.told);
                    }
                    self.told = Told::default();
                }
            }
            [Some(f), None] | [None, Some(f)] if !self.others => self.follows(f, ms, clicks, click, reversed),
            _ => (self.others, self.touch) = (true, None),
        }
        self.buttons(ms)
    }

    fn follows(&mut self, f: Finger, ms: u64, clicks: bool, click: bool, reversed: bool) {
        let at = [f.x, f.y].map(|v| v as f32 / PER_MM);
        let fresh = |f: Finger| Touch { id: f.id, began: ms, first: at, from: at, moved: false, back: at[0] < LEFT_EDGE, way: None, runs: false, slips: 0 };
        let mut t = self.touch.take().filter(|t| t.id == f.id).unwrap_or_else(|| fresh(f));
        if clicks {
            self.push(if at[0] < LEFT_EDGE { B } else { A });
        }
        if click {
            (t.moved, t.back, t.runs, t.way, t.slips) = (true, false, false, None, ms + SLIPS);
        }
        if ms < t.slips {
            t.from = at;
            self.touch = Some(t);
            return;
        }
        let by = |from: [f32; 2]| [at[0] - from[0], at[1] - from[1]];
        let whole = by(t.first);
        t.moved |= whole[0].hypot(whole[1]) >= MOVES;
        if t.back {
            if whole[0] >= BACK && whole[1].abs() < 0.8 * whole[0] {
                self.push(B);
                (t.back, t.from, t.slips) = (false, at, ms + SLIPS);
            } else if whole[1].abs() < STEP[1] {
                self.touch = Some(t);
                return;
            }
            // It goes up or down: it is an ordinary one.
            t.back = false;
        }
        // One step at a time, in the direction in which most of it is done.
        let part = by(t.from);
        let axis = usize::from(part[1].abs() / STEP[1] > part[0].abs() / STEP[0]);
        if part[axis].abs() >= STEP[axis] {
            let on = part[axis] > 0.0;
            t.from[axis] += STEP[axis].copysign(part[axis]);
            t.from[1 - axis] = at[1 - axis];
            let button = [[LEFT, RIGHT], [UP, DOWN]][axis][usize::from(on != reversed)];
            (t.way, t.runs) = (Some((button | u32::from(on) << 31, ms)), false);
            self.push(button);
        } else if let Some((way, last)) = t.way {
            // At the edge towards which it has moved.
            let (button, on) = (way & !(1 << 31), way >> 31 != 0);
            let axis = usize::from(button & (UP | DOWN) != 0);
            let there = if on { at[axis] > SIZE[axis] - EDGE } else { at[axis] < EDGE };
            if !there {
                t.runs = false;
            } else if ms.saturating_sub(last) >= if t.runs { REPEATS } else { WAITS } {
                (t.way, t.runs) = (Some((way, ms)), true);
                // From here on, so that a movement away from the edge counts at once.
                t.from = at;
                if self.queue == [0; MOST] && self.push(button) {
                    self.told.edge += 1;
                }
            }
        }
        self.touch = Some(t);
    }

    /// The button that is down now: one press after the other.
    fn buttons(&mut self, ms: u64) -> u32 {
        if let Some((button, at)) = self.press {
            if ms.saturating_sub(at) < PRESS {
                return button;
            }
            (self.press, self.free) = (None, ms + GAP);
        }
        if ms < self.free || self.queue[0] == 0 {
            return 0;
        }
        let button = self.queue[0];
        self.queue.rotate_left(1);
        self.queue[MOST - 1] = 0;
        self.press = Some((button, ms));
        button
    }
}

/// Processes a complete report of a DualSense before the launcher receives it, while the phone is used. `at`: offset of its buttons;
/// `buttons`: those that are held; `layer`: the handle from which it was read (0: by the mod itself, and the launcher does not receive
/// it). Returns the buttons to insert. None: the touchpad does not belong to the phone.
pub(crate) fn on_report(report: &mut [u8], at: usize, buttons: u32, layer: usize) -> Option<u32> {
    let reversed = crate::settings::phone_finger().filter(|_| layer != 0)?;
    if report.len() < at + FINGERS + 8 {
        return None;
    }
    let mut thumb = THUMB.lock().unwrap_or_else(|e| e.into_inner());
    if !recently(&IN_HAND) || crate::pad::menu_open() || crate::paused() {
        *thumb = Thumb::NEW;
        return None;
    }
    let fingers = [0, 4].map(|i| finger(&report[at + FINGERS + i..at + FINGERS + i + 4]));
    let ms = ticks();
    let put = thumb.step(layer, ms, fingers, buttons & TOUCH != 0, reversed);
    if thumb.touch.is_some() || put != 0 {
        TOUCHED.store(ms, Relaxed);
    }
    // The click belongs to the phone.
    report[at + 2] &= !0x02;
    Some(put)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(id: u8, [x, y]: [f32; 2]) -> Option<Finger> {
        Some(Finger { id, x: (x * PER_MM).round() as i32, y: (y * PER_MM).round() as i32 })
    }

    /// The presses that the title notices 30 times a second (each once), with their times (ms), for one finger and the click of the
    /// touchpad `at(ms)`, up to `long` ms. Reports come every 4 ms.
    fn presses(at: impl Fn(u64) -> (Option<[f32; 2]>, bool), long: u64, reversed: bool) -> Vec<(u32, u64)> {
        let (mut thumb, mut all, mut last, mut next, mut id, mut down) = (Thumb::NEW, vec![], 0, 0, 0, false);
        thumb.step(5, 996, [None, None], false, reversed);
        for ms in (0..long + 1000).step_by(4) {
            let (place, click) = if ms < long { at(ms) } else { (None, false) };
            id += u8::from(place.is_some() && !std::mem::replace(&mut down, place.is_some()));
            let now = thumb.step(5, 1000 + ms, [place.and_then(|p| f(id, p)), None], click, reversed);
            if ms >= next {
                if now & !last != 0 {
                    all.push((now & !last, ms));
                }
                (last, next) = (now, next + 33);
            }
        }
        assert_eq!((last, thumb.queue), (0, [0; MOST]), "all buttons are released at the end");
        all
    }

    fn only(all: &[(u32, u64)]) -> Vec<u32> {
        all.iter().map(|p| p.0).collect()
    }

    /// From one place to another in `long` ms.
    fn goes(from: [f32; 2], to: [f32; 2], long: u64) -> impl Fn(u64) -> Option<[f32; 2]> {
        move |ms| Some(std::array::from_fn(|i| from[i] + (to[i] - from[i]) * (ms as f32 / long as f32).min(1.0)))
    }

    #[test]
    fn the_selection_follows_the_finger_in_all_directions_without_lifting_it() {
        // Down, back up, then to the right and to the left again.
        let way = |ms: u64| match ms {
            0..600 => goes([25.0, 6.0], [25.0, 25.0], 600)(ms),
            600..1200 => goes([25.0, 25.0], [25.0, 12.0], 600)(ms - 600),
            1200..1800 => goes([25.0, 12.0], [41.0, 13.0], 600)(ms - 1200),
            _ => goes([41.0, 13.0], [32.0, 12.0], 400)(ms - 1800),
        };
        let all = presses(|ms| (way(ms), false), 2400, false);
        println!("{all:?}");
        assert_eq!(only(&all), [DOWN, DOWN, DOWN, UP, UP, RIGHT, RIGHT, LEFT]);
        // Reversed: the list follows the finger.
        assert_eq!(only(&presses(|ms| (way(ms), false), 2400, true)), [UP, UP, UP, DOWN, DOWN, LEFT, LEFT, RIGHT]);
    }

    #[test]
    fn each_step_reaches_the_title_soon() {
        // 24 mm in a quarter of a second: four steps.
        let all = presses(|ms| (goes([25.0, 5.0], [25.0, 29.0], 250)(ms), false), 500, false);
        assert_eq!(only(&all), [DOWN; 4]);
        assert!(all[0].1 < 110 && all[3].1 < 250 + 180, "{all:?}");
    }

    #[test]
    fn a_press_of_the_touchpad_selects_and_the_finger_goes_on() {
        let way = |ms: u64| match ms {
            0..300 => (goes([30.0, 8.0], [30.0, 15.0], 300)(ms), false),
            // The finger slips as it presses.
            300..450 => (goes([30.0, 15.0], [31.0, 18.0], 150)(ms - 300), true),
            450..600 => (Some([31.0, 18.0]), false),
            _ => (goes([31.0, 18.0], [31.0, 25.0], 300)(ms - 600), false),
        };
        assert_eq!(only(&presses(way, 1000, false)), [DOWN, A, DOWN]);
        // At the left edge: back.
        let left = |ms: u64| match ms {
            0..500 => (goes([22.0, 15.0], [4.0, 15.0], 500)(ms), false),
            500..600 => (Some([4.0, 15.0]), true),
            _ => (Some([4.0, 15.0]), false),
        };
        assert_eq!(only(&presses(left, 800, false)), [LEFT, LEFT, B]);
    }

    #[test]
    fn a_tap_selects_and_a_slide_from_the_left_edge_goes_back() {
        assert_eq!(only(&presses(|_| (Some([30.0, 15.0]), false), 120, false)), [A]);
        assert_eq!(only(&presses(|_| (Some([30.0, 15.0]), false), 600, false)), [], "a finger that rests");
        assert_eq!(only(&presses(|ms| (goes([3.0, 15.0], [24.0, 17.0], 200)(ms), false), 220, false)), [B]);
        // Down along the left edge: ordinary steps. A slide from the edge that is too short: nothing.
        assert_eq!(only(&presses(|ms| (goes([4.0, 8.0], [5.0, 22.0], 300)(ms), false), 400, false)), [DOWN, DOWN]);
        assert_eq!(only(&presses(|ms| (goes([3.0, 15.0], [12.0, 15.0], 300)(ms), false), 400, false)), []);
    }

    #[test]
    fn at_an_edge_it_goes_on_until_the_finger_moves_away() {
        let way = |ms: u64| match ms {
            0..300 => goes([30.0, 18.0], [30.0, 32.5], 300)(ms),
            300..1500 => Some([30.0, 32.5]),
            1500..1700 => goes([30.0, 32.5], [30.0, 26.0], 200)(ms - 1500),
            _ => Some([30.0, 26.0]),
        };
        let all = presses(|ms| (way(ms), false), 2600, false);
        println!("{all:?}");
        let downs = all.iter().filter(|p| p.0 == DOWN).count();
        assert!((8..=11).contains(&downs) && only(&all)[..downs] == vec![DOWN; downs] && only(&all)[downs..] == [UP], "{all:?}");
        assert!(all[2].1 - all[1].1 > 300 && all[4].1 - all[3].1 < 200);
    }

    #[test]
    fn two_fingers_and_one_that_was_there_before_do_nothing() {
        let mut thumb = Thumb::NEW;
        let mut all = 0;
        for i in 0..200u64 {
            let y = 5.0 + 0.1 * i as f32;
            all |= thumb.step(5, 1000 + 4 * i, [f(1, [30.0, y]), None], false, false);
        }
        assert_eq!(all, 0, "it was there as the phone came into the hand");
        thumb.step(5, 2000, [None, None], false, false);
        for i in 0..200u64 {
            let y = 5.0 + 0.1 * i as f32;
            all |= thumb.step(5, 2004 + 4 * i, [f(2, [30.0, y]), f(3, [40.0, y])], false, false);
        }
        assert_eq!(all, 0);
        // A second controller does not count either.
        thumb.step(5, 3000, [None, None], false, false);
        thumb.step(5, 3004, [f(4, [30.0, 15.0]), None], false, false);
        assert!(thumb.step(6, 3008, [None, None], false, false) == 0 && thumb.touch.is_some());
    }
}
