//! Power of the actuators in the grips while the player is in a vehicle.
//!
//! Light resistances of the triggers need their motors at half power (`needs` in trigger.rs). The controller then reduces
//! the power of the actuators as well, to about a quarter at any level of the signal ([`REDUCED`]). What is felt does not
//! depend on that:
//!
//! - All effects are levelled for the full power. While it is reduced, the output is amplified accordingly
//!   ([`MAKES_UP`]).
//! - The reduced power leaves only a part of the range. For an effect beyond it the power is full for as long as the
//!   effect lasts. The triggers have whole steps meanwhile.
//! - An impact has a level of its own by its severity ([`hit`]), as the limiter would make all of them equally strong.
//!
//! The power and the amplification have to change at the same moment, but a report to the controller takes effect sooner
//! than the output reaches the actuators. The sound thread therefore decides, block by block ([`Power::turn`]), and the
//! thread that writes the reports follows its plan ([`plan`]) with the necessary delay.
//!
//! On foot the triggers alone determine the power: hardly any effect there needs the reduced one, and those that do are
//! levelled for it.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::{Acquire, Relaxed, Release}};

use super::rain::RATE;
use super::recoil::micros;
use crate::trigger::Needs;

/// Movement of the shell while the motors of the triggers have half power, relative to full power (measured: 0.24 to 0.31,
/// the same for faint and for strong signals).
const REDUCED: f32 = 0.27;
/// Amplification of the output while the power is reduced.
const MAKES_UP: f32 = 1.0 / REDUCED;
/// Highest level of the output, relative to the range at full power, for which the reduced one is sufficient. The limiter
/// takes off the small excess.
const FITS: f32 = 1.4 * REDUCED;
/// Time from the moment at which a report is due until the actuators follow (µs), at most and at least: up to 5 ms until the
/// writing thread runs, and about 6 ms in the controller.
const LEAD: u64 = 11_000;
const SOONEST: u64 = 4_000;
/// For how long the full power is kept after the last block that needed it (s).
const KEEPS: f32 = 0.25;
/// The triggers need another power for at least this long before it changes (s): short pulses do not change it. And the
/// longest wait for a block with a level below `QUIET` before such a change (s).
const SURE: f32 = 0.10;
const LONGEST: f32 = 0.15;
const QUIET: f32 = 0.02;
/// Without a report from the writing thread for this time (µs) the player is not in a vehicle any more, or there is no
/// controller. Each block extends the plan by the same time, so that it ends by itself if the output stops.
const LATELY: u64 = 100_000;

/// What the effects of the triggers need (see [`Needs`]), and the time of the last report in a vehicle (µs, see
/// [`micros`]; 0: none).
static NEEDS: AtomicU8 = AtomicU8::new(0);
static RIDES: AtomicU64 = AtomicU64::new(0);
/// A change for the triggers waits for nothing except the end of a strong effect.
static AT_ONCE: AtomicBool = AtomicBool::new(false);
/// Until when full power is requested (µs).
static ASKED: AtomicU64 = AtomicU64::new(0);
/// Severity of an impact that begins in the current block (`f32` bits; 0: none).
static HIT: AtomicU32 = AtomicU32::new(0);
/// For how long the whole range is requested from the current block on (ms).
static WHOLE: AtomicU32 = AtomicU32::new(0);
/// Until when the plan applies (µs); and from when until when the power is to be full. The end is moved on with each block.
static PLANNED: AtomicU64 = AtomicU64::new(0);
static FROM: AtomicU64 = AtomicU64::new(0);
static UNTIL: AtomicU64 = AtomicU64::new(0);
/// The end of the previous period of full power, whose last blocks may still be on their way to the actuators when the next
/// one begins.
static BEFORE: AtomicU64 = AtomicU64::new(0);

/// Requests the full power for the next `ms` milliseconds.
pub(crate) fn full(ms: u32) {
    ASKED.fetch_max(micros() + 1000 * u64::from(ms), Relaxed);
}

/// Called on the sound thread: an impact of the severity `hard` (0 to 1) begins in this block.
pub(super) fn hit(hard: f32) {
    // Positive values sort like their bits.
    HIT.fetch_max(hard.max(0.0).to_bits(), Relaxed);
}

/// Called on the sound thread for each block with a part of the recoil: an impact does not lower its level.
pub(super) fn shot() {
    whole(SHOTS);
}

/// An effect with a level of its own begins, such as an explosion or a landing: for this time (s) an impact lowers neither
/// its level nor that of anything else.
pub(super) fn whole(lasts: f32) {
    WHOLE.fetch_max((1000.0 * lasts) as u32, Relaxed);
}

/// Called by the writing thread for each computation of the triggers' effects. `needs`: the power that they require in a
/// vehicle; None: not in a vehicle. `at_once`: they change only when a pedal begins to be pressed or is released, and the power has to be there
/// before the pedal has travelled to its first resistance. Returns whether the power is to be reduced now; None: there is no plan, as the haptics
/// do not play or the player is not in a vehicle.
pub(crate) fn plan(needs: Option<Needs>, at_once: bool) -> Option<bool> {
    AT_ONCE.store(at_once, Relaxed);
    planned(needs, micros())
}

fn planned(needs: Option<Needs>, now: u64) -> Option<bool> {
    if let Some(needs) = needs {
        NEEDS.store(needs as u8, Relaxed);
        RIDES.store(now.max(1), Relaxed);
    }
    (now < PLANNED.load(Acquire)).then(|| !due(now))
}

/// Whether the power is to be full at the time `now`, according to the plan.
fn due(now: u64) -> bool {
    // The end is stored last: with a new end, the beginning is the new one as well.
    let until = UNTIL.load(Acquire);
    now < BEFORE.load(Relaxed) || FROM.load(Relaxed) <= now && now < until
}

/// Level of an impact: from half of the highest severity on it has the whole range. A light one hardly lowers it: it is weaker by
/// itself, and still has to be noticed in a vehicle, where single events need about 34 dB.
pub(super) fn level(hard: f32) -> f32 {
    0.65 + 0.35 * ((hard - 0.26) / 0.24).clamp(0.0, 1.0)
}

/// How long an impact keeps its level (s); the level to which the rest of its sound falls; and the time constant of these
/// changes: a change by the whole range takes this time (s).
fn holds(hard: f32) -> f32 {
    0.20 + 0.20 * hard.clamp(0.0, 1.0)
}
/// Level of the output `ago` seconds after such an impact, as long as nothing else has a level of its own.
pub(super) fn after(hard: f32, ago: f32) -> f32 {
    (level(hard) + (ago - holds(hard)).max(0.0) / RETURNS).min(1.0)
}
const REST: f32 = REDUCED;
const RETURNS: f32 = 0.12;
/// How long the level is kept after a block with a part of the recoil (s): until the next round of an automatic weapon.
const SHOTS: f32 = 0.10;
/// Length of a change at the start of a block (frames): of the amplification, and of a level.
const JUMPS: usize = 48;
const RAMP: usize = 96;

/// For the diagnostic output: time in vehicles, share of it with reduced power (s), and number of changes.
#[derive(Clone, Copy, Default)]
struct Told {
    time: f32,
    reduced: f32,
    changes: u32,
}

/// The gains of a block.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Gains {
    /// Before the limiter.
    before: f32,
    /// Of the output after it.
    after: f32,
}
const NONE: Gains = Gains { before: 1.0, after: 1.0 };

pub(super) struct Power {
    /// The plan applies.
    rides: bool,
    /// The output is levelled for the full power.
    full: bool,
    /// For how much longer the full power is kept, for how long the triggers have needed the other one, and for how long a
    /// change for them has been waiting for a quiet block (s).
    keeps: f32,
    other: f32,
    waits: f32,
    /// An impact or the recoil determines the level: this level, and for how long it is kept (s).
    struck: bool,
    level: f32,
    holds: f32,
    /// At the end of the last block, and for this one.
    was: Gains,
    now: Gains,
    told: Told,
}

impl Power {
    pub(super) const fn new() -> Self {
        Self { rides: false, full: true, keeps: 0.0, other: 0.0, waits: 0.0, struck: false, level: 1.0, holds: 0.0, was: NONE, now: NONE, told: Told { time: 0.0, reduced: 0.0, changes: 0 } }
    }

    /// Called at `now` for the next block of `frames` frames, after all effects have been added to it. `loud`: their highest
    /// level before the limiter, 1 being the range at full power; `lasts`: whether the sound of an impact is still playing.
    pub(super) fn turn(&mut self, frames: usize, now: u64, loud: f32, lasts: bool) {
        let took = frames as f32 / RATE;
        // When the first frame of this block is felt.
        let felt = now + (super::latency::output_ms() * 1000.0) as u64;
        self.strikes(took, lasts);
        let at = RIDES.load(Relaxed);
        let rides = at != 0 && now.saturating_sub(at) < LATELY;
        if rides && !self.rides {
            // The first block in a vehicle: the triggers have whole steps from now on.
            (self.rides, self.full, self.keeps, self.other, self.waits) = (true, true, 0.0, 0.0, 0.0);
            BEFORE.store(0, Relaxed);
            FROM.store(0, Relaxed);
        } else if self.rides && !rides && self.full && now >= FROM.load(Relaxed) {
            // No amplified block is on its way any more.
            self.rides = false;
            PLANNED.store(0, Release);
        }
        if self.rides {
            self.decides(took, now, felt, loud, rides);
        }
        self.now = Gains { before: if self.rides && !self.full { MAKES_UP } else { 1.0 }, after: if self.struck { self.level } else { 1.0 } };
    }

    /// The level of an impact: kept for a while, then lower for the rest of its sound, then back to 1.
    fn strikes(&mut self, took: f32, lasts: bool) {
        let hard = f32::from_bits(HIT.swap(0, Relaxed));
        let whole = WHOLE.swap(0, Relaxed) as f32 / 1000.0;
        if whole > 0.0 {
            (self.struck, self.level, self.holds) = (true, 1.0, self.holds.max(whole));
        } else if hard > 0.0 && (!self.struck || self.holds <= 0.0 || level(hard) >= self.level) {
            (self.struck, self.level, self.holds) = (true, level(hard), holds(hard));
        } else if self.holds > 0.0 {
            self.holds -= took;
        } else if lasts && self.struck {
            self.level = (self.level - took / RETURNS).max(REST.min(self.level));
        } else if self.struck {
            self.level += took / RETURNS;
            self.struck = self.level < 1.0;
        }
    }

    /// Plans the power from this block on.
    fn decides(&mut self, took: f32, now: u64, felt: u64, loud: f32, rides: bool) {
        let (needs, [same, other]) = (NEEDS.load(Relaxed), if self.full { [Needs::Full, Needs::Half] } else { [Needs::Half, Needs::Full] });
        if needs == other as u8 || !rides && !self.full {
            self.other += took;
        } else if needs == same as u8 {
            self.other = 0.0;
        }
        let calls = loud > FITS || self.struck || now < ASKED.load(Relaxed);
        self.keeps = if calls { KEEPS } else { (self.keeps - took).max(0.0) };
        let [sure, longest] = if AT_ONCE.load(Relaxed) { [0.0; 2] } else { [SURE, LONGEST] };
        self.waits = if self.other > 0.0 && self.other >= sure && self.keeps == 0.0 { self.waits + took } else { 0.0 };
        let quiet = self.waits > 0.0 && (loud < QUIET || self.waits >= longest);
        if self.full {
            if quiet && rides {
                // The power falls before the first amplified block arrives: a gap of a few milliseconds is not perceptible,
                // unlike an excess.
                self.changes(false);
                UNTIL.store(felt.saturating_sub(LEAD), Release);
            }
        } else if calls || quiet {
            self.changes(true);
            BEFORE.store(UNTIL.load(Relaxed), Relaxed);
            // For a strong effect it is there from the first frame on. Otherwise it follows after the last amplified block.
            FROM.store(felt.saturating_sub(if calls { LEAD } else { SOONEST }), Relaxed);
        }
        if self.full {
            UNTIL.store(felt + LATELY, Release);
        }
        PLANNED.store(felt + LATELY, Release);
        self.told.time += took;
        self.told.reduced += if self.full { 0.0 } else { took };
    }

    fn changes(&mut self, full: bool) {
        (self.full, self.other, self.waits) = (full, 0.0, 0.0);
        self.told.changes += 1;
    }

    /// Amplification of all that the limiter receives beside the block (the rumble).
    pub(super) fn gain(&self) -> f32 {
        self.now.before
    }

    /// Applies the amplification to a block, before the limiter.
    pub(super) fn before(&self, block: &mut [[f32; 2]]) {
        let (was, now) = (self.was.before, self.now.before);
        if was == 1.0 && now == 1.0 {
            return;
        }
        for (i, x) in block.iter_mut().enumerate() {
            let gain = was + (now - was) * ((i + 1) as f32 / JUMPS as f32).min(1.0);
            *x = x.map(|x| x * gain);
        }
    }

    /// Applies the level to a block after the limiter.
    pub(super) fn after(&mut self, block: &mut [[f32; 2]]) {
        const PIECE: usize = 128;
        let (was, now) = (std::mem::replace(&mut self.was, self.now).after, self.now.after);
        for (n, piece) in block.chunks_mut(PIECE).enumerate() {
            if now == 1.0 && (was == 1.0 || n > 0) {
                continue;
            }
            for (i, x) in piece.iter_mut().enumerate() {
                let out = was + (now - was) * ((n * PIECE + i + 1) as f32 / RAMP as f32).min(1.0);
                *x = x.map(|x| fits(x * out));
            }
        }
    }

    /// Statistics since the last call. None: not in a vehicle.
    pub(super) fn told(&mut self) -> Option<String> {
        let Told { time, reduced, changes } = std::mem::take(&mut self.told);
        (time > 1.0).then(|| format!("power in a vehicle: reduced for {:.0}% of {time:.0} s, {changes} changes", 100.0 * reduced / time))
    }
}

impl Drop for Power {
    /// The output ends.
    fn drop(&mut self) {
        [&PLANNED, &UNTIL, &BEFORE].iter().for_each(|x| x.store(0, Release));
        HIT.store(0, Relaxed);
        WHOLE.store(0, Relaxed);
    }
}

/// Limits the output smoothly: unchanged up to 0.85, never above 1.
fn fits(x: f32) -> f32 {
    const FREE: f32 = 0.85;
    let over = x.abs() - FREE;
    if over <= 0.0 { x } else { x.signum() * (FREE + (1.0 - FREE) * (over / (1.0 - FREE)).tanh()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    /// The plan is shared.
    fn alone() -> MutexGuard<'static, ()> {
        static ONE: Mutex<()> = Mutex::new(());
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        [&ASKED, &RIDES, &PLANNED, &FROM, &UNTIL, &BEFORE].iter().for_each(|x| x.store(0, Relaxed));
        (HIT.store(0, Relaxed), WHOLE.store(0, Relaxed), AT_ONCE.store(false, Relaxed));
        one
    }

    /// What there is at a time (ms): the level of the effects (1: the range at full power), and what the triggers need (None:
    /// not in a vehicle).
    type Is<'a> = &'a dyn Fn(u64) -> (f32, Option<Needs>);

    /// Blocks of 5 ms, the thread that writes every 5 ms, and a controller that follows after `slow` (ms). Returns for each
    /// millisecond the level in the hands and the one that is meant without an impact.
    fn felt(ms: u64, late: u64, slow: u64, apart: u64, is: Is, does: &dyn Fn(u64), lasts: &dyn Fn(u64) -> bool) -> Vec<(f32, f32)> {
        super::super::latency::reset(late as f32);
        let start = micros() + 1_000_000;
        let (mut power, mut full, mut out) = (Power::new(), vec![true; ms as usize + 60], vec![(0.0, 0.0); ms as usize + 200]);
        for t in 0..ms {
            let now = start + 1000 * t;
            let (level, needs) = is(t);
            if t % 5 == apart {
                let half = planned(needs, now).unwrap_or(needs == Some(Needs::Half));
                full[(t + slow) as usize..].fill(!half);
            }
            if t % 5 == 0 {
                does(t);
                power.turn(240, now, level, lasts(t));
                let Gains { before, after } = power.now;
                out[(t + late) as usize..][..5].fill(((level * before).min(1.0) * after, level));
            }
        }
        (0..ms as usize).map(|t| (out[t].0 * if full[t] { 1.0 } else { REDUCED }, out[t].1)).collect()
    }

    const NEVER: &dyn Fn(u64) -> bool = &|_| false;
    const NOTHING: &dyn Fn(u64) = &|_| ();

    /// Milliseconds with less than 0.7 of the level that is meant, and with more than 1.4 of it.
    fn off(all: &[(f32, f32)]) -> [usize; 2] {
        let count = |is: &dyn Fn(f32, f32) -> bool| all.iter().filter(|(felt, meant)| *meant > 0.0 && is(*felt, *meant)).count();
        [count(&|felt, meant| felt < 0.7 * meant), count(&|felt, meant| felt > 1.4 * meant)]
    }

    /// The triggers need the reduced power for a few seconds, then the full one, and so on: a lasting effect has the same
    /// level throughout. A change is a gap of a few milliseconds at most.
    #[test]
    fn a_lasting_effect_does_not_depend_on_the_triggers() {
        let _one = alone();
        let needs = |t: u64| Some([Needs::Half, Needs::Full, Needs::Half, Needs::Any, Needs::Full][(t / 1500) as usize % 5]);
        for (late, slow, apart) in [(53, 6, 0), (53, 4, 4), (25, 6, 2), (20, 4, 3)] {
            let all = felt(9000, late, slow, apart, &|t| (0.25, needs(t)), NOTHING, NEVER);
            let [less, more] = off(&all[200..]);
            assert!(less <= 5 * 8 && more <= 1, "{late}, {slow}, {apart}: {less} ms less, {more} ms more");
            RIDES.store(0, Relaxed);
        }
    }

    /// With the speed limiter, the reduced power is there as soon as the brake is pressed, long before it has travelled to its first resistance, and gone as
    /// soon as it is released. Otherwise a change waits for a while. The effects in the grips keep their level.
    #[test]
    fn a_brake_has_its_power_as_it_is_pressed() {
        let _one = alone();
        let needs = |t: u64| Some(if t / 1000 % 2 == 1 { Needs::Half } else { Needs::Full });
        for (at_once, [least, most]) in [(true, [15, 35]), (false, [115, 300])] {
            super::super::latency::reset(32.0);
            AT_ONCE.store(at_once, Relaxed);
            let start = micros() + 1_000_000;
            let (mut power, mut half) = (Power::new(), Vec::new());
            for t in 0..4000 {
                half.push(planned(needs(t), start + 1000 * t).unwrap_or(false));
                if t % 5 == 0 {
                    power.turn(240, start + 1000 * t, 0.2, false);
                }
            }
            for change in [1000, 2000, 3000] {
                let after = half[change..].iter().position(|&is| is == (needs(change as u64) == Some(Needs::Half))).unwrap();
                assert!((least..=most).contains(&after), "{at_once}, {change}: after {after} ms");
            }
            drop(power);
            RIDES.store(0, Relaxed);
            let all = felt(6000, 32, 5, 1, &|t| (0.25, needs(t)), NOTHING, NEVER);
            let [less, more] = off(&all[200..]);
            assert!(less <= 5 * 8 && more <= 1, "{at_once}: {less} ms less, {more} ms more");
            RIDES.store(0, Relaxed);
        }
        AT_ONCE.store(false, Relaxed);
    }

    /// Strong effects among weak ones: each has its level from its first millisecond on.
    #[test]
    fn a_strong_effect_has_the_full_power_from_its_beginning() {
        let _one = alone();
        let is = |t: u64| (if t % 700 < 60 && t > 700 { 0.9 } else { 0.05 }, Some(Needs::Half));
        for (late, slow, apart) in [(53, 6, 0), (53, 3, 4), (25, 6, 2)] {
            let all = felt(9000, late, slow, apart, &is, NOTHING, NEVER);
            let strong: Vec<_> = all[1000..].iter().filter(|x| x.1 > 0.5).collect();
            assert!(strong.len() > 500 && strong.iter().all(|x| x.0 > 0.99 * x.1), "{late}, {slow}, {apart}");
            // The weak ones: an excess for some milliseconds, directly before a strong one, at a small level.
            assert!(all[1000..].iter().filter(|x| x.1 < 0.5).all(|x| x.0 < 0.05 / REDUCED + 0.001));
            assert!(off(&all[1000..])[1] <= 9 * 11, "{:?}", off(&all[1000..]));
            RIDES.store(0, Relaxed);
        }
    }

    /// An impact has the level of its severity, whatever the triggers need, and the other effects are back after it.
    #[test]
    fn an_impact_has_its_level_in_every_state() {
        let _one = alone();
        for (hard, meant) in [(0.15, 0.65), (0.3, 0.708), (0.5, 1.0), (0.9, 1.0)] {
            let each = [Needs::Half, Needs::Full, Needs::Any].map(|needs| {
                let is = |t: u64| (if (1000..1500).contains(&t) { 3.0 } else { 0.1 }, Some(needs));
                let all = felt(3000, 50, 5, 1, &is, &|t| if t == 1000 { hit(hard) }, &|t| (1000..1500).contains(&t));
                RIDES.store(0, Relaxed);
                let level = all[1050..1240].iter().map(|x| x.0).fold([1.0f32, 0.0], |[least, most], x| [least.min(x), most.max(x)]);
                assert!((level[0] - meant).abs() < 0.02 && (level[1] - meant).abs() < 0.02, "{hard}, {needs:?}: {level:?}");
                // The rest of its sound is lower, and then the others have their level again.
                assert!(all[1525..1545].iter().all(|x| (x.0 - REST).abs() < 0.03), "{hard}, {needs:?}: {:?}", &all[1525..1545]);
                assert!(all[1850..].iter().filter(|x| (x.0 - 0.1).abs() > 0.02).count() <= 9, "{hard}, {needs:?}");
                level[0]
            });
            assert!(each.iter().all(|x| (x - each[0]).abs() < 0.01));
        }
    }

    /// The recoil keeps the whole range between the rounds of a burst, also during an impact.
    #[test]
    fn a_burst_has_all_of_the_range() {
        let _one = alone();
        let is = |t: u64| (if (1000..1800).contains(&t) { 1.0 } else { 0.0 }, Some(Needs::Half));
        let all = felt(2500, 50, 5, 2, &is, &|t| {
            if (1000..1800).contains(&t) && t % 80 < 30 { shot() }
            if t == 1200 { hit(0.2) }
        }, NEVER);
        assert!(all[1050..1850].iter().all(|x| x.0 > 0.99));
    }

    /// Short pulses of the triggers do not change the power, and neither does a trigger that needs none in particular.
    #[test]
    fn short_pulses_change_nothing() {
        let _one = alone();
        let needs = |t: u64| Some(if t % 500 < 80 { Needs::Full } else if t % 500 < 200 { Needs::Any } else { Needs::Half });
        let mut power = Power::new();
        let start = micros() + 1_000_000;
        for t in 0..10_000 {
            planned(needs(t), start + 1000 * t);
            if t % 5 == 0 { power.turn(240, start + 1000 * t, 0.1, false) }
        }
        assert_eq!((power.full, power.told.changes), (false, 1));
        assert!(power.told().is_some_and(|line| line.contains("1 changes")) && power.told().is_none());
    }

    /// With firm pedals the power stays full, and the signal is unchanged.
    #[test]
    fn firm_pedals_leave_everything_as_it_is() {
        let _one = alone();
        let (mut power, start) = (Power::new(), micros() + 1_000_000);
        let input: Vec<[f32; 2]> = (0..240).map(|i| [0.9 * (i as f32 * 0.01).sin(), 0.7 * (i as f32 * 0.02).cos()]).collect();
        for t in (0..3000).step_by(5) {
            assert_ne!(planned(Some(Needs::Full), start + 1000 * t), Some(true));
            power.turn(240, start + 1000 * t, if t % 300 == 0 { 0.9 } else { 0.2 }, false);
            let mut block = input.clone();
            power.before(&mut block);
            power.after(&mut block);
            assert!(block == input && power.gain() == 1.0);
        }
    }

    /// Not in a vehicle there is no plan. After a ride the power is full before the plan ends.
    #[test]
    fn a_ride_ends_at_full_power() {
        let _one = alone();
        let is = |t: u64| (0.2, (t < 2000).then_some(Needs::Half));
        let all = felt(4000, 50, 5, 2, &is, NOTHING, NEVER);
        assert!(off(&all[200..]).iter().all(|n| *n <= 14), "{:?}", off(&all[200..]));
        assert_eq!(PLANNED.load(Relaxed), 0);
        let (mut power, start) = (Power::new(), micros() + 9_000_000);
        for t in (0..500).step_by(5) {
            assert_eq!(planned(None, start + 1000 * t), None);
            power.turn(240, start + 1000 * t, 2.0, false);
            assert_eq!(power.now, NONE);
        }
    }

    /// If the output ends or stops, the triggers determine the power again.
    #[test]
    fn it_does_not_stay_on() {
        let _one = alone();
        let (mut power, start) = (Power::new(), micros() + 1_000_000);
        for t in (0..1000).step_by(5) {
            planned(Some(Needs::Half), start + 1000 * t);
            power.turn(240, start + 1000 * t, 0.1, false);
        }
        let end = start + 995_000;
        assert!(!power.full && planned(Some(Needs::Half), end) == Some(true));
        assert_eq!(planned(Some(Needs::Half), end + 300_000), None, "no block for a while");
        drop(power);
        assert_eq!(planned(Some(Needs::Half), end), None);
    }

    /// A gear change on light pedals (out.rs): the power is requested as the trigger is released, and it is full from the push that follows 70 ms
    /// later until the vibration ends, 180 ms after the beginning. The request after the release would be too late for the push.
    #[test]
    fn a_gear_change_has_the_full_power() {
        let _one = alone();
        for late in [32.0, 54.0] {
            for asks in [0..70, 70..180] {
                [&ASKED, &RIDES, &PLANNED, &FROM, &UNTIL, &BEFORE].iter().for_each(|x| x.store(0, Relaxed));
                super::super::latency::reset(late);
                let (mut power, start) = (Power::new(), micros() + 1_000_000);
                let mut half = Vec::new();
                for t in 0..1600u64 {
                    let now = start + 1000 * t;
                    if t % 5 == 0 {
                        let since = t.wrapping_sub(600);
                        if asks.contains(&since) {
                            ASKED.fetch_max(now + 120_000, Relaxed);
                        }
                        half.push(planned(Some(if (70..180).contains(&since) { Needs::Full } else { Needs::Half }), now).unwrap_or(false));
                        power.turn(240, now, 0.05, false);
                    }
                }
                // The controller follows within 6 ms.
                let full = |from: u64, to: u64| half[(from / 5) as usize..(to / 5) as usize].iter().all(|half| !half);
                assert!(!full(500, 600) && !full(1500, 1600), "{late}: light pedals have half of it");
                assert_eq!(full(660, 780), asks.start == 0, "{late} {asks:?}: {:?}", &half[118..160]);
            }
        }
    }
}
