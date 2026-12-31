//! The large map under the fingers: one that slides over the touchpad moves the cursor of the map as a mouse does, and two zoom.
//!
//! The title moves the cursor by the left stick, whose deflection is a speed. The distance that the finger covers is
//! therefore owed to the map, and is paid off with that speed within a short time: the cursor covers a distance in proportion to
//! that of the finger. After a quick flick it glides on, slower and slower. The zoom works in the same way with the distance between two
//! fingers and the pull of R2 (in) or L2 (out). Both are inserted into the report that the launcher has just read (pad.rs), so, as for
//! the buttons of a swipe, the launcher has to read the controller through the imports that this mod hooks.
//!
//! Scripts are suspended while the map is open. haptics/map.rs recognizes it by the title's sounds, reports it here
//! ([`map_is_open`]), and makes a click for each tick that the title plays while the map moves or zooms.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::haptics::measure::ON;
use crate::haptics::recoil::micros;
use crate::swipe::{FINGERS, Finger, finger};

/// Units of the touchpad per millimetre (1920 units across).
const PER_MM: f32 = 31.0;
/// A finger has to move this far (mm) before the map follows, so that a tap does not move it; and two fingers this much apart or
/// together before it zooms.
const STARTS: f32 = 0.8;
const OPENS: f32 = 1.5;
/// Time constant with which a distance owed is paid off (s): the title reads the stick once per frame.
const PAYS: f32 = 0.040;
/// The most that is owed after a fast movement, as the time that it takes at full deflection, and at a full pull (s).
const OWES: f32 = 0.25;
const OWES_ZOOM: f32 = 0.5;
/// A shorter distance (mm) is kept until more comes; the same for the zoom.
const LEAST: f32 = 0.12;
const LEAST_ZOOM: f32 = 0.5;
/// Deflection from which on the title moves the map, and the least pull with which it zooms.
const ZONE: f32 = 0.25;
const PULL: f32 = 0.35;
/// Change of the distance between two fingers (mm/s) that corresponds to a full pull.
const ZOOMS: f32 = 40.0;
/// Deflection of the real stick, and pull of a real trigger, from which on they take precedence.
const PUSHED: f32 = 0.20;
const PULLED: u8 = 25;
/// The map glides on if the finger is faster than this as it is lifted (mm/s), until it is slower than that; it begins at most this
/// much faster than at full deflection. Time constants with which it gets slower, and with which the speed of the finger is measured (s).
const FLICK: f32 = 120.0;
const RESTS: f32 = 12.0;
const FASTER: f32 = 1.5;
const GLIDES: f32 = 0.25;
const MEASURES: f32 = 0.025;
/// If the second one of two fingers follows the first one within this time (µs), what the first one has moved until then is taken back.
const LANDS: u64 = 250_000;
/// Reports of another controller do not count until the finger's one has been silent for this long (µs). Longer pauses between two
/// reports do not move the map.
const LOST: u64 = 300_000;
const APART: u64 = 50_000;

/// When the map was last known to be open (µs), and when a finger last moved it; 0: never.
static OPEN: AtomicU64 = AtomicU64::new(0);
static MOVED: AtomicU64 = AtomicU64::new(0);
/// The map counts as open, and as moved by the finger, until this long after that (µs).
const LASTS: u64 = 150_000;

/// From haptics/map.rs, for each block while the map is open.
pub(crate) fn map_is_open() {
    OPEN.store(micros(), Relaxed);
}

/// Whether fingers move or zoom the map now.
pub(crate) fn moves() -> bool {
    recently(&MOVED)
}

fn recently(at: &AtomicU64) -> bool {
    let at = at.load(Relaxed);
    at != 0 && micros().saturating_sub(at) < LASTS
}

/// How the map follows, as configured.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Follows {
    /// Speed of a finger (mm/s) that corresponds to full deflection.
    pub full: f32,
    /// Two fingers zoom.
    pub zooms: bool,
    /// After a flick it glides on.
    pub glides: bool,
}

/// What is inserted into a report: the deflection of the left stick (-1 to 1, right and down), and the pull of R2 (0 to 1) or, if
/// negative, of L2. None: unchanged.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
struct Puts {
    stick: Option<[f32; 2]>,
    zoom: Option<f32>,
}

/// Diagnostic builds: a touch that has moved the map, for the log.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Told {
    /// Distance covered (mm), its highest speed (mm/s), and the duration (s).
    far: f32,
    most: f32,
    long: f32,
    /// Time with a deflected stick, and the part of it at full deflection; the part of it after the touch (s).
    moved: f32,
    full: f32,
    after: f32,
    /// Change of the distance between two fingers (mm), and the time with a pulled trigger (s).
    apart: f32,
    zoomed: f32,
}

impl Told {
    const NEW: Self = Self { far: 0.0, most: 0.0, long: 0.0, moved: 0.0, full: 0.0, after: 0.0, apart: 0.0, zoomed: 0.0 };
}

static TOLD: Mutex<Option<Told>> = Mutex::new(None);

/// The last touch that has moved the map, once.
pub(crate) fn told() -> Option<String> {
    if !ON {
        return None;
    }
    let t = TOLD.lock().unwrap_or_else(|e| e.into_inner()).take()?;
    if t.zoomed > 0.0 {
        return Some(format!("two fingers: {:+.0} mm; pulled for {:.2} s", t.apart, t.zoomed));
    }
    Some(format!(
        "a finger: {:.0} mm in {:.2} s, at most {:.0} mm/s; stick deflected for {:.2} s, fully for {:.2} s, {:.2} s of it after the touch",
        t.far, t.long, t.most, t.moved, t.full, t.after
    ))
}

struct Drag {
    /// The handle from which the reports are read (0: none yet), and the time of the last one (µs).
    of: usize,
    seen: u64,
    /// The finger: its id, its last position (mm), and whether it has gone far enough. None: none, or two.
    down: Option<(u8, [f32; 2], bool)>,
    /// The distance that the map has not covered yet, and the one that it has covered since the finger touched down (mm of the finger);
    /// and when that was (µs).
    owed: [f32; 2],
    paid: [f32; 2],
    began: u64,
    /// Speed of the finger, or with which the map glides on after it (mm/s); and whether it does.
    speed: [f32; 2],
    glides: bool,
    /// Two fingers: the distance between them (mm), and whether it has changed enough. From then on the map does not move until all
    /// fingers are lifted.
    apart: Option<(f32, bool)>,
    two: bool,
    /// The zoom that is owed (mm; positive: in).
    zoom: f32,
    told: Told,
}

static DRAG: Mutex<Drag> = Mutex::new(Drag::NEW);

/// Tests only: the state before the first report, with the map closed.
#[cfg(test)]
pub(crate) fn forget() {
    *DRAG.lock().unwrap() = Drag::NEW;
    OPEN.store(0, Relaxed);
    MOVED.store(0, Relaxed);
}

fn long(a: [f32; 2]) -> f32 {
    a[0].hypot(a[1])
}

impl Drag {
    const NEW: Self = Self { of: 0, seen: 0, down: None, owed: [0.0; 2], paid: [0.0; 2], began: 0, speed: [0.0; 2], glides: false, apart: None, two: false, zoom: 0.0, told: Told::NEW };

    /// The map stands still, and the touch is over.
    fn ends(&mut self) {
        (self.owed, self.paid, self.speed, self.glides, self.zoom) = ([0.0; 2], [0.0; 2], [0.0; 2], false, 0.0);
        let told = std::mem::replace(&mut self.told, Told::NEW);
        if ON && told.moved + told.zoomed > 0.0 {
            *TOLD.lock().unwrap_or_else(|e| e.into_inner()) = Some(told);
        }
    }

    /// Follows the fingers.
    fn step(&mut self, of: usize, now: u64, fingers: [Option<Finger>; 2], how: Follows) -> Puts {
        let passed = now.saturating_sub(self.seen);
        if self.of != of && self.of != 0 && passed < LOST {
            return Puts::default();
        }
        if self.of != of || passed > LOST {
            *self = Self { of, ..Self::NEW };
        }
        self.seen = now;
        let passed = passed.min(APART) as f32 / 1e6;
        let place = |f: Finger| [f.x, f.y].map(|v| v as f32 / PER_MM);
        match fingers {
            [Some(a), Some(b)] => {
                if !std::mem::replace(&mut self.two, true) {
                    let back = if now.saturating_sub(self.began) <= LANDS { self.paid.map(|p| -p) } else { [0.0; 2] };
                    self.ends();
                    self.owed = back;
                }
                self.down = None;
                let (a, b) = (place(a), place(b));
                let is = long([a[0] - b[0], a[1] - b[1]]);
                self.apart = Some(match self.apart {
                    None => (is, false),
                    Some((was, false)) if (is - was).abs() < OPENS => (was, false),
                    Some((was, _)) => {
                        self.zoom += is - was;
                        self.told.apart += is - was;
                        (is, true)
                    }
                });
            }
            // One of two is still down.
            [Some(_), None] | [None, Some(_)] if self.two => self.apart = None,
            [Some(f), None] | [None, Some(f)] => {
                let at = place(f);
                self.down = Some(match self.down.filter(|d| d.0 == f.id) {
                    // A new touch stops the map.
                    None => {
                        self.ends();
                        self.began = now;
                        (f.id, at, false)
                    }
                    Some((id, last, counts)) => {
                        let by = [at[0] - last[0], at[1] - last[1]];
                        if counts {
                            let part = (passed / MEASURES).min(1.0);
                            for i in 0..2 {
                                self.owed[i] += by[i];
                                self.speed[i] += (by[i] / passed.max(1e-3) - self.speed[i]) * part;
                            }
                            let t = &mut self.told;
                            (t.far, t.long, t.most) = (t.far + long(by), t.long + passed, t.most.max(long(self.speed)));
                        }
                        if counts || long(by) >= STARTS { (id, at, true) } else { (id, last, false) }
                    }
                });
            }
            [None, None] => {
                (self.two, self.apart) = (false, None);
                let lifted = self.down.take().is_some_and(|d| d.2);
                if lifted && how.glides && long(self.speed) > FLICK {
                    let much = (FASTER * how.full / long(self.speed)).min(1.0);
                    (self.glides, self.speed) = (true, self.speed.map(|v| v * much));
                }
                if self.glides {
                    let slower = (-passed / GLIDES).exp();
                    for i in 0..2 {
                        self.owed[i] += self.speed[i] * passed;
                        self.speed[i] *= slower;
                    }
                    self.glides = long(self.speed) > RESTS;
                }
            }
        }
        let puts = Puts { stick: self.pays(passed, how.full), zoom: self.pulls(passed).filter(|_| how.zooms) };
        if puts == Puts::default() && fingers == [None, None] && !self.glides {
            self.ends();
        }
        puts
    }

    /// Pays off a part of the distance, and returns the deflection for it.
    fn pays(&mut self, passed: f32, full: f32) -> Option<[f32; 2]> {
        let owed = long(self.owed);
        if owed < LEAST {
            return None;
        }
        let kept = owed.min(OWES * full);
        let speed = (kept / PAYS).min(full);
        let left = (kept - speed * passed).max(0.0);
        let deflection = ZONE + (1.0 - ZONE) * speed / full;
        let t = &mut self.told;
        t.moved += passed;
        t.full += if speed >= full { passed } else { 0.0 };
        t.after += if self.down.is_none() { passed } else { 0.0 };
        let way = self.owed.map(|o| o / owed);
        self.owed = way.map(|w| w * left);
        for i in 0..2 {
            self.paid[i] += way[i] * (kept - left);
        }
        Some(way.map(|w| w * deflection))
    }

    /// The same for the zoom: the pull, positive for R2.
    fn pulls(&mut self, passed: f32) -> Option<f32> {
        if self.zoom.abs() < LEAST_ZOOM {
            return None;
        }
        let kept = self.zoom.abs().min(OWES_ZOOM * ZOOMS);
        let pull = (kept / PAYS / ZOOMS).clamp(PULL, 1.0);
        let way = self.zoom.signum();
        self.zoom = way * (kept - pull * ZOOMS * passed).max(0.0);
        self.told.zoomed += passed;
        Some(way * pull)
    }
}

/// Processes a complete report of a DualSense before the launcher receives it. `at`: offset of its buttons; `layer`: the handle from
/// which it was read (0: by the mod itself, and the launcher does not receive it). Returns whether the fingers are to be removed from
/// it, as the launcher may have gestures of its own.
pub(crate) fn on_report(report: &mut [u8], at: usize, layer: usize) -> bool {
    let Some(how) = crate::settings::map_follows().filter(|_| layer != 0) else { return false };
    if at < 7 || report.len() < at + FINGERS + 8 || !recently(&OPEN) || !crate::paused() || crate::pad::menu_open() {
        return false;
    }
    let stick = [report[at - 7], report[at - 6]].map(|v| (f32::from(v) - 128.0) / 127.0);
    let mut drag = DRAG.lock().unwrap_or_else(|e| e.into_inner());
    if long(stick) > PUSHED || report[at - 3].max(report[at - 2]) > PULLED {
        *drag = Drag::NEW;
        return false;
    }
    let fingers = [0, 4].map(|i| finger(&report[at + FINGERS + i..at + FINGERS + i + 4]));
    let now = micros();
    let puts = drag.step(layer, now, fingers, how);
    if puts != Puts::default() {
        MOVED.store(now, Relaxed);
    }
    if let Some(to) = puts.stick {
        (report[at - 7], report[at - 6]) = (byte(to[0]), byte(to[1]));
    }
    if let Some(pull) = puts.zoom {
        // L2 is three bytes before the buttons, R2 two; each has a bit in the second one of them.
        let (to, bit) = if pull > 0.0 { (at - 2, 0x08) } else { (at - 3, 0x04) };
        report[to] = (255.0 * pull.abs()).round().clamp(0.0, 255.0) as u8;
        report[at + 1] |= bit;
    }
    true
}

/// A deflection as in the report: 128 is the centre.
fn byte(of: f32) -> u8 {
    (128.0 + 127.0 * of).round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: f32 = 90.0;
    /// Only a finger that moves it, and all of it.
    const PLAIN: Follows = Follows { full: FULL, zooms: false, glides: false };
    const ALL: Follows = Follows { full: FULL, zooms: true, glides: true };

    fn f(id: u8, [x, y]: [f32; 2]) -> Option<Finger> {
        Some(Finger { id, x: (x * PER_MM).round() as i32, y: (y * PER_MM).round() as i32 })
    }

    /// What the title makes of it.
    #[derive(Default, Debug)]
    struct Map {
        /// The way of the cursor (as mm of the finger), and its highest deflection to the right in each tenth of a second.
        cursor: [f32; 2],
        /// The zoom (as mm between two fingers).
        zoom: f32,
        /// The time at which the cursor and the zoom have last moved (s).
        rests: f32,
        zoomed: f32,
        speeds: Vec<f32>,
    }

    /// The fingers `at(t)` for `long` seconds, with reports every 4 ms. 30 times a second the title moves the map at a speed in
    /// proportion to the deflection beyond its dead zone, and zooms at a speed in proportion to the pull.
    fn map(at: impl Fn(f32) -> [Option<Finger>; 2], long: f32, how: Follows) -> Map {
        let (mut drag, mut map, mut next) = (Drag::NEW, Map::default(), 0.0);
        for i in 0..(long * 250.0) as u64 {
            let t = i as f32 * 0.004;
            let puts = drag.step(7, 1_000_000 + i * 4000, at(t), how);
            if t >= next {
                let stick = puts.stick.unwrap_or_default();
                let far = super::long(stick);
                if far > ZONE {
                    (0..2).for_each(|k| map.cursor[k] += stick[k] / far * (far - ZONE) / (1.0 - ZONE) * FULL / 30.0);
                    map.rests = t;
                }
                if let Some(pull) = puts.zoom {
                    map.zoom += pull * ZOOMS / 30.0;
                    map.zoomed = t;
                }
                map.speeds.push(far);
                next += 1.0 / 30.0;
            }
        }
        assert_eq!(drag.step(7, 1_000_000 + (long * 250.0) as u64 * 4000, at(long), how), Puts::default(), "it stands still at the end");
        map
    }

    /// One finger at `path(t)` (mm), up to `lifts` (s).
    fn one(path: impl Fn(f32) -> [f32; 2], lifts: f32) -> impl Fn(f32) -> [Option<Finger>; 2] {
        move |t| if t < lifts { [f(1, path(t)), None] } else { [None, None] }
    }

    #[test]
    fn the_cursor_covers_the_distance_of_the_finger() {
        for (to, long) in [([20.0, 0.0], 0.4), ([12.0, -9.0], 0.5), ([3.0, 3.0], 0.4), ([0.0, 25.0], 1.2), ([30.0, 5.0], 0.5)] {
            let path = |t: f32| to.map(|v| 25.0 + v * (t / long).clamp(0.0, 1.0));
            for how in [PLAIN, ALL] {
                let Map { cursor: [x, y], rests, zoom, .. } = map(one(path, 2.0), 2.4, how);
                let (want, is) = (to[0].hypot(to[1]) - STARTS, x.hypot(y));
                println!("{to:?} mm in {long} s: the cursor {x:.1} {y:.1}, at rest after {rests:.2} s");
                assert!((is - want).abs() < 0.07 * want + 0.6 && (x * to[1] - y * to[0]).abs() / to[0].hypot(to[1]) < 1.0 && zoom == 0.0, "{to:?}: {x} {y}");
                // It ends soon after the finger has stopped.
                assert!(rests < long + 0.30, "{rests}");
            }
        }
    }

    #[test]
    fn after_a_flick_it_glides_on_slower_and_slower() {
        // 30 mm in 0.15 s, twice as fast as the map can follow, and the finger is lifted.
        let path = |t: f32| [10.0 + 200.0 * t.min(0.15), 20.0];
        let (without, with) = (map(one(path, 0.15), 2.5, PLAIN), map(one(path, 0.15), 2.5, ALL));
        println!("a flick of 30 mm: {:.1} mm, at rest after {:.2} s; gliding {:.1} mm, {:.2} s", without.cursor[0], without.rests, with.cursor[0], with.rests);
        assert!((18.0..30.0).contains(&without.cursor[0]) && (0.25..0.50).contains(&without.rests));
        assert!((40.0..75.0).contains(&with.cursor[0]) && (0.7..1.3).contains(&with.rests) && with.cursor[1].abs() < 0.5);
        // Never faster again.
        let on: Vec<f32> = with.speeds.iter().copied().skip(8).collect();
        assert!(on.windows(2).all(|w| w[1] <= w[0] + 0.02), "{on:?}");
        // The same distance slowly, or at rest for a moment before the finger is lifted: it stops with the finger.
        let slow = map(one(|t: f32| [10.0 + 40.0 * t.min(0.75), 20.0], 0.75), 2.5, ALL);
        let rested = map(one(path, 0.40), 2.5, ALL);
        assert!(slow.rests < 1.0 && slow.cursor[0] < 31.0 && rested.rests < 0.6 && rested.cursor[0] < 31.0, "{slow:?} {rested:?}");
    }

    #[test]
    fn a_touch_stops_it() {
        let flick = |t: f32| if t < 0.15 { [f(1, [10.0 + 200.0 * t, 20.0]), None] } else if t < 0.35 { [None, None] } else { [f(2, [30.0, 20.0]), None] };
        let all = map(flick, 1.5, ALL);
        assert!(all.rests < 0.36, "{all:?}");
    }

    #[test]
    fn a_tap_and_a_resting_finger_do_not_move_it() {
        let trembles = |t: f32| [25.0 + 0.06 * (t * 70.0).sin(), 20.0 + 0.06 * (t * 90.0).cos()];
        assert_eq!(map(one(trembles, 1.0), 1.5, ALL).cursor, [0.0; 2]);
        // A finger that rests after a movement.
        let rests = |t: f32| [25.0 + 10.0 * (t / 0.2).min(1.0) + if t > 0.5 { 0.05 * (t * 80.0).sin() } else { 0.0 }, 20.0];
        let x = map(one(rests, 3.0), 3.2, ALL).cursor[0];
        assert!((8.5..10.5).contains(&x), "{x}");
    }

    /// Two fingers whose distance changes from `from` to `to` (mm) in `long` seconds, while both move by `aside`. The second one touches
    /// down 60 ms after the first one, and is lifted 40 ms before it.
    fn pinch(from: f32, to: f32, long: f32, aside: f32) -> impl Fn(f32) -> [Option<Finger>; 2] {
        move |t| {
            let p = ((t - 0.1) / long).clamp(0.0, 1.0);
            let (half, middle) = (0.5 * (from + (to - from) * p), 30.0 + aside * p);
            let [a, b] = [f(1, [middle - half, 20.0]), f(2, [middle + half, 18.0])];
            [a.filter(|_| t < long + 0.24), b.filter(|_| (0.06..long + 0.20).contains(&t))]
        }
    }

    #[test]
    fn two_fingers_zoom() {
        for (from, to, long) in [(12.0, 32.0, 0.35), (34.0, 14.0, 0.35), (20.0, 26.0, 0.5), (15.0, 45.0, 1.0)] {
            let all = map(pinch(from, to, long, 0.0), 2.6, ALL);
            let want = (to - from) - OPENS.copysign(to - from);
            println!("{from} to {to} mm in {long} s: a zoom of {:.1}, over after {:.2} s; the cursor {:?}", all.zoom, all.zoomed, all.cursor);
            assert!((all.zoom - want).abs() < 0.12 * want.abs() + 1.0, "{want}: {all:?}");
            assert!(all.zoomed < long + 0.1 + OWES_ZOOM + 0.1 && all.cursor == [0.0; 2], "{all:?}");
        }
        // Both to the right at the same distance, or without the option: neither a zoom nor a movement.
        let same = map(pinch(20.0, 20.0, 0.4, 15.0), 1.5, ALL);
        let off = map(pinch(12.0, 32.0, 0.35, 0.0), 1.5, Follows { zooms: false, ..ALL });
        assert!([same, off].iter().all(|m| m.zoom == 0.0 && m.cursor == [0.0; 2]));
    }

    /// The first finger slides as it touches down, and the second one follows `after` seconds later.
    fn lands(after: f32) -> impl Fn(f32) -> [Option<Finger>; 2] {
        move |t| {
            let first = f(1, [20.0 + 70.0 * t.min(after), 20.0]);
            [first.filter(|_| t < 1.0), f(2, [45.0, 18.0]).filter(|_| (after..1.0).contains(&t))]
        }
    }

    #[test]
    fn what_the_first_of_two_fingers_has_moved_is_taken_back() {
        for after in [0.04, 0.10, 0.20] {
            let all = map(lands(after), 1.5, ALL);
            println!("the second finger after {after} s: the cursor {:?} in the end, zoom {:.1}", all.cursor, all.zoom);
            // As exactly as the title's frames of 33 ms allow.
            assert!(super::long(all.cursor) < 2.5 && all.rests < after + 0.35 && all.zoom == 0.0, "{all:?}");
        }
        // A finger that has moved the map for longer meant it.
        let all = map(lands(0.35), 1.5, ALL);
        assert!(all.cursor[0] > 15.0, "{all:?}");
    }

    #[test]
    fn a_finger_that_stays_after_two_moves_nothing_until_all_are_lifted() {
        let stays = |t: f32| {
            let one = |id, x| f(id, [x, 20.0]);
            match t {
                t if t < 0.3 => [one(1, 20.0), one(2, 30.0 + 40.0 * t)],
                t if t < 0.8 => [one(1, 20.0 + 40.0 * (t - 0.3)), None],
                t if t < 0.9 => [None, None],
                t if t < 1.3 => [one(3, 20.0 + 40.0 * (t - 0.9)), None],
                _ => [None, None],
            }
        };
        let all = map(stays, 2.0, PLAIN);
        assert!((13.5..16.5).contains(&all.cursor[0]) && all.rests > 0.9, "{all:?}");
    }

    #[test]
    fn a_second_controller_does_not_count() {
        let mut drag = Drag::NEW;
        let mut moved = 0;
        for i in 0..100u64 {
            moved += u32::from(drag.step(7, 1_000_000 + 4000 * i, [f(1, [10.0 + 0.2 * i as f32, 20.0]), None], ALL).stick.is_some());
            assert_eq!(drag.step(8, 1_002_000 + 4000 * i, [None, None], ALL), Puts::default());
        }
        assert!(moved > 80, "{moved}");
        assert!(drag.step(8, 2_000_000, [f(1, [10.0, 20.0]), None], ALL) == Puts::default() && drag.of == 8);
    }

    #[test]
    fn a_deflection_is_a_byte() {
        assert_eq!([-1.0, -0.25, 0.0, 0.25, 1.0, 1.4].map(byte), [1, 96, 128, 160, 255, 255]);
    }
}
