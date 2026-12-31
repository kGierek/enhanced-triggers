//! The roar of the engine before a gear change: when it begins, how strong it is and when it ends. What is felt of it is
//! generated in haptics/roar.rs.
//!
//! It is governed by time and not by the engine speed: it begins [`LEADS`] before the change, climbs until then and is cut
//! as the change begins. The title changes the gears of a vehicle by its speed over ground, each one at the same speed
//! within 0.3 m/s, while the engine speed at that moment varies by a tenth with the slip of the wheels. That speed is
//! learned for each vehicle and gear ([`Learned`]). Until it is known, the engine speed is extrapolated instead.
//!
//! The title reports the new gear 0.36 to 0.43 s after the revs have begun to fall. The beginning of a change is
//! therefore recognized by their fall ([`BREAKS`]).
//!
//! An engine that reaches its limiter with no change ahead or at a standstill roars once as well. After that, nothing of an engine at
//! its limiter is felt while the vehicle moves; at a standstill the engine is felt as before (haptics/revving.rs). There is nothing in
//! the highest gear and in reverse, in which a vehicle stays at its top speed, nor in a vehicle without gears, nor while the driven
//! wheels spin as the vehicle sets off.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::haptics::{measure, recoil};
use crate::revs::Look;

/// Time before the change at which it begins, and the one from which on it is too late to begin (s). Shortest climb (s).
const LEADS: f64 = 0.20;
const LATE: f64 = 0.05;
const LEAST: f64 = 0.10;
/// Share of the redline from which on there is any of it; and the same at the limiter of a moving vehicle whose next
/// change is known to be far away, where the revs overshoot for a moment whenever the wheels lose their grip.
const FLOOR: f32 = 0.92;
const LIMITER: f32 = 0.95;
/// Levels at both ends of the climb (dB above the perception threshold, over 3 ms), and the exponent of its course.
pub(crate) const LEVELS: [f32; 2] = [28.0, 42.0];
const COURSE: f32 = 1.4;
/// Without a change: time at the highest level, and time in which it fades (s).
const HOLDS: f64 = 0.07;
const FADES: f64 = 0.10;
/// Wheels that spin let the revs jump to the limiter: there is no roar below this share of the speed at which the gear changes, or in
/// first gear below this speed (m/s) as long as that is not known.
const SPINS: (f32, f32) = (0.85, 8.0);
/// Shortest time between the beginnings of two roars (s). After one without a change there is no other until the share of
/// the redline has been below this value.
const AGAIN: f64 = 1.5;
const RESTS: f32 = 0.70;
/// Fall of the share from its maximum over the last [`RECENT`] (s) that ends it: at the time of an expected change, long
/// before it, where a wheel that grips again has the same effect, and at the limiter, which itself varies by up to 0.025.
const BREAKS: [f32; 3] = [0.012, 0.08, 0.03];
const RECENT: f64 = 0.15;

/// The share of the redline at which a gear changes, as long as nothing is learned, and which is that of the limiter; and the part of
/// the difference by which each change corrects what is known.
const FIRST: f32 = 0.97;
const LEARNS: f32 = 0.5;
/// Position of the throttle from which on a change counts for that: with less throttle the gears change earlier. And the
/// ones from which on there is a roar, and below which it ends.
const OPEN: u8 = 170;
const GAS: [u8; 2] = [60, 40];
/// Time over which the rise of the share and of the speed is determined (s), and the least rise that counts (per second;
/// m/s²).
const OVER: [f64; 2] = [0.15, 0.30];
const RISES: [f64; 2] = [0.02, 0.3];
/// An expected change that is further away than this (s) is none; the same if the vehicle is faster than expected by this
/// factor.
const FAR: f64 = 2.0;
const PAST: f32 = 1.02;
/// Time after a change in which the revs overshoot (s), and the times for which the conditions must be met: before a change, and at the
/// limiter, which a wheel that loses its grip for a moment touches as well (s).
const CALM: f64 = 0.60;
const SURE: [f64; 2] = [0.03, 0.06];
/// Without a change ahead it is called off if the limiter is further away than this again (s), and the share lower than
/// that of the limiter by this.
const OFF: (f64, f32) = (0.4, 0.02);
/// Speed below which the vehicle stands (m/s).
const STANDS: f32 = 1.0;
/// Time without an engine after which nothing is known of its gear (s); and time after which a maximum of the share is
/// not the one of the present change (s).
const FORGETS: f64 = 1.0;
const OLD: f64 = 0.90;

/// What is to be felt.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Now {
    /// No roar.
    Rests,
    /// It is over, and the engine is held at its limiter: nothing of the engine is felt.
    Silent,
    /// At this level (dB above the perception threshold).
    Roars(f32),
}

/// Whether this engine can roar: in a vehicle with several forward gears, but not in the highest one, and not in reverse, which has only
/// one. A gearbox that cannot be read has no gears here.
fn roars(look: &Look) -> bool {
    look.gears > 1 && (0..look.gears).contains(&look.gear) && !look.only && !look.top
}

/// Share of the redline and speed of the vehicle (m/s; 0: not known) at which a gear changes to the next one.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Point {
    share: f32,
    goes: f32,
}

impl Point {
    const FIRST: Self = Self { share: FIRST, goes: 0.0 };
}

/// The points of the latest vehicles, for each of their gears.
struct Learned {
    all: [(u64, [Point; 12]); 16],
    next: usize,
}

impl Learned {
    const NEW: Self = Self { all: [(0, [Point::FIRST; 12]); 16], next: 0 };

    fn of(&self, vehicle: u64, gear: i32) -> Point {
        let Some(gear) = usize::try_from(gear - 1).ok().filter(|gear| *gear < 12) else { return Point::FIRST };
        self.all.iter().find(|one| one.0 == vehicle).map_or(Point::FIRST, |one| one.1[gear])
    }

    /// This gear has changed to a higher one.
    fn takes(&mut self, vehicle: u64, gear: i32, at: Point) {
        let Some(gear) = usize::try_from(gear - 1).ok().filter(|gear| *gear < 12) else { return };
        let slot = self.all.iter().position(|one| one.0 == vehicle).unwrap_or_else(|| {
            let slot = self.next;
            self.next = (slot + 1) % self.all.len();
            self.all[slot] = (vehicle, [Point::FIRST; 12]);
            slot
        });
        let is = &mut self.all[slot].1[gear];
        is.share += LEARNS * (at.share - is.share);
        if at.goes.is_finite() && at.goes > STANDS {
            is.goes = if is.goes > 0.0 { is.goes + LEARNS * (at.goes - is.goes) } else { at.goes };
        }
    }
}

/// One report of the title: its time (s), the share of the redline and the speed of the vehicle (m/s).
#[derive(Clone, Copy)]
struct Report {
    at: f64,
    share: f32,
    goes: f32,
}

/// The latest reports. They come 30 to 240 times a second, at irregular intervals.
struct Reports {
    all: [Report; 64],
    next: usize,
}

impl Reports {
    const NONE: Report = Report { at: -1e9, share: 0.0, goes: 0.0 };
    const NEW: Self = Self { all: [Self::NONE; 64], next: 0 };
    /// Shortest interval of those that are kept, and time after which the same values are a new report (s).
    const APART: f64 = 0.005;
    const SAME: f64 = 0.060;

    fn takes(&mut self, now: Report) {
        let last = self.all[(self.next + 63) % 64];
        if now.at - last.at >= Self::APART && (now.share != last.share || now.at - last.at >= Self::SAME) {
            self.all[self.next] = now;
            self.next = (self.next + 1) % 64;
        }
    }

    fn since(&self, at: f64) -> impl Iterator<Item = &Report> {
        self.all.iter().filter(move |one| one.at >= at)
    }

    /// Rise of a value per second: the slope of the line that fits its last `over` seconds best. 0: too few reports.
    fn rise(&self, at: f64, over: f64, of: impl Fn(&Report) -> f32) -> f64 {
        let [mut n, mut t, mut x, mut tt, mut tx] = [0.0; 5];
        for one in self.since(at - over) {
            let (a, b) = (one.at - at, f64::from(of(one)));
            (n, t, x, tt, tx) = (n + 1.0, t + a, x + b, tt + a * a, tx + a * b);
        }
        let under = n * tt - t * t;
        if n < 3.0 || under < 1e-7 { 0.0 } else { (n * tx - t * x) / under }
    }
}

/// What a roar leads to.
#[derive(Clone, Copy, PartialEq, Debug)]
enum To {
    /// A gear change at a known speed; whether it is due.
    Change(bool),
    /// The limiter, or a change that is not known yet.
    Top,
}

/// The present roar: what it leads to, how far it has climbed (0 to 1), and when it has reached its top (s).
struct On {
    to: To,
    climbs: f64,
    top: Option<f64>,
}

struct Roar {
    /// Time of the last call, and of the last one with an engine (s).
    last: f64,
    seen: f64,
    reports: Reports,
    /// The present vehicle and gear, and since when (s).
    vehicle: u64,
    gear: i32,
    changed: f64,
    /// Highest share in the last stretch of this gear; time of the last report close to it (s), and the speed at that time.
    best: f32,
    near: (f64, f32),
    on: Option<On>,
    /// When the last one has begun (s), whether another one has to wait until the revs have fallen, and since when the
    /// conditions for one are met (s).
    began: f64,
    spent: bool,
    since: Option<f64>,
    learned: Learned,
    lines: u32,
}

impl Roar {
    const NEW: Self = Self {
        last: 0.0, seen: -1e9, reports: Reports::NEW, vehicle: 0, gear: 0, changed: -1e9, best: 0.0, near: (-1e9, 0.0), on: None, began: -1e9, spent: false, since: None,
        learned: Learned::NEW, lines: 0,
    };

    /// `at`: time (s). `look`: None without a running engine and during a gear change.
    fn step(&mut self, look: Option<&Look>, at: f64) -> Now {
        let took = (at - self.last).clamp(0.0, 0.03);
        self.last = at;
        let Some(look) = look.filter(|look| look.share.is_finite()) else {
            self.ends(at, "no engine");
            (self.reports, self.since) = (Reports::NEW, None);
            if at - self.seen > FORGETS {
                self.gear = 0;
            }
            return Now::Rests;
        };
        self.seen = at;
        if look.gear != self.gear || look.vehicle != self.vehicle {
            self.changes(look, at);
        }
        self.reports.takes(Report { at, share: look.share, goes: look.goes });
        if look.share >= self.best || at - self.near.0 > OLD {
            self.best = look.share;
        }
        if look.share >= self.best - 0.02 {
            self.near = (at, look.goes);
        }
        if look.share < RESTS {
            self.spent = false;
        }
        let point = self.learned.of(look.vehicle, look.gear);
        // Time until the limiter is reached, and until the vehicle has the speed at which the gear changes (s).
        let [climbs, faster] = [self.reports.rise(at, OVER[0], |one| one.share), self.reports.rise(at, OVER[1], |one| one.goes)];
        // The share at which a gear changes is not that of the limiter; the two are only confused where the speed is not known.
        let limiter = if look.goes.is_finite() { FIRST } else { point.share };
        let to_the_top = if look.share >= limiter { 0.0 } else if climbs > RISES[0] { f64::from(limiter - look.share) / climbs } else { f64::MAX };
        let known = point.goes > 0.0 && look.goes < PAST * point.goes;
        let to_the_change = if known && faster > RISES[1] { (f64::from(point.goes - look.goes) / faster).max(0.0) } else { f64::MAX };
        if self.on.is_some() {
            return self.goes_on(look, at, took, limiter, [to_the_top, to_the_change]);
        }
        let floor = if point.goes > 0.0 && look.goes > STANDS { LIMITER } else { FLOOR };
        let change = known && (LATE..=LEADS + SURE[0]).contains(&to_the_change) && look.share >= FLOOR;
        let spins = look.goes > STANDS && if point.goes > 0.0 { look.goes < SPINS.0 * point.goes } else { look.gear == 1 && look.goes < SPINS.1 };
        let top = !self.spent && to_the_change >= FAR && to_the_top <= LEADS + SURE[1] && look.share >= floor && at - self.changed >= CALM && !spins;
        if !(change || top) || !roars(look) || look.pull < GAS[0] || at - self.began < AGAIN {
            self.since = None;
        } else if at - *self.since.get_or_insert(at) >= SURE[usize::from(!change)] {
            self.on = Some(On { to: if change { To::Change(false) } else { To::Top }, climbs: 0.0, top: None });
            (self.began, self.since) = (at, None);
            return Now::Roars(LEVELS[0]);
        }
        self.after(look)
    }

    /// What is felt without a roar.
    fn after(&self, look: &Look) -> Now {
        let stands = look.goes < STANDS;
        if self.spent && !stands && look.pull >= GAS[1] { Now::Silent } else { Now::Rests }
    }

    /// The present roar. `limiter`: its share of the redline; `left`: time until it is reached, and until the change (s).
    fn goes_on(&mut self, look: &Look, at: f64, took: f64, limiter: f32, left: [f64; 2]) -> Now {
        let Some(on) = &mut self.on else { return Now::Rests };
        if let To::Change(due) = &mut on.to {
            *due |= left[1] < LATE;
        }
        let (left, falls) = match on.to {
            To::Change(due) => (left[1], BREAKS[usize::from(!due)]),
            To::Top => (left[0], BREAKS[2]),
        };
        let recent = self.reports.since(at - RECENT).fold(look.share, |top, one| top.max(one.share));
        let away = on.to == To::Top && on.top.is_none() && left > OFF.0 && look.share < limiter - OFF.1;
        let over = on.top.is_some_and(|top| at - top >= HOLDS + FADES);
        let ends = if look.pull < GAS[1] {
            Some("the throttle is released")
        } else if look.share < recent - falls {
            Some("the revs fall")
        } else if away {
            // It has hardly begun: another one may follow soon.
            self.began = at - AGAIN + 0.5;
            Some("the limiter is far away")
        } else {
            over.then_some("no change")
        };
        if let Some(why) = ends {
            self.ends(at, why);
            self.spent = !away;
            return self.after(look);
        }
        if on.top.is_none() {
            // It arrives at its top with the change, and in any case within its usual duration.
            on.climbs = (on.climbs + took * ((1.0 - on.climbs) / left.max(1e-3)).clamp(1.0 / LEADS, 1.0 / LEAST)).min(1.0);
            on.top = (on.climbs >= 1.0).then_some(at);
        }
        let level = LEVELS[0] + (LEVELS[1] - LEVELS[0]) * (on.climbs as f32).powf(COURSE);
        let fades = on.top.map_or(0.0, |top| ((at - top - HOLDS) / FADES).clamp(0.0, 1.0));
        Now::Roars(level + 20.0 * (1.0 - fades as f32).max(1e-3).log10())
    }

    /// Another gear, or another vehicle.
    fn changes(&mut self, look: &Look, at: f64) {
        if look.vehicle == self.vehicle && look.gear > self.gear && self.gear > 0 && self.best >= FLOOR && at - self.near.0 < OLD && look.pull >= OPEN {
            self.learned.takes(self.vehicle, self.gear, Point { share: self.best, goes: self.near.1 });
            if measure::ON && self.lines < 300 {
                let is = self.learned.of(self.vehicle, self.gear);
                tracing::info!("TEST roar: gear {} of {} changed at {:.1} m/s and {:.3} of the redline; expected from now on: {:.1} m/s, {:.3}", self.gear, look.gears, self.near.1, self.best, is.goes, is.share);
            }
        }
        self.ends(at, "another gear");
        (self.vehicle, self.gear, self.changed) = (look.vehicle, look.gear, at);
        (self.reports, self.best, self.near, self.spent, self.since) = (Reports::NEW, look.share, (at, look.goes), false, None);
    }

    fn ends(&mut self, at: f64, why: &str) {
        let Some(on) = self.on.take() else { return };
        self.spent = true;
        if measure::ON && self.lines < 300 && on.climbs > 0.2 {
            self.lines += 1;
            tracing::info!("TEST roar: {:.2} s in gear {}, to {:?}, climbed to {:.0}%, up to {:.3} of the redline, {:.1} m/s; ended: {why}", at - self.began, self.gear, on.to, 100.0 * on.climbs, self.best, self.near.1);
        }
    }
}

/// The present level (the bits of a number; below 0: [`Now::Silent`]; 0: [`Now::Rests`]), and the time of this report (µs).
static NOW: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Time after which a report has expired (µs).
const EXPIRES: u64 = 150_000;

/// `now`: time (µs, see [`recoil::micros`]), which must not decrease between calls.
pub(crate) fn step(look: Option<&Look>, now: u64) {
    if crate::haptics::roar::wanted().is_none() {
        return;
    }
    static ROAR: Mutex<Roar> = Mutex::new(Roar::NEW);
    let is = match ROAR.lock().unwrap_or_else(|e| e.into_inner()).step(look, now as f64 / 1e6) {
        Now::Rests => 0.0,
        Now::Silent => -1.0,
        Now::Roars(level) => level.max(0.1),
    };
    NOW.iter().zip([is.to_bits().into(), now]).for_each(|(to, x)| to.store(x, Relaxed));
}

pub(crate) fn now() -> Now {
    let [is, at] = NOW.each_ref().map(|x| x.load(Relaxed));
    let is = if recoil::micros().saturating_sub(at) < EXPIRES { f32::from_bits(is as u32) } else { 0.0 };
    if is > 0.0 { Now::Roars(is) } else if is < 0.0 { Now::Silent } else { Now::Rests }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOK: Look = Look { share: 0.0, pull: 255, gear: 1, gears: 5, only: false, top: false, bike: false, goes: 0.0, vehicle: 7 };
    /// Speeds at the redline in each gear, and at which each of them changes (m/s); and the time from the beginning of a change, at which the
    /// revs fall, until the new gear is reported (s).
    const REDLINE: [f32; 5] = [12.4, 20.6, 29.5, 39.0, 52.0];
    const CHANGES: [f32; 4] = [11.7, 19.6, 28.3, 37.4];
    const TAKES: f64 = 0.40;

    /// One roar: its gear, its beginning and its end relative to the change of that gear (s), and its level at the end (dB).
    #[derive(Debug)]
    struct Heard {
        gear: i32,
        from: f64,
        to: f64,
        level: f32,
        least: f32,
    }

    /// A car sets off with this acceleration (m/s² in first gear, less in the higher ones), reported `fps` times per second at irregular
    /// intervals, until it is at its top speed. The revs vary with the slip of the wheels, as measured.
    fn drives(roar: &mut Roar, from: f64, hard: f32, fps: f64) -> Vec<Heard> {
        let (mut goes, mut gear, mut change, mut all): (f32, usize, Option<f64>, Vec<Heard>) = (3.0, 0, None, Vec::new());
        let (mut report, mut look, mut on, mut n) = (from, LOOK, None::<(f64, f32, f32)>, 0u32);
        let mut changed = vec![];
        let mut found: Vec<(i32, f64, f64, f32, f32)> = vec![];
        for ms in 0..60_000 {
            let at = from + 0.001 * f64::from(ms);
            goes += if change.is_some() { 0.0 } else { 0.001 * hard * [1.0, 0.75, 0.5, 0.36, 0.25][gear] * (1.0 - (goes / 51.5).powi(4)) };
            if change.is_none() && gear < 4 && goes >= CHANGES[gear] {
                change = Some(at);
                changed.push(at);
            }
            let falls = change.map_or(0.0, |since| ((at - since) / 0.3).min(1.0) as f32);
            let slip = 1.0 + 0.003 * (31.0 * at as f32).sin();
            let share = goes / REDLINE[gear] * slip;
            let share = if gear < 4 { share + (goes / REDLINE[gear + 1] - share) * falls } else { share };
            if change.is_some_and(|since| at - since >= TAKES) {
                (gear, change) = (gear + 1, None);
            }
            if at >= report {
                n += 1;
                report += (1.0 + 0.3 * f64::from(n % 3) - 0.3) / fps;
                look = Look { share, goes, gear: gear as i32 + 1, top: gear == 4, ..LOOK };
            }
            if ms % 5 == 0 {
                match (roar.step(Some(&look), at), &mut on) {
                    (Now::Roars(level), Some((_, last, least))) => (*last, *least) = (level, least.min(look.share)),
                    (Now::Roars(level), on) => *on = Some((at, level, look.share)),
                    (_, on) => {
                        if let Some((began, level, least)) = on.take() {
                            found.push((look.gear, began, at, level, least));
                        }
                    }
                }
            }
        }
        for (gear, began, ended, level, least) in found {
            let change = changed.get(gear as usize - 1).copied().unwrap_or(f64::NAN);
            all.push(Heard { gear, from: began - change, to: ended - change, level, least });
        }
        all
    }

    /// Once the vehicle is known, there is one roar before each change, a fifth of a second long, at its strongest as the revs begin to fall, and
    /// over at once. Nothing in the highest gear.
    #[test]
    fn it_climbs_until_the_gear_changes() {
        for fps in [30.0, 60.0, 144.0] {
            for hard in [3.0, 5.0, 9.0] {
                let mut roar = Roar::NEW;
                let first = drives(&mut roar, 100.0, hard, fps);
                drives(&mut roar, 200.0, hard, fps);
                let known = drives(&mut roar, 300.0, hard, fps);
                println!("{fps} per second, {hard} m/s2: {} at first, then {:?}", first.len(), known.iter().map(|one| format!("{} {:.2} to {:.2} s, {:.0} dB, from {:.2}", one.gear, one.from, one.to, one.level, one.least)).collect::<Vec<_>>());
                assert!(first.iter().chain(&known).all(|one| (1..5).contains(&one.gear) && one.least >= FLOOR - 0.02), "{first:?}");
                // A gear that is over within 1.5 s has no roar of its own if the last one had one.
                assert!((2..=4).contains(&known.len()), "{fps} {hard}: {known:?}");
                for one in &known {
                    // First gear needs less than 0.1 s from there to its change.
                    assert!((-0.30..-0.01).contains(&one.from) && (0.0..0.10).contains(&one.to) && one.level > if one.from > -0.10 { 33.0 } else { 38.0 }, "{fps} {hard}: {one:?}");
                }
            }
        }
    }

    /// Reports of the same state for some time: the level by the time, every 5 ms.
    fn holds(roar: &mut Roar, from: f64, seconds: f64, look: impl Fn(f64) -> Look) -> Vec<Now> {
        (0..(200.0 * seconds) as i32).map(|i| roar.step(Some(&look(0.005 * f64::from(i))), from + 0.005 * f64::from(i))).collect()
    }

    /// Revs that climb from half of the redline to it within a second at a standstill, and stay there.
    fn revs_up(t: f64, gear: i32) -> Look {
        Look { share: (0.5 + 0.5 * t).min(1.0) as f32 + 0.004 * (90.0 * t as f32).sin(), gear, ..LOOK }
    }

    #[test]
    fn at_the_limiter_it_roars_once() {
        let mut roar = Roar::NEW;
        let all = holds(&mut roar, 10.0, 8.0, |t| revs_up(t, 1));
        let on: Vec<usize> = (0..all.len()).filter(|&i| matches!(all[i], Now::Roars(_))).collect();
        let long = 0.005 * (on[on.len() - 1] - on[0]) as f64;
        println!("from {:.2} s on for {long:.2} s", 0.005 * on[0] as f64);
        assert!(on.windows(2).all(|i| i[1] == i[0] + 1) && (0.20..0.45).contains(&long) && on[0] >= 160, "one, and only close to the redline: {long:.2} s from {:.2} s on", 0.005 * on[0] as f64);
        assert!(all[on[on.len() - 1] + 1..].iter().all(|now| *now == Now::Rests), "the engine is felt as before at a standstill");
        let mut moves = Roar::NEW;
        let all = holds(&mut moves, 10.0, 8.0, |t| Look { goes: 8.0, ..revs_up(t, 1) });
        let last = all.iter().rposition(|now| matches!(now, Now::Roars(_))).unwrap();
        assert!(all[last + 1..].iter().all(|now| *now == Now::Silent), "nothing of the engine at the limiter while the vehicle moves");
        // Wheels that spin as the vehicle sets off, in a vehicle that is not known yet and in one whose first gear changes at 14 m/s.
        let known = Roar { learned: Learned { all: [(7, [Point { share: 0.97, goes: 14.0 }; 12]); 16], next: 0 }, ..Roar::NEW };
        for (mut roar, goes) in [(Roar::NEW, 5.0), (known, 11.0)] {
            assert!(holds(&mut roar, 10.0, 4.0, |t| Look { goes, ..revs_up(t, 1) }).iter().all(|now| *now == Now::Rests), "{goes}");
        }
        // Again once the revs have been lower, but not twice within 1.5 s.
        holds(&mut roar, 18.0, 0.3, |_| Look { share: 0.4, ..LOOK });
        assert!(holds(&mut roar, 18.3, 2.0, |t| revs_up(t, 1)).iter().any(|now| matches!(now, Now::Roars(_))));
        let mut roar = Roar::NEW;
        let quick = holds(&mut roar, 50.0, 6.0, |t| Look { share: if t % 0.6 < 0.3 { 0.97 } else { 0.4 }, ..LOOK });
        let begins: Vec<usize> = (1..quick.len()).filter(|&i| matches!(quick[i], Now::Roars(_)) && !matches!(quick[i - 1], Now::Roars(_))).collect();
        assert!(begins.windows(2).all(|i| i[1] - i[0] >= 300), "{begins:?}");
    }

    #[test]
    fn nothing_without_another_gear_and_without_gas() {
        let quiet = |of: fn(f64) -> Look| {
            let mut roar = Roar::NEW;
            holds(&mut roar, 10.0, 5.0, of).iter().all(|now| *now == Now::Rests)
        };
        assert!(!quiet(|t| revs_up(t, 1)));
        assert!(quiet(|t| Look { top: true, ..revs_up(t, 5) }), "the highest gear");
        assert!(quiet(|t| revs_up(t, -1)), "reverse");
        assert!(quiet(|t| Look { only: true, gears: 1, ..revs_up(t, 1) }) && quiet(|t| Look { gears: 0, ..revs_up(t, 1) }), "no gears");
        assert!(quiet(|t| Look { pull: 20, ..revs_up(t, 1) }), "no gas");
        assert!(quiet(|t| Look { share: f32::NAN, ..revs_up(t, 1) }));
        let mut roar = Roar::NEW;
        assert_eq!(roar.step(None, 5.0), Now::Rests);
    }

    #[test]
    fn each_change_corrects_what_is_known_by_half() {
        let mut learned = Learned::NEW;
        assert_eq!(learned.of(7, 2), Point { share: 0.97, goes: 0.0 });
        learned.takes(7, 2, Point { share: 0.91, goes: 20.0 });
        learned.takes(7, 2, Point { share: 0.94, goes: 21.0 });
        assert!((learned.of(7, 2).share - 0.94).abs() < 1e-5 && learned.of(7, 2).goes == 20.5 && learned.of(7, 3) == Point::FIRST && learned.of(8, 2) == Point::FIRST);
        // Only the latest vehicles are kept.
        (100..116).for_each(|vehicle| learned.takes(vehicle, 1, Point { share: 0.9, goes: 9.0 }));
        assert!(learned.of(7, 2) == Point::FIRST && learned.of(115, 1) != Point::FIRST);
        learned.takes(7, 40, Point { share: 0.9, goes: 9.0 });
        learned.takes(7, -1, Point { share: 0.9, goes: 9.0 });
    }
}
