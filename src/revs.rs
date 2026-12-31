//! The engine at high revs beats against the finger on the throttle. With the engine speed the beats become faster and
//! stronger. At the redline the fuel cut-off follows: the pedal gives way for a moment, and a group of two to four hard
//! blows comes; then a pause, and the next group, of another number and at another interval.
//!
//! Against a finger that holds the throttle at its end stop, a resistance below the force of the finger changes nothing.
//! From the middle of the range on, the blows therefore have the full strength of the motor, whatever resistance the
//! pedal has, and are graded by their length. Between two blows the pedal is as it is without this effect. No vibration,
//! as a vibrating trigger has no resistance and feels empty while it is held.
//!
//! The rhythm depends on nothing but the engine speed, the throttle, the gear and the time, so equal driving always
//! feels equal. A stretch that lasts becomes weaker.

use std::sync::Mutex;

use crate::haptics::{measure, power, recoil};

/// What the effect depends on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Look {
    /// Engine speed as a share of the redline.
    pub share: f32,
    /// Position of the throttle.
    pub pull: u8,
    pub gear: i32,
    /// Number of forward gears; 0: not known.
    pub gears: i32,
    /// The vehicle has only one forward gear.
    pub only: bool,
    /// This is the highest one: near its redline the vehicle is at its top speed.
    pub top: bool,
    pub bike: bool,
    /// Speed of the vehicle (m/s; not a number: not known), and a number for its model and its engine.
    pub goes: f32,
    pub vehicle: u64,
}

/// The effect as configured.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct How {
    /// Strength (1: the levels below; 0: off).
    pub strong: f32,
    /// In first gear and in reverse; only in first gear; in second gear too; in every gear.
    pub gears: u8,
}

impl How {
    /// None of it for a type of vehicle that is without the effects of this mod.
    pub(crate) fn of(o: &crate::trigger::Options, bike: bool) -> Self {
        const LEVELS: [f32; 4] = [0.0, 0.65, 1.0, 1.35];
        let level = if o.vehicles[usize::from(bike)] < 2 { 0 } else if bike { o.bike_rev_limit } else { o.rev_limit };
        Self { strong: LEVELS[usize::from(level.min(3))], gears: o.rev_gears }
    }

    fn takes(self, gear: i32) -> bool {
        match gear {
            1 => true,
            -1 => self.gears != 1,
            2 => self.gears >= 2,
            _ => gear > 2 && self.gears >= 3,
        }
    }
}

/// Values of [`crate::feel::Now::rev_limit`]: 0 outside the range, the pedal without addition, the pedal free. Others are
/// the resistance added during a blow, in half steps of the controller.
pub(crate) const PAUSE: u8 = u8::MAX - 1;
pub(crate) const CUT: u8 = u8::MAX;
/// The full strength of the motor, on any pedal.
const MOST: u8 = 16;

/// Range of the beats, as a share of the redline: its beginning, and its end, from which on they are at their strongest.
/// Setting off, an ordinary car changes to second gear at 0.86 to 0.94, so that there are only a few of them before the
/// change. A stretch ends [`LEAVES`] below its beginning.
const FROM: f32 = 0.90;
const FULL: f32 = 0.96;
const LEAVES: f32 = 0.03;
/// Values at both ends of the range: beats per second, those of a motorcycle, and the strength ([`blow`]).
const RATES: [f32; 2] = [9.0, 13.0];
const BIKES: [f32; 2] = [10.5, 15.0];
const LOUD: [f32; 2] = [2.0, 3.9];
/// Beats below this strength are omitted.
const LEAST: f32 = 0.5;
/// Range of the throttle over which the beats gain their strength, and the share at its beginning. A stretch goes on until
/// the throttle is [`KICKED`] below that, as each blow moves it back a little. And the position from which on the engine is
/// held at its redline, and the one below which it is not any more.
const GAS: [f32; 2] = [60.0, 180.0];
const KICKED: f32 = 20.0;
const LIGHT: f32 = 0.4;
const HOLDS: [u8; 2] = [170, 140];

/// The cut-off begins this long (s) after the first of these shares has been reached, and ends below the second: an
/// engine at its redline varies by 1 to 3%.
const LIMIT: [f32; 2] = [0.97, 0.945];
const TOUCHES: f64 = 0.10;
/// The groups of blows: number of blows; time between two of them (s; a motorcycle's are closer); pause after a group,
/// more than twice as long; and the least pause between the last beat and the first group.
const BLOWS: [f64; 2] = [2.0, 4.0];
const APART: [f64; 2] = [0.062, 0.068];
const CLOSER: f64 = 0.94;
const PAUSES: [f64; 2] = [0.170, 0.250];
const FIRST: f64 = 0.140;
/// Strength of the first blow of a group, and of the others.
const HARD: f32 = 6.0;
const OTHERS: [f32; 2] = [5.0, 5.7];
/// The pedal gives way for this long before the first blow of a group (µs). The blow is generated this much earlier (s).
const GIVES: u64 = 40_000;
const AHEAD: f64 = 0.045;

/// Time after which a stretch without a new maximum of the engine speed settles, and at which it has settled (s); and
/// what remains of its strength: at a standstill with spinning wheels; and in reverse, from third gear on and in vehicles
/// with a single gear, where the engine stays at these revs for as long as the vehicle is at its top speed. A maximum
/// counts as new if it is higher by [`RISES`], and for [`STILL`] (s). Time out of the range after which a stretch is a new
/// one (s).
const SETTLES: [f64; 2] = [2.5, 3.5];
const REMAINS: [f32; 2] = [0.6, 0.0];
const RISES: f32 = 0.004;
const STILL: f64 = 0.15;
const FRESH: f64 = 1.0;

/// Duration for which the full power of the motors is requested with each beat (ms).
const POWER: u32 = 600;

/// Value for a position `x` (0 to 1) between two others.
fn mix([from, to]: [f32; 2], x: f32) -> f32 {
    from + (to - from) * x
}

/// The `n`th value of a sequence in `range`. None of them comes twice, and successive ones are far apart: those with the
/// golden ratio by more than a third of the range.
fn unlike(n: u32, ratio: f64, [from, to]: [f64; 2]) -> f64 {
    from + (to - from) * (f64::from(n) * ratio).fract()
}
const GOLDEN: f64 = 0.618_034;
const PLASTIC: [f64; 2] = [0.754_878, 0.569_840];

// ---- The rhythm ------------------------------------------------------------

/// One beat as generated.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Made {
    /// Its moment (s), and its strength.
    at: f64,
    loud: f32,
    /// The first blow of a group: the pedal gives way before it.
    first: bool,
}

/// A group of blows at the redline.
struct Group {
    /// When the next blow comes, the number of those left, and the time between two of them (s).
    next: f64,
    left: u32,
    apart: f64,
    first: bool,
}

struct Revs {
    last: f64,
    /// When the range was left; None within it.
    out: Option<f64>,
    gear: i32,
    /// Highest share in this gear, when it was reached, and the time without a higher one (s).
    best: f32,
    rose: f64,
    held: f64,
    /// Position between the last beat and the next one, 0 to 1; moment of the last beat (s); and number of beats and of
    /// groups so far.
    turn: f32,
    beat: f64,
    beats: u32,
    groups: u32,
    /// Since when the engine touches the redline, and the group of blows there.
    touch: Option<f64>,
    group: Option<Group>,
}

impl Revs {
    const NEW: Self = Self { last: 0.0, out: Some(0.0), gear: 0, best: 0.0, rose: 0.0, held: 0.0, turn: 0.0, beat: 0.0, beats: 0, groups: 0, touch: None, group: None };

    /// Strength of the current stretch, 0 to 1.
    fn fresh(&self, look: &Look) -> f32 {
        let gone = ((self.held - SETTLES[0]) / (SETTLES[1] - SETTLES[0])).clamp(0.0, 1.0) as f32;
        1.0 - gone * (1.0 - REMAINS[usize::from(look.only || !matches!(look.gear, 1 | 2))])
    }

    /// `at`: time (s). `look`: None without a running engine. Returns whether the engine is within the range, and the
    /// beat that is due.
    fn step(&mut self, look: Option<Look>, how: How, at: f64) -> (bool, Option<Made>) {
        let took = (at - self.last).clamp(0.0, 0.1);
        self.last = at;
        let [below, back] = if self.out.is_none() { [LEAVES, KICKED] } else { [0.0; 2] };
        let within = |l: &Look| l.share.is_finite() && l.share >= FROM - below && f32::from(l.pull) > GAS[0] - back && how.takes(l.gear) && how.strong > 0.0;
        let Some(look) = look.filter(within) else {
            let since = *self.out.get_or_insert(at);
            (self.touch, self.group) = (None, None);
            if at - since >= FRESH {
                (self.best, self.held) = (0.0, 0.0);
            }
            return (false, None);
        };
        if look.gear != self.gear {
            (self.gear, self.best, self.held, self.touch, self.group) = (look.gear, 0.0, 0.0, None, None);
        }
        if look.share > self.best + RISES {
            (self.best, self.rose) = (look.share, at);
        } else if at - self.rose > STILL {
            self.held += took;
        }
        let from = FROM;
        let x = ((look.share - from) / (FULL - from)).clamp(0.0, 1.0);
        let rate = mix(if look.bike { BIKES } else { RATES }, x);
        let since = |beat: f64| ((at - beat) as f32 * rate).min(1.0);
        if self.out.take().is_some() {
            // A stretch begins with a beat, unless the last one was a moment ago.
            self.turn = since(self.beat);
        }
        if look.share < LIMIT[1] || look.pull < HOLDS[1] {
            if self.group.take().is_some() {
                self.turn = since(self.beat);
            }
            self.touch = None;
        } else if look.share >= LIMIT[0] && look.pull >= HOLDS[0] {
            let touch = *self.touch.get_or_insert(at);
            if self.group.is_none() && at - touch >= TOUCHES {
                self.group = Some(self.next_group(look.bike, (at + AHEAD).max(self.beat + FIRST)));
            }
        }
        let gas = ((f32::from(look.pull) - GAS[0]) / (GAS[1] - GAS[0])).clamp(0.0, 1.0);
        let by = how.strong * self.fresh(&look) * mix([LIGHT, 1.0], gas);
        let made = match &mut self.group {
            Some(group) if at < group.next - if group.first { AHEAD } else { 0.0 } => return (true, None),
            Some(group) => {
                let loud = if group.first { HARD } else { unlike(self.beats, GOLDEN, OTHERS.map(f64::from)) as f32 };
                let made = Made { at: group.next.max(at - 0.02), loud: loud * by, first: group.first };
                (group.left, group.next, group.first) = (group.left - 1, made.at + group.apart, false);
                if group.left == 0 {
                    let pause = unlike(self.groups, PLASTIC[0], PAUSES);
                    self.group = Some(self.next_group(look.bike, made.at + pause));
                }
                made
            }
            None => {
                self.turn += rate * took as f32;
                if self.turn < 1.0 {
                    return (true, None);
                }
                self.turn = (self.turn - 1.0).min(0.5);
                // The strength is perceived by ratio.
                let loud = LOUD[0] * (LOUD[1] / LOUD[0]).powf(x);
                Made { at: at - f64::from(self.turn / rate).min(took).min(0.02), loud: loud * by, first: false }
            }
        };
        (self.beat, self.beats) = (made.at, self.beats.wrapping_add(1));
        (true, Some(made).filter(|made| made.loud >= LEAST))
    }

    /// The next group, whose first blow comes at `next`.
    fn next_group(&mut self, bike: bool, next: f64) -> Group {
        self.groups = self.groups.wrapping_add(1);
        let many = unlike(self.groups, GOLDEN, [BLOWS[0], BLOWS[1] + 1.0]) as u32;
        let apart = unlike(self.groups, PLASTIC[1], APART) * if bike { CLOSER } else { 1.0 };
        Group { next, left: many, apart, first: true }
    }
}

// ---- The throttle ----------------------------------------------------------

/// The blow of the throttle for a beat of this strength: the resistance that it adds (half steps), and its
/// duration (µs). The motor takes about 25 ms to reach its force. Whole steps only: half steps need a lower power of the
/// motors.
fn blow(loud: f32) -> (u8, u64) {
    const FIRM: f32 = 2.0;
    if loud < FIRM { ((4.0 + 1.5 * loud).round() as u8 * 2, 30_000) } else { (MOST, 30_000 + (4_000.0 * (loud - FIRM).min(2.0)) as u64) }
}

/// A blow of the throttle that is still to come, or active.
#[derive(Clone, Copy)]
struct Blow {
    /// When it is to be felt (µs), its resistance and its duration.
    at: u64,
    more: u8,
    long: u64,
    first: bool,
}

struct Beats {
    revs: Revs,
    blows: Vec<Blow>,
    told: Told,
}

impl Beats {
    const NEW: Self = Self { revs: Revs::NEW, blows: Vec::new(), told: Told::NEW };

    /// `now`: time (µs, see [`recoil::micros`]). `finger`: time from a command to the throttle to its movement (µs).
    /// Returns the state for [`crate::feel::Now::rev_limit`], and whether a stretch or a beat has begun.
    fn step(&mut self, look: Option<Look>, how: How, now: u64, finger: u64) -> (u8, bool) {
        let was = self.revs.out.is_none();
        let (there, made) = self.revs.step(look, how, now as f64 / 1e6);
        if !there {
            // Over at once.
            self.blows.clear();
        }
        let begins = there && !was;
        if begins {
            self.told.begins(look, now);
        }
        if let Some(made) = made {
            // Later than the engine by the latency of the throttle.
            let at = (made.at * 1e6) as u64 + finger + 5_000;
            let (more, long) = blow(made.loud);
            self.blows.push(Blow { at, more, long, first: made.first });
            self.told.beat(&made);
        }
        // When the throttle is told.
        let from = |blow: &Blow| blow.at.saturating_sub(finger);
        self.blows.retain(|blow| now < from(blow) + blow.long);
        let on = self.blows.iter().find(|blow| now >= from(blow)).map(|blow| blow.more);
        let free = self.blows.iter().any(|blow| blow.first && now + GIVES >= from(blow));
        let there = there || !self.blows.is_empty();
        if let Some(look) = look.filter(|_| there) {
            self.told.most[1] = self.told.most[1].max(look.share);
        } else if !there {
            self.told.ends(look, now);
        }
        (on.or(free.then_some(CUT)).unwrap_or(if there { PAUSE } else { 0 }), begins || made.is_some())
    }
}

/// The state for [`crate::feel::Now::rev_limit`].
pub(crate) fn now(look: Option<Look>, how: How) -> u8 {
    static BEATS: Mutex<Beats> = Mutex::new(Beats::NEW);
    let mut beats = BEATS.lock().unwrap_or_else(|e| e.into_inner());
    // Read while the lock is held: several threads call this, and the time must not decrease between calls.
    let now = recoil::micros();
    // The roar before a gear change, which is independent of the beats.
    crate::roar::step(look.as_ref(), now);
    let (value, begins) = beats.step(look, how, now, recoil::finger());
    if begins {
        // A beat needs the full power of the triggers' motors.
        power::full(POWER);
    }
    value
}

/// Diagnostic record of one stretch: its beginning, its number of beats and of groups, its strongest beat and its highest
/// engine speed.
struct Told {
    since: Option<u64>,
    beats: u32,
    groups: u32,
    most: [f32; 2],
    lines: u32,
}

impl Told {
    const NEW: Self = Self { since: None, beats: 0, groups: 0, most: [0.0; 2], lines: 0 };

    fn begins(&mut self, look: Option<Look>, now: u64) {
        if self.since.is_none() {
            *self = Self { since: Some(now), lines: self.lines + 1, ..Self::NEW };
            if measure::ON && self.lines < 200 {
                tracing::info!("TEST revs: begin, {look:?}");
            }
        }
    }

    fn beat(&mut self, made: &Made) {
        self.beats += 1;
        self.groups += u32::from(made.first);
        self.most[0] = self.most[0].max(made.loud);
    }

    fn ends(&mut self, look: Option<Look>, now: u64) {
        let Some(since) = self.since.take() else { return };
        if measure::ON && self.lines < 200 {
            let Self { beats, groups, most: [loud, share], .. } = self;
            tracing::info!("TEST revs: end after {:.2} s, {beats} beats, {groups} groups, up to {loud:.1} strong, up to {share:.2} of the redline, {look:?}", (now - since) as f64 / 1e6);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOK: Look = Look { share: 0.0, pull: 255, gear: 1, gears: 5, only: false, top: false, bike: false, goes: f32::NAN, vehicle: 1 };
    const HOW: How = How { strong: 1.0, gears: 0 };
    /// Latency of the throttle (µs).
    const FINGER: u64 = 14_000;

    /// A drive as it is felt.
    struct Felt {
        /// The beats: when they are due at the finger (ms), and their strength.
        beats: Vec<(f64, f32)>,
        /// The movements of the throttle: when they begin (ms), how long they last, and their value.
        finger: Vec<(f64, f64, u8)>,
    }

    impl Felt {
        /// Strength of the strongest beat between two times (ms).
        fn top(&self, from: f64, to: f64) -> f32 {
            self.beats.iter().filter(|beat| (from..to).contains(&beat.0)).fold(0.0, |top, beat| top.max(beat.1))
        }

        /// The blows of the throttle (ms).
        fn blows(&self) -> Vec<f64> {
            self.finger.iter().filter(|f| (1..PAUSE).contains(&f.2)).map(|f| f.0).collect()
        }

        fn cuts(&self) -> Vec<f64> {
            self.finger.iter().filter(|f| f.2 == CUT).map(|f| f.0).collect()
        }
    }

    /// The beats over `long` seconds, with the engine read `fps` times per second.
    fn drive(how: How, long: f64, fps: f64, look: impl Fn(f64) -> Option<Look>) -> Felt {
        let (mut throttle, mut revs) = (Beats::NEW, Revs::NEW);
        let (began, mut beats, mut finger, mut was) = (5_000_000u64, Vec::new(), Vec::new(), 0);
        (throttle.step(None, how, began - 5000, FINGER), revs.step(None, how, (began - 5000) as f64 / 1e6));
        for ms in (0..(long * 1000.0) as u64 + 400).step_by(5) {
            let (now, t) = (began + 1000 * ms, ms as f64 / 1000.0);
            let is = look((t * fps).floor() / fps).filter(|_| t < long);
            beats.extend(revs.step(is, how, now as f64 / 1e6).1.map(|made| ((made.at * 1e6 - began as f64 + FINGER as f64) / 1000.0 + 5.0, made.loud)));
            let value = throttle.step(is, how, now, FINGER).0;
            // The measured latency of the throttle includes half a step of the thread that sends the effects.
            let at = (ms as f64) + FINGER as f64 / 1000.0 - 2.5;
            if value != std::mem::replace(&mut was, value) {
                if let Some((from, long, _)) = finger.last_mut() {
                    *long = at - *from;
                }
                finger.push((at, 0.0, value));
            }
        }
        Felt { beats, finger }
    }

    /// Engine speed of an ordinary car in first and in second gear, by the speed of the vehicle (m/s), as measured. The
    /// gear changes at the end of the first list.
    const GEARS: [&[(f64, f64)]; 2] = [&[(0.0, 0.12), (3.5, 0.30), (5.6, 0.47), (7.5, 0.61), (10.5, 0.90), (11.0, 0.92)], &[(11.0, 0.53), (18.0, 0.84), (24.0, 0.99), (40.0, 0.99)]];

    /// A start with this acceleration (m/s²), with the throttle at its end.
    fn start(faster: f64) -> impl Fn(f64) -> Option<Look> {
        move |t| {
            let speed = (faster * t).min(39.0);
            let gear = usize::from(speed >= 11.0);
            let to = GEARS[gear].iter().position(|at| at.0 > speed).unwrap();
            let [(from, low), (to, high)] = [GEARS[gear][to - 1], GEARS[gear][to]];
            Some(Look { share: (low + (high - low) * (speed - from) / (to - from)) as f32, gear: gear as i32 + 1, ..LOOK })
        }
    }

    /// Prints a course: the time, the beats per second, the blow of the throttle, and its strength.
    fn table(name: &str, felt: &Felt) {
        println!("{name}\n  time  per s  R2 (of 8, ms)  strength");
        let blows: Vec<_> = felt.finger.iter().filter(|f| f.2 < PAUSE && f.2 > 0).collect();
        for (n, (at, long, more)) in blows.iter().enumerate() {
            let rate = n.checked_sub(1).map_or(0.0, |n| 1000.0 / (at - blows[n].0));
            println!("{:6.2} {rate:6.1} {:5} {long:5.0} {:10.1}", at / 1000.0, more / 2, felt.top(at - 20.0, at + 20.0));
        }
    }

    /// Setting off: a few beats directly before the change of gears, however fast the start is and at any frame rate.
    #[test]
    fn a_start_has_a_few_beats_before_the_change_of_gears() {
        for (faster, beats) in [(5.0, 1..=2), (3.4, 1..=3), (1.8, 3..=5)] {
            for fps in [27.0, 60.0] {
                let felt = drive(HOW, 11.0 / faster + 0.6, fps, start(faster));
                let (blows, name) = (felt.blows(), format!("start with {faster} m/s2 at {fps} FPS"));
                if fps == 60.0 {
                    table(&name, &felt);
                }
                assert!(beats.contains(&blows.len()) && felt.cuts().is_empty(), "{name}: {} beats", blows.len());
                let apart: Vec<f64> = blows.windows(2).map(|w| w[1] - w[0]).collect();
                assert!(apart.iter().all(|ms| (75.0..125.0).contains(ms)), "{name}: {apart:?}");
                let tops: Vec<f32> = blows.iter().map(|at| felt.top(at - 20.0, at + 20.0)).collect();
                assert!(tops.windows(2).all(|w| w[1] > 0.97 * w[0]) && (1.7..2.6).contains(&tops[0]) && tops[tops.len() - 1] < 4.2, "{name}: {tops:?}");
                let more: Vec<u8> = felt.finger.iter().map(|f| f.2).filter(|v| (1..PAUSE).contains(v)).collect();
                assert!(more.iter().all(|v| *v == MOST), "{name}: {more:?}");
                // The change of gears ends it in the next frame of the title.
                let shift = 11_000.0 / faster + 1000.0 / fps;
                assert!(blows[blows.len() - 1] < shift + 22.0 && felt.finger.last().map(|f| f.2) == Some(0), "{name}: {blows:?}");
            }
        }
    }

    /// With the choice "every gear", second gear has a crescendo of its own from 0.90 on, and the blows at the redline until
    /// the next change of gears.
    #[test]
    fn the_other_gears_have_their_own_crescendo() {
        let felt = drive(How { gears: 3, ..HOW }, 24.6 / 3.4, 60.0, start(3.4));
        table("first and second gear", &felt);
        // First gear ends at 3.2 s. Second gear is at 0.90 after 6.0 s, and at 0.97 after 6.8 s.
        let blows = felt.blows();
        let second: Vec<f64> = blows.iter().copied().filter(|at| *at > 3400.0).collect();
        assert!((6000.0..6200.0).contains(&second[0]) && (10..=18).contains(&second.len()), "{second:?}");
        assert!(felt.top(3500.0, 6000.0) == 0.0 && felt.cuts().len() == 1 && felt.cuts()[0] > 6900.0, "{:?}", felt.cuts());
    }

    /// From a standstill with spinning wheels: at the redline within 1 s and held there.
    #[test]
    fn at_the_redline_the_groups_hammer() {
        let course = |t: f64| Some(Look { share: (0.12 + 1.1 * t).min(0.985 + 0.012 * (t * 31.0).sin()) as f32, ..LOOK });
        for fps in [27.0, 60.0] {
            let (felt, name) = (drive(HOW, 6.0, fps, course), format!("redline at {fps} FPS"));
            if fps == 60.0 {
                table(&name, &felt);
            }
            let (blows, cuts) = (felt.blows(), felt.cuts());
            // Each group follows the moment in which the pedal gives way.
            let groups: Vec<Vec<f64>> = cuts.iter().enumerate().map(|(n, cut)| {
                let next = cuts.get(n + 1).copied().unwrap_or(9e9);
                blows.iter().copied().filter(|at| *at > *cut && *at < next).collect()
            }).collect();
            assert!((14..=22).contains(&groups.len()), "{name}: {} groups", groups.len());
            for (n, group) in groups[..groups.len() - 1].iter().enumerate() {
                assert!((2..=4).contains(&group.len()) && (35.0..=45.0).contains(&(group[0] - cuts[n])), "{name}: {group:?} after {}", cuts[n]);
                assert!(group.windows(2).all(|w| (55.0..=75.0).contains(&(w[1] - w[0]))), "{name}: {group:?}");
                let pause = groups[n + 1][0] - group[group.len() - 1];
                assert!((160.0..=260.0).contains(&pause), "{name}: a pause of {pause} ms");
            }
            let shape = |n: usize| (groups[n].len(), ((groups[n + 1][0] - groups[n][groups[n].len() - 1]) / 5.0).round() as i32);
            assert!((1..groups.len() - 1).all(|n| shape(n) != shape(n - 1)), "{name}: no group as the one before");
            // Harder than the strongest beat before, then settled.
            let tops: Vec<f32> = blows.iter().map(|at| felt.top(at - 15.0, at + 15.0)).collect();
            let (before, early) = (tops[blows.iter().position(|at| *at > cuts[0]).unwrap() - 1], &tops[blows.iter().position(|at| *at > cuts[0]).unwrap()..][..12]);
            assert!(before < 4.3 && early.iter().all(|top| (4.7..=6.4).contains(top)), "{name}: {before}, {early:?}");
            let late: Vec<f32> = blows.iter().zip(&tops).filter(|(at, _)| **at > 5000.0).map(|(_, top)| *top).collect();
            assert!(late.iter().all(|top| (2.7..=3.9).contains(top)), "{name}: {late:?}");
            assert!(blows[blows.len() - 1] < 6022.0, "nothing after the end");
        }
    }

    /// In reverse the engine stays at the redline at top speed: there the beats fade out, as they do in vehicles with a
    /// single gear, and return after a pause.
    #[test]
    fn at_top_speed_in_a_single_gear_it_fades_out() {
        let back = Look { gear: -1, ..LOOK };
        for look in [back, Look { only: true, ..LOOK }] {
            let course = |t: f64| Some(Look { share: if (7.5..8.7).contains(&t) { 0.3 } else { (0.2 + 0.35 * t).min(0.98) as f32 }, ..look });
            let felt = drive(HOW, 10.0, 60.0, course);
            let tops = [(0.0, 3500.0), (6200.0, 7500.0), (8800.0, 10000.0)].map(|(from, to)| felt.top(from, to));
            assert!(tops[0] > 4.7 && tops[1] < 0.6 && tops[2] > 4.7, "{tops:?}");
        }
    }

    #[test]
    fn each_choice_has_its_gears() {
        let most = |gears, gear, share, pull| {
            let felt = drive(How { gears, ..HOW }, 1.0, 60.0, |_| Some(Look { share, gear, pull, ..LOOK }));
            (felt.blows().len(), felt.top(0.0, 9e9))
        };
        for (gears, takes) in [(0, vec![1, -1]), (1, vec![1]), (2, vec![1, -1, 2]), (3, vec![1, -1, 2, 3, 6])] {
            for gear in [-1, 0, 1, 2, 3, 6] {
                let (beats, top) = most(gears, gear, 0.94, 255);
                assert_eq!((beats > 7, top > 2.5), (takes.contains(&gear), takes.contains(&gear)), "{gears}: gear {gear}: {beats}, {top}");
                assert_eq!(most(gears, gear, 0.88, 255).0, 0, "{gears}: gear {gear} at 0.88");
            }
        }
        // By the throttle and the engine speed alone.
        assert_eq!([most(3, 1, 0.45, 255).0, most(3, 1, 0.94, 60).0], [0, 0]);
        let by_pull = [80, 120, 180, 255].map(|pull| most(0, 1, 0.94, pull).1);
        assert!(by_pull[0] < by_pull[1] && by_pull[1] < by_pull[2] && (by_pull[3] - by_pull[2]).abs() < 0.1, "{by_pull:?}");
        // A blow moves the throttle back: this does not end the stretch.
        let kicked = drive(HOW, 1.0, 60.0, |t| Some(Look { share: 0.94, pull: if t % 0.1 < 0.04 { 48 } else { 66 }, ..LOOK }));
        assert!(kicked.blows().len() >= 10 && kicked.finger.iter().filter(|f| f.2 == 0).count() == 1, "{:?}", kicked.finger);
        let bike = drive(HOW, 1.0, 60.0, |_| Some(Look { share: 0.96, bike: true, ..LOOK }));
        assert!(bike.blows().len() >= 14, "{:?}", bike.blows());
    }

    /// The throttle is released within a group of blows: it ends at once.
    #[test]
    fn it_is_over_at_once() {
        for lifts in [1.30, 1.34, 1.38, 1.42, 1.46, 1.50, 1.54] {
            let felt = drive(HOW, 2.0, 60.0, |t: f64| (t < lifts).then_some(Look { share: 0.985, ..LOOK }));
            let (end, blows) = (lifts * 1000.0, felt.blows());
            // A frame of the title and a step of the triggers later (22 ms); and the latency of the throttle.
            assert!(blows[blows.len() - 1] < end + 22.0 + 14.0, "{lifts}: {blows:?}");
            assert_eq!(felt.finger.last().map(|f| f.2), Some(0));
        }
    }

    /// The first beat comes as the engine speed reaches the range, and the pedal gives way right before a group.
    #[test]
    fn it_begins_at_once() {
        let felt = drive(HOW, 2.0, 60.0, |t: f64| Some(Look { share: (0.3 + t).min(0.985) as f32, ..LOOK }));
        let (blows, cuts) = (felt.blows(), felt.cuts());
        assert!((600.0..645.0).contains(&blows[0]) && cuts.len() > 1, "{blows:?} {cuts:?}");
        let next = *blows.iter().find(|at| **at > cuts[0]).unwrap();
        assert!((30.0..=45.0).contains(&(next - cuts[0])));
    }

    /// Drifting: the engine speed rises and falls around the beginning of the range. The beats follow it and stay separate, also
    /// where they become the blows of the redline and back.
    #[test]
    fn a_drift_stays_a_sequence_of_beats() {
        for fps in [27.0, 60.0] {
            let felt = drive(HOW, 8.0, fps, |t| Some(Look { share: (0.93 + 0.08 * (t * 2.3).sin()).min(1.0) as f32, ..LOOK }));
            let blows = felt.blows();
            assert!(blows.windows(2).all(|w| w[1] - w[0] >= 55.0) && felt.cuts().len() >= 5, "{blows:?}");
            // It settles as a whole.
            assert!(felt.top(6000.0, 8000.0) < 0.75 * felt.top(0.0, 2500.0));
        }
    }

    #[test]
    fn the_levels_differ() {
        let o = |level| crate::trigger::Options { rev_limit: level, bike_rev_limit: 3 - level, rev_gears: 2, ..Default::default() };
        assert_eq!([0, 1, 2, 3].map(|level| How::of(&o(level), false).strong), [0.0, 0.65, 1.0, 1.35]);
        assert_eq!((How::of(&o(1), true), How::of(&o(1), false).gears), (How { gears: 2, ..HOW }, 2));
        assert_eq!([false, true].map(|bike| How::of(&crate::trigger::Options { vehicles: [2, 1, 2, 2], ..o(2) }, bike).strong), [1.0, 0.0], "left to the layer");
        let tops = [0.0, 0.65, 1.0, 1.35].map(|strong| drive(How { strong, ..HOW }, 1.5, 60.0, |t| Some(Look { share: 0.5 + 0.28 * t as f32, ..LOOK })));
        assert!(tops[0].finger.is_empty() && tops[0].top(0.0, 9e9) == 0.0);
        assert!(tops[1..].windows(2).all(|w| w[1].top(0.0, 9e9) > 1.25 * w[0].top(0.0, 9e9)));
        assert_eq!([0.5, 1.0, 1.9, 2.0, 3.0, 4.0, 6.0].map(blow), [(10, 30_000), (12, 30_000), (14, 30_000), (16, 30_000), (16, 34_000), (16, 38_000), (16, 38_000)]);
    }
}
