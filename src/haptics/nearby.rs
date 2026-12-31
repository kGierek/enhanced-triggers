//! Haptics for things close to the player: the axles of a passing train, and reflectors on the road. The title's mix for the controller
//! contains only the running noise of a train, which level.rs mutes. src/passing/nearby.rs and src/reflectors.rs detect them and report
//! each pulse with the time at which it is due.
//!
//! A pulse is a single grain (grain.rs), and nothing is generated between two of them.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::grain::{Grains, Shape, Shape::*};
use super::habit::{Habit, Of};
use super::order::AHEAD;
use super::passing::sooner;
use super::LOUDER;

/// Source of a pulse.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum What {
    /// One axle of a train on a rail joint.
    Axle,
    /// One wheel of the player's vehicle on a reflector: a short, dry click, like a small stone under the tyre.
    Reflector,
}
const SOURCES: usize = What::Reflector as usize + 1;

/// Per source: frequency (Hz), shape, and level (1: full scale) of a pulse that is 24 dB above the perception threshold
/// in the hand on its side (felt.rs). That of an axle is above 90 Hz: at the resonance of the actuators (57 Hz) a passing
/// train would become a rumble. The click of a reflector has two oscillations instead of one: only 4% of its energy is then
/// below 100 Hz, and the shell does not continue to vibrate after it.
const PULSES: [(f32, Shape, f32); SOURCES] = [(112.0, Thud, 0.0815), (205.0, Thud, 0.137)];
const IS: f32 = 24.0;
/// Maximum level of a pulse at any strength, below full scale.
const MOST: f32 = 0.90;

/// A pulse as reported by the script or by the title's vehicle thread.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Pulse {
    pub what: What,
    /// When it is due in the picture.
    pub at: Instant,
    /// Level at 100% in dB above the perception threshold; strength as configured (1: 100%).
    pub high: f32,
    pub strong: f32,
    /// -1: left hand, 1: right hand, 0: both.
    pub side: f32,
}

/// Pulses that have been reported and not been scheduled yet, and their maximum number.
static DUE: Mutex<Vec<Pulse>> = Mutex::new(Vec::new());
const MANY: usize = 32;
/// A pulse that is overdue by more than this is omitted, for example after a pause of the output.
const LATE: Duration = Duration::from_millis(150);

pub(crate) fn tell(pulse: Pulse) {
    let mut due = DUE.lock().unwrap_or_else(|e| e.into_inner());
    if due.len() < MANY && pulse.strong > 0.0 {
        due.push(pulse);
    }
}

/// Tests only: the reports are shared by all tests, so only one of those that use them runs at a time.
#[cfg(test)]
pub(crate) fn alone() -> std::sync::MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    told();
    one
}

/// Tests only: the pulses reported since the last call.
#[cfg(test)]
pub(crate) fn told() -> Vec<Pulse> {
    std::mem::take(&mut *DUE.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Position of a source at which the other hand receives half of the level (6 dB less).
pub(crate) const BESIDE: f32 = 0.625;

/// The pulses of one group of order.rs.
pub(super) struct Group(Grains);

impl Group {
    /// Adds the pulses to a part of the block. Returns their level in the near future (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.0.blend(to);
        self.0.soon(AHEAD) / LOUDER
    }
}

pub(super) struct Nearby {
    /// Trains belong to the vehicles that pass, reflectors to the wheels.
    pub air: Group,
    pub road: Group,
    /// For the log: number of pulses of each source since the last summary, and the highest level (dB).
    came: [(u32, f32); SOURCES],
    /// Exchanged with the reported pulses in each block, so that no memory is allocated or freed by the mixer.
    spare: Vec<Pulse>,
}

impl Nearby {
    pub(super) fn new(seed: u64) -> Self {
        let [air, road] = [11, 23].map(|by| Group(Grains::new(seed.rotate_left(by))));
        Self { air, road, came: [(0, 0.0); SOURCES], spare: Vec::new() }
    }

    /// Schedules the pulses that have been reported since the last block. `now`: the time at which the next one is
    /// generated; `on`: with the feel "clear" only. `habit`: the small knocks of the road.
    pub(super) fn turn(&mut self, now: Instant, on: bool, habit: &mut Habit) {
        let mut all = std::mem::take(&mut self.spare);
        std::mem::swap(&mut all, &mut *DUE.lock().unwrap_or_else(|e| e.into_inner()));
        let seen = sooner(now);
        for p in all.drain(..).filter(|p| on && p.at + LATE > seen) {
            let (hz, shape, loud) = PULSES[p.what as usize];
            let group = match p.what {
                What::Axle => &mut self.air,
                What::Reflector => &mut self.road,
            };
            let after = p.at.saturating_duration_since(seen).as_secs_f32();
            let share = if p.what == What::Reflector { habit.small(Of::Reflector, p.high, after) } else { Some(1.0) };
            let Some(share) = share else { continue };
            let loud = (loud * 10f32.powf((p.high - IS) / 20.0) * p.strong).min(MOST) * share;
            let hz = hz * group.0.unlike(0.04);
            group.0.hit(after, hz, shape, loud, p.side);
            let (n, high) = &mut self.came[p.what as usize];
            (*n, *high) = (*n + 1, high.max(p.high));
        }
        self.spare = all;
    }

    /// Summary for the log since the last call. None: no pulses.
    pub(super) fn told(&mut self) -> Option<String> {
        let came = std::mem::take(&mut self.came);
        let one = |(name, (n, high)): (&str, (u32, f32))| (n > 0).then(|| format!("{name} {n}x up to {high:.0} dB"));
        let all: Vec<String> = ["axles", "reflectors"].into_iter().zip(came).filter_map(one).collect();
        (!all.is_empty()).then(|| format!("close by: {}", all.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt::{best, over};
    use super::super::rain::RATE;
    use super::What::*;
    use super::*;

    const EACH: [What; SOURCES] = [Axle, Reflector];

    /// Output of these pulses (due after `t` seconds) at the actuators.
    fn made(seed: u64, seconds: f32, all: &[(f32, What, f32, f32, f32)]) -> Vec<[f32; 2]> {
        with(false, seed, seconds, all)
    }

    /// The same; `weaker`: small knocks of the road get weaker in a row.
    fn with(weaker: bool, seed: u64, seconds: f32, all: &[(f32, What, f32, f32, f32)]) -> Vec<[f32; 2]> {
        let (_alone, (mut habit, _one)) = (alone(), super::super::habit::tests::new(weaker));
        let (mut nearby, start) = (Nearby::new(seed), Instant::now() + Duration::from_secs(1));
        for &(t, what, high, strong, side) in all {
            // `sooner` shifts every pulse by the latency of the output.
            tell(Pulse { what, at: sooner(start) + Duration::from_secs_f32(t), high, strong, side });
        }
        let mut out = vec![[0.0f32; 2]; (seconds * RATE) as usize];
        for (i, block) in out.chunks_mut(480).enumerate() {
            nearby.turn(start + Duration::from_millis(10 * i as u64), true, &mut habit);
            (nearby.air.add(block), nearby.road.add(block));
            habit.step(0.010);
        }
        out.iter().map(|x| x.map(|x| x * LOUDER)).collect()
    }

    fn hand(of: &[[f32; 2]], side: usize) -> f32 {
        over(&of.iter().map(|x| x[side]).collect::<Vec<_>>())
    }

    /// Time of the first sample above a tenth of the peak, and the duration up to the last one (ms).
    fn lasts(of: &[[f32; 2]]) -> (f32, f32) {
        let high = |x: &[f32; 2]| x[0].abs().max(x[1].abs());
        let top = of.iter().map(high).fold(0.0, f32::max);
        let [a, b] = [of.iter().position(|x| high(x) > 0.1 * top), of.iter().rposition(|x| high(x) > 0.1 * top)].map(|i| i.unwrap() as f32 * 1000.0 / RATE);
        (a, b - a)
    }

    #[test]
    fn each_pulse_has_the_level_that_was_reported() {
        for (what, highs, long) in [(Axle, [21.0, 25.0], 14.0..25.0), (Reflector, [28.0, 34.0], 8.0..11.0)] {
            for (seed, high) in (1..7).flat_map(|seed| highs.map(|high| (seed * 0x9E37_79B9, high))) {
                let out = made(seed, 0.4, &[(0.1, what, high, 1.0, 1.0)]);
                let (at, lasted) = lasts(&out);
                assert!((best(&out) - high).abs() < 0.6, "{what:?} {high}: {}", best(&out));
                assert!((99.0..104.0).contains(&at) && long.contains(&lasted), "{what:?}: {at} ms, {lasted} ms");
                assert!(out.iter().flatten().all(|x| x.abs() < 0.96));
            }
        }
        // At the highest strength nothing is clipped.
        assert!(EACH.iter().all(|&what| made(3, 0.4, &[(0.1, what, 33.0, 4.0, 1.0)]).iter().flatten().all(|x| x.abs() < 0.96)));
    }

    /// Nothing below 100 Hz, where a pulse is a soft thump, and no vibration of the shell after it.
    #[test]
    fn a_reflector_is_a_dry_click() {
        for seed in 1..7 {
            let out: Vec<f32> = made(seed * 0x9E37_79B9, 0.4, &[(0.1, Reflector, 34.0, 1.0, 1.0)]).iter().map(|x| x[1]).collect();
            let [low, click] = super::super::grain::tests::parts(&out, [[5, 100], [150, 260]]);
            assert!(low < 0.03 && click > 0.7, "{low} {click}");
            let felt = super::super::felt::levels(&out, 3);
            let top = felt.iter().copied().fold(f32::MIN, f32::max);
            assert!(felt.iter().filter(|x| **x > top - 12.0).count() < 18 && felt[150] < 10.0, "{felt:.0?}");
        }
    }

    #[test]
    fn it_is_felt_on_its_side() {
        let out = made(9, 0.3, &[(0.1, Axle, 32.0, 1.0, -BESIDE)]);
        assert!((5.0..7.0).contains(&(hand(&out, 0) - hand(&out, 1))), "{} {}", hand(&out, 0), hand(&out, 1));
        let out = made(9, 0.3, &[(0.1, Reflector, 36.0, 1.0, 1.0)]);
        assert!(hand(&out, 1) - hand(&out, 0) > 12.0);
    }

    /// Reflectors in a row are felt less from the fourth one on, the axles of a train are not.
    #[test]
    fn a_row_of_reflectors_gets_weaker() {
        let of = |what: What, weaker: bool| {
            let out = with(weaker, 5, 4.0, &std::array::from_fn::<_, 9, _>(|i| (0.1 + 0.4 * i as f32, what, 32.0, 1.0, 1.0)));
            (0..9).map(|i| { let from = ((0.05 + 0.4 * i as f32) * RATE) as usize; hand(&out[from..from + 9600], 1) }).collect::<Vec<_>>()
        };
        let row = of(Reflector, true);
        let less: Vec<f32> = row.iter().map(|high| (row[0] - high).round()).collect();
        assert!(less.iter().zip([0.0, 0.0, 0.0, 1.0, 1.0, 2.0, 2.0, 3.0, 3.0]).all(|(a, b)| (a - b).abs() <= 1.5), "{less:?}");
        assert!([of(Axle, true), of(Reflector, false)].iter().flatten().all(|high| (high - 32.0).abs() < 1.0));
    }

    #[test]
    fn there_is_silence_between_two_pulses() {
        let out = made(4, 1.0, &[(0.1, Axle, 30.0, 1.0, 0.5), (0.25, Axle, 31.5, 1.0, 0.5), (0.75, Reflector, 28.0, 1.0, 0.5)]);
        let quiet = |a: f32, b: f32| out[(a * RATE) as usize..(b * RATE) as usize].iter().flatten().all(|x| *x == 0.0);
        assert!(quiet(0.0, 0.099) && quiet(0.145, 0.249) && quiet(0.295, 0.749) && quiet(0.80, 1.0));
    }

    #[test]
    fn a_pulse_that_is_overdue_or_switched_off_is_omitted() {
        let (_alone, (mut habit, _one)) = (alone(), super::super::habit::tests::new(false));
        let (mut nearby, now) = (Nearby::new(1), Instant::now() + Duration::from_secs(1));
        let one = |at: Instant, strong: f32| Pulse { what: Axle, at, high: 25.0, strong, side: 0.0 };
        (tell(one(sooner(now) - Duration::from_millis(200), 1.0)), tell(one(sooner(now), 0.0)));
        nearby.turn(now, true, &mut habit);
        assert!(nearby.air.0.rests() && nearby.told().is_none());
        tell(one(sooner(now), 1.0));
        nearby.turn(now, false, &mut habit);
        assert!(nearby.air.0.rests() && told().is_empty());
        tell(one(sooner(now) - Duration::from_millis(40), 1.0));
        nearby.turn(now, true, &mut habit);
        assert!(!nearby.air.0.rests() && nearby.told().unwrap() == "close by: axles 1x up to 25 dB");
        (0..100).for_each(|_| tell(one(now, 1.0)));
        assert_eq!(told().len(), MANY);
    }
}
