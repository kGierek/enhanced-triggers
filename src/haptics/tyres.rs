//! Damaged tyres: a flat one flops once per rotation of its wheel, a bare rim rattles over the road, and a bursting tyre
//! gives a single bang. The title has a sound of its own only for the burst, which is kept: 0.2 s of broadband noise at
//! up to 0.9 of full scale. For a rolling flat tyre or rim its sounds on the controller stay below 0.001 in its mix.
//!
//! Each wheel has its own phase, which advances with the rotation speed that the title reports (src/wheels.rs). The
//! effect consists of single pulses (grain.rs) in both hands, 6 dB stronger on the side of the wheel. It never becomes
//! a rumble: from a few rotations per second on, every other flop fades out, then every other one of the remaining ones,
//! so that their rate stays between about two and five per second at any speed; and constant conditions are attenuated
//! over time. A rim hits the road at irregular intervals, whose mean has a lower limit, so that it differs from a flop.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::LOUDER;
use super::grain::{Grains, Shape::*};
use super::rain::{RATE, mix};
use super::road::{On, Rolls};

/// State of a tyre, as reported by src/wheels.rs. [`RIM`]: the tyre is gone, the wheel rolls on its rim.
pub(crate) const FLAT: u32 = 1;
pub(crate) const RIM: u32 = 2;
pub(crate) const UNKNOWN: u32 = 3;

/// Position of a wheel at the side in the grips: the other hand receives half the level (6 dB less).
pub(super) const ASIDE: f32 = 0.625;

/// Rotations per second at which every other pulse of a flat tyre starts to fade out, and at which it is gone; and the
/// factor for these rates with one to four damaged wheels.
const FLOPS: [f32; 2] = [2.8, 4.8];
const SHARED: [f32; 4] = [1.0, 0.72, 0.58, 0.50];
/// Attenuation of a flat tyre at speed: the share that remains, and the speeds at which it starts and is complete (m/s).
const FAST: (f32, [f32; 2]) = (0.80, [8.0, 32.0]);
/// Attenuation of constant conditions: the share that remains, the time until then (s), and the time in which it
/// recovers at a standstill (s). A change of speed by a quarter reverses most of it. The second one applies in addition
/// to a long drive with the same damage, whatever the speed.
const LASTS: (f32, f32, f32) = (0.75, 8.0, 3.0);
const GOES_ON: (f32, f32, f32) = (0.80, 40.0, 10.0);
/// Range of the rotation speed (rotations per second): below, the wheel counts as stationary.
const TURNS: [f32; 2] = [0.15, 50.0];
/// Distance covered per rotation (m). A bare rim is often blocked and is dragged over the road; its hits then follow
/// from the distance instead of the rotation, as if it turned.
const ROUND: f32 = 2.1;

/// Flop of a flat tyre, front and rear: the side wall folds, then the tread hits the road (frequency in Hz, level); and
/// the time between the two (s), which is at most a sixth of a rotation. The rear one is lower in frequency.
const FOLDS: [[f32; 2]; 2] = [[142.0, 0.150], [118.0, 0.135]];
const SLAPS: [[f32; 2]; 2] = [[92.0, 0.265], [70.0, 0.215]];
const BETWEEN: f32 = 0.030;

/// Hits of a rim: number per rotation; their maximum rate (1/s); the factor for it with one to four rims; and the random
/// variation of the interval between two of them.
const RATTLES: (f32, f32, [f32; 4], f32) = (3.0, 3.8, [1.0, 0.62, 0.45, 0.34], 0.45);
/// Hit of a rim, front and rear: click, and the ringing metal after it (Hz, level). On soft ground there is only a dull
/// one. The energy is between 120 and 220 Hz, above that of a flat tyre and of a sliding one.
const CLICKS: [[f32; 2]; 2] = [[214.0, 0.155], [196.0, 0.150]];
const RINGS: [[f32; 2]; 2] = [[172.0, 0.205], [156.0, 0.200]];
const DULL: [f32; 2] = [128.0, 0.140];
/// Level of the weakest hit relative to the strongest one. The lowest attenuation of constant conditions for a rim: its
/// hits remain at least 23 dB above the perception threshold.
const UNEVEN: f32 = 0.82;
const STAYS: f32 = 0.70;
/// The rim bounces after some of the hits: share of these, time until it falls back (s), and level relative to the hit.
const BOUNCE: (f32, [f32; 2], f32) = (0.35, [0.042, 0.062], 0.55);
/// Minimum time between two edges that a rim hits (s).
const EDGES: f32 = 0.20;

/// Time for which the title's own sound of a burst is waited for, and time after it in which the script may still
/// report that burst (s).
const WAITS: f32 = 0.030;
const OWN: f32 = 0.35;
/// Without a report for this time (s) the effect stops: the game's menu is open.
const OLD: f32 = 0.25;

/// For the pulse of a flat tyre in L2 and R2 (pedals.rs), so that it coincides with the one in the grips (ms,
/// `GetTickCount64`): the time at which the last pulse of a front and of a rear wheel is felt in the grips; and the
/// time until which such pulses are rendered.
static FELT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static ACTIVE: AtomicU64 = AtomicU64::new(0);
/// Duration of that pulse in the triggers, and how much earlier it starts, as the report for it is sent with a delay of
/// up to 15 ms (ms).
const PULSE: u64 = 45;
const EARLIER: u64 = 10;
/// Validity of [`ACTIVE`] after each block (ms).
const LEAVES: u64 = 150;

/// Whether L2 (0) or R2 (1) has the pulse of a flat tyre at the time `ms`. None: the grips have no such effect now.
pub(crate) fn flops(axle: usize, ms: u64) -> Option<bool> {
    let until = ACTIVE.load(Relaxed);
    (ms < until && until - ms <= LEAVES + 50).then(|| in_triggers(FELT[axle].load(Relaxed), ms))
}

/// A pulse of a front (0) or rear (1) wheel starts in the grips after this time (s).
fn felt(back: usize, after: f32) {
    FELT[back].store(crate::pedals::ticks() + (1000.0 * after + super::latency::output_ms()) as u64, Relaxed);
}

fn in_triggers(felt: u64, ms: u64) -> bool {
    (felt..felt + PULSE).contains(&(ms + EARLIER))
}

/// A tyre bursts or comes off its rim.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Burst {
    /// Position in the grips, from -1 (left) to 1 (right).
    pub side: f32,
    /// The rim hits the road.
    pub rim: bool,
    /// The title has played a sound of its own for it.
    pub own: bool,
}

/// Rotation of one wheel.
#[derive(Clone, Copy)]
struct Wheel {
    /// Phase (0 to 1), and number of rotations.
    at: f32,
    n: u32,
    /// Part of the mean interval that remains until the next hit of the rim.
    due: f32,
}

pub(super) struct Tyres {
    grains: Grains,
    wheels: [Wheel; 4],
    /// The latest report, and the time since then (s); and in the report before it: state of the tyres, and counters of
    /// edges and knocks. None: unknown.
    now: Rolls,
    since: f32,
    known: Option<[[u32; 4]; 3]>,
    /// How much slower the game's time runs than real time, and the strength as configured.
    pub slower: f32,
    strong: f32,
    /// Progress of both attenuations ([`LASTS`], [`GOES_ON`]; 0 to 1), and the speed at the last change (m/s).
    used: [f32; 2],
    pace: f32,
    /// A burst that waits for the title's own sound, and for how long already (s); time since the last such sound (s);
    /// and time since a rim hit an edge (s).
    burst: Option<(Burst, f32)>,
    own: f32,
    edge: f32,
    /// For the log: number of flops, hits of a rim, edges hit by a rim, bursts, and bursts with the title's own sound.
    told: [u32; 5],
}

/// Level (0 to 1) of the `n`th rotation at `often` rotations per second: every other one fades out between the rates
/// `from` and `to`, every other one of the remaining ones between twice these rates, and so on.
fn kept(n: u32, often: f32, [from, to]: [f32; 2]) -> f32 {
    let halved = often / (1u32 << n.trailing_zeros().min(6)) as f32;
    1.0 - ((halved - from) / (to - from)).clamp(0.0, 1.0)
}

impl Tyres {
    pub(super) fn new(seed: u64) -> Self {
        // The wheels start with different phases. The right ones are one rotation ahead, so that the pulses that remain
        // at speed alternate between the hands.
        let wheels = [(0.0, 0), (0.35, 1), (0.60, 0), (0.85, 1)].map(|(at, n)| Wheel { at, n, due: at });
        Self { grains: Grains::new(seed), wheels, now: Rolls::default(), since: 9.0, known: None, slower: 0.0, strong: 0.0, used: [0.0; 2], pace: 0.0, burst: None, own: 9.0, edge: 9.0, told: [0; 5] }
    }

    /// The state of the wheels, once per game frame.
    pub(super) fn tells(&mut self, now: &Rolls) {
        (self.now, self.since) = (*now, 0.0);
        if now.flat.contains(&UNKNOWN) {
            self.known = None;
            return;
        }
        // Tyres that are already damaged in the first report do not burst now.
        let [flat, over, knocks] = self.known.replace([now.flat, now.over, now.knocks]).unwrap_or([now.flat, now.over, now.knocks]);
        let new: [bool; 4] = std::array::from_fn(|i| self.counts(i) && now.flat[i] > flat[i]);
        if new.contains(&true) {
            let [left, right] = [0, 1].map(|side| new[side] || new[side + 2]);
            let side = if now.one != 0 || left == right { 0.0 } else if right { ASIDE } else { -ASIDE };
            self.used = [0.0; 2];
            self.burst = Some((Burst { side, rim: (0..4).any(|i| new[i] && now.flat[i] == RIM), own: false }, 0.0));
        }
        if let Some(i) = (0..4).find(|&i| self.counts(i) && now.flat[i] == RIM && (now.over[i] != over[i] || now.knocks[i] != knocks[i])) {
            self.runs_over(i);
        }
    }

    /// The title has started a loud sound of its own that is not replaced by an effect of the mod.
    pub(super) fn hears(&mut self) {
        self.own = 0.0;
    }

    /// Whether the wheel `i` is separate: a motorcycle's wheels are reported for both sides.
    fn counts(&self, i: usize) -> bool {
        self.now.one == 0 || i % 2 == 0
    }

    fn side(&self, i: usize) -> f32 {
        if self.now.one != 0 { 0.0 } else { [-ASIDE, ASIDE][i % 2] }
    }

    /// The rim of the wheel `i` runs over an edge or a stone: a hard metallic hit, and a lighter one as it falls back.
    fn runs_over(&mut self, i: usize) {
        if self.edge < EDGES || self.now.flies != 0 || self.strong == 0.0 {
            return;
        }
        (self.edge, self.wheels[i].due) = (0.0, self.wheels[i].due.max(0.6));
        self.told[2] += 1;
        let (side, by, g) = (self.side(i), self.strong, &mut self.grains);
        let [a, b, c] = [0.06, 0.06, 0.15].map(|by| g.unlike(by));
        g.strike(0.0, (214.0 * a, Crisp, 0.40 * by), (150.0 * b, Heavy, 0.50 * by), 0.0025, side);
        g.hit(0.050 * c, 190.0 * b, Heavy, 0.18 * by, side);
    }

    /// Called before each block of `frames`. `strong`: strength as configured, 1 at 100%. Returns a burst that is to be
    /// rendered now.
    pub(super) fn turn(&mut self, frames: usize, strong: f32) -> Option<Burst> {
        let dt = frames as f32 / RATE;
        self.strong = strong;
        for ago in [&mut self.since, &mut self.own, &mut self.edge] {
            *ago += dt;
        }
        if self.since > OLD || strong == 0.0 {
            // The next report starts afresh.
            (self.known, self.burst) = (None, None);
            return None;
        }
        self.rolls(dt);
        let (burst, waits) = self.burst.as_mut()?;
        *waits += dt;
        burst.own = self.own < OWN;
        let burst = (burst.own || *waits > WAITS).then_some(*burst)?;
        self.burst = None;
        self.told[3] += 1;
        self.told[4] += u32::from(burst.own);
        Some(burst)
    }

    fn rolls(&mut self, dt: f32) {
        let (now, pace) = (self.now, 1.0 - self.slower.clamp(0.0, 1.0));
        let damaged: [bool; 4] = std::array::from_fn(|i| self.counts(i) && (now.flat[i] == FLAT || now.flat[i] == RIM));
        let many = damaged.iter().filter(|d| **d).count();
        if many == 0 {
            self.used = [0.0; 2];
            return;
        }
        let along = 0.5 * (now.sides[0].along + now.sides[1].along).abs() * pace;
        let along = if along.is_finite() { along } else { 0.0 };
        let often: [f32; 4] = std::array::from_fn(|i| {
            let turns = if now.turns[i].is_finite() { now.turns[i].abs() * pace } else { 0.0 };
            let dragged = if now.flat[i] == RIM { along / ROUND } else { 0.0 };
            if turns < 0.5 * dragged { dragged } else { turns }.min(TURNS[1])
        });
        let goes = now.flies == 0 && (0..4).any(|i| damaged[i] && often[i] > TURNS[0]);
        if (along - self.pace).abs() > 0.25 * self.pace + 1.0 {
            (self.used[0], self.pace) = (0.25 * self.used[0], along);
        }
        for (used, (_, long, back)) in self.used.iter_mut().zip([LASTS, GOES_ON]) {
            *used = (*used + if goes { dt / long } else { -dt / back }).clamp(0.0, 1.0);
        }
        if goes {
            ACTIVE.store(crate::pedals::ticks() + LEAVES, Relaxed);
            let fast = ((along - FAST.1[0]) / (FAST.1[1] - FAST.1[0])).clamp(0.0, 1.0);
            let by = mix([1.0, LASTS.0], self.used[0]) * mix([1.0, GOES_ON.0], self.used[1]);
            let rims = (0..4).filter(|&i| damaged[i] && now.flat[i] == RIM).count();
            for i in (0..4).filter(|&i| damaged[i] && often[i] > TURNS[0]) {
                if now.flat[i] == RIM {
                    let rate = (RATTLES.0 * often[i]).min(RATTLES.1) * RATTLES.2[rims - 1];
                    self.rattles(i, rate, by.max(STAYS) * self.strong, dt);
                } else {
                    self.turns(i, often[i], SHARED[many - 1], by * mix([1.0, FAST.0], fast) * self.strong, dt);
                }
            }
        }
    }

    /// Advances the flat wheel `i` by `dt` seconds at `often` rotations per second, and schedules its pulses at the level
    /// `by`. `shared`: factor for the rates at which pulses are left out.
    fn turns(&mut self, i: usize, often: f32, shared: f32, by: f32, dt: f32) {
        let (back, side, wheel) = (i / 2, self.side(i), self.wheels[i]);
        let at = wheel.at + often * dt;
        (self.wheels[i].at, self.wheels[i].n) = (at.fract(), wheel.n.wrapping_add(at as u32));
        // The position at which it flops is passed now, or at the beginning of the next rotation.
        let Some((later, far)) = [0u32, 1].map(|later| (later, later as f32 - wheel.at)).into_iter().find(|(_, far)| (0.0..often * dt).contains(far)) else { return };
        let (after, part) = (far / often, kept(wheel.n + later, often, FLOPS.map(|r| r * shared)));
        if part < 0.2 {
            return;
        }
        let g = &mut self.grains;
        let [a, b, c] = [0.05, 0.05, 0.12].map(|by| g.unlike(by));
        let (by, late) = (by * part * c, BETWEEN.min(0.16 / often));
        felt(back, after + late);
        self.told[0] += 1;
        let ([fold, soft], [slap, loud]) = (FOLDS[back], SLAPS[back]);
        g.hit(after, fold * a, Round, soft * by, side);
        g.hit(after + late, slap * b, if back > 0 { Thud } else { Round }, loud * by, side);
    }

    /// Advances the rim of the wheel `i` by `dt` seconds at `rate` hits per second on average, and schedules its hit at
    /// the level `by`.
    fn rattles(&mut self, i: usize, rate: f32, by: f32, dt: f32) {
        let after = self.wheels[i].due / rate;
        self.wheels[i].due -= rate * dt;
        if after >= dt {
            return;
        }
        let ground = &self.now.sides[i % 2];
        let soft = [On::Grass, On::Earth, On::Sand, On::Mud].iter().any(|on| *on as u32 == ground.on) || ground.cover > 0.4 && ground.press > 0.4;
        let (back, side, g) = (i / 2, self.side(i), &mut self.grains);
        self.wheels[i].due += g.unlike(RATTLES.3);
        let [a, b] = [0.06; 2].map(|by| g.unlike(by));
        let by = by * mix([UNEVEN, 1.0], g.dice.roll());
        felt(back, after);
        self.told[1] += 1;
        if soft {
            g.hit(after, DULL[0] * a, Thud, DULL[1] * by, side);
            return;
        }
        let ([click, sharp], [ring, loud]) = (CLICKS[back], RINGS[back]);
        g.strike(after, (click * a, Crisp, sharp * by), (ring * b, Heavy, loud * by), 0.0015, side);
        if g.dice.roll() < BOUNCE.0 {
            let falls = mix(BOUNCE.1, g.dice.roll());
            g.hit(after + falls, 1.06 * ring * b, Heavy, BOUNCE.2 * loud * by, side);
        }
    }

    /// Resets the state when the player is no longer in a vehicle. Pulses that are already scheduled play to their end.
    pub(super) fn rests(&mut self) {
        (self.since, self.known, self.burst, self.used) = (9.0, None, None, [0.0; 2]);
    }

    /// Adds the effect to `block`, at the level of the title's mix.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]]) {
        self.grains.blend(block);
    }

    /// Expected level within the next `frames`, at the level of the title's mix (for order.rs).
    pub(super) fn soon(&self, frames: i32) -> f32 {
        self.grains.soon(frames).min(1.0) / LOUDER
    }

    /// Summary for the log since the last call; None: no events.
    pub(super) fn told(&mut self) -> Option<String> {
        let [flops, hits, edges, bursts, own] = std::mem::take(&mut self.told);
        (flops + hits + edges + bursts > 0).then(|| format!("damaged tyres: {flops} flops, {hits} hits of a rim, {edges} edges under one, {bursts} bursts, {own} of them with the game's own sound"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt::levels;
    use super::super::grain::{HIGHEST, tests::parts};
    use super::super::road::tests::rolls;
    use super::*;

    /// Radius of the wheels (m).
    const HIGH: f32 = 0.32;

    /// A vehicle at `v` m/s on this ground with these tyres.
    fn at(v: f32, on: On, flat: [u32; 4]) -> Rolls {
        Rolls { sides: [rolls(on, v); 2], flat, turns: [v / (std::f32::consts::TAU * HIGH); 4], long: 2.7, ..Rolls::default() }
    }

    /// `seconds` of the effect at the actuators. `does`: state of the wheels at a time (s), reported 27 times per second.
    fn drive(tyres: &mut Tyres, seconds: f32, does: impl Fn(f32) -> Rolls) -> (Vec<[f32; 2]>, Vec<(usize, Burst)>) {
        let (mut all, mut bursts) = (vec![[0.0f32; 2]; (seconds * RATE) as usize], vec![]);
        for (i, block) in all.chunks_mut(480).enumerate() {
            if i % 11 % 4 == 0 {
                tyres.tells(&does(i as f32 * 0.01));
            }
            bursts.extend(tyres.turn(block.len(), 1.0).map(|b| (i, b)));
            tyres.add(block);
        }
        (all.iter().map(|x| x.map(|x| x * LOUDER)).collect(), bursts)
    }

    fn goes(seconds: f32, now: Rolls) -> Vec<[f32; 2]> {
        drive(&mut Tyres::new(5), seconds, |_| now).0
    }

    fn one(of: &[[f32; 2]], hand: usize) -> Vec<f32> {
        of.iter().map(|x| x[hand]).collect()
    }

    fn over(of: &[[f32; 2]]) -> [f32; 2] {
        [0, 1].map(|hand| levels(&one(of, hand), 3).into_iter().fold(f32::MIN, f32::max))
    }

    /// Times (ms) of the separate pulses in one hand: maxima above `least` dB, at least `apart` ms from each other.
    fn pulses(of: &[[f32; 2]], hand: usize, least: f32, apart: usize) -> Vec<usize> {
        let ms = levels(&one(of, hand), 3);
        (0..ms.len()).filter(|&i| ms[i] > least && ms[i.saturating_sub(apart)..(i + apart).min(ms.len())].iter().all(|x| *x <= ms[i])).collect()
    }

    /// Share of the energy above 150 Hz.
    fn sharp(of: &[[f32; 2]], hand: usize) -> f32 {
        parts(&one(of, hand), [[150, 800]])[0]
    }

    #[test]
    fn a_flat_tyre_has_one_pulse_per_rotation_on_its_side() {
        // 4 m/s: two rotations per second.
        let all = [0, 1, 2, 3].map(|i| goes(4.0, at(4.0, On::Asphalt, std::array::from_fn(|n| u32::from(n == i)))));
        for (i, all) in all.iter().enumerate() {
            let (near, levels) = (i % 2, over(all));
            let times = pulses(all, near, 24.0, 60);
            assert!((7..=8).contains(&times.len()) && times.windows(2).all(|w| (480..525).contains(&(w[1] - w[0]))), "{i}: {times:?}");
            // A single event has to reach about 32 dB in one hand to be noticed while driving.
            assert!((31.5..36.0).contains(&levels[near]) && (4.5..7.5).contains(&(levels[near] - levels[1 - near])), "{i}: {levels:?}");
        }
        // The front ones are higher in frequency.
        let high = [0, 2].map(|i| parts(&one(&all[i], 0), [[110, 800]])[0]);
        assert!(high[0] > 1.3 * high[1], "{high:?}");
        // A motorcycle's wheel belongs to both hands.
        let two = goes(3.0, Rolls { one: 1, ..at(4.0, On::Asphalt, [FLAT, FLAT, 0, 0]) });
        assert!(two.iter().all(|x| x[0] == x[1]) && pulses(&two, 0, 24.0, 60).len() <= 6);
        // Without damage, at a standstill and in the air there is no effect.
        let flat = at(8.0, On::Asphalt, [FLAT; 4]);
        for now in [at(8.0, On::Asphalt, [0; 4]), at(0.0, On::Asphalt, [FLAT; 4]), Rolls { flies: 1, ..flat }, Rolls { flat: [UNKNOWN; 4], ..flat }, Rolls { turns: [f32::NAN; 4], ..flat }] {
            assert!(goes(1.0, now).iter().all(|x| *x == [0.0; 2]), "{now:?}");
        }
    }

    /// A rim that does not turn is dragged: hits by the distance covered. At a standstill, and for a flat tyre, none.
    #[test]
    fn a_blocked_rim_hits_the_road_as_it_is_dragged() {
        let dragged = |v: f32, state: u32| over(&goes(4.0, Rolls { turns: [0.0; 4], ..at(v, On::Asphalt, [state, 0, 0, 0]) }))[0];
        assert!([6.0, 16.0, 32.0].iter().all(|v| (29.0..36.0).contains(&dragged(*v, RIM))), "{:?}", [6.0, 16.0, 32.0].map(|v| dragged(v, RIM)));
        assert!(dragged(0.0, RIM) < 0.0 && dragged(16.0, FLAT) < 0.0);
    }

    /// Neither the rate of the pulses nor their share of the time increases with the speed; those of a flat tyre are
    /// weaker.
    #[test]
    fn at_speed_the_pulses_are_fewer_and_weaker() {
        for state in [FLAT, RIM] {
            for flat in [[state, 0, 0, 0], [state, state, 0, 0], [state; 4]] {
                let mut levels_at = vec![];
                for v in [6.0, 10.0, 16.0, 24.0, 32.0, 45.0] {
                    let all = goes(4.0, at(v, On::Asphalt, flat));
                    let ms = levels(&one(&all, 0), 3);
                    let felt = ms.iter().filter(|x| **x > 14.0).count() as f32 / ms.len() as f32;
                    let many = pulses(&all, 0, 20.0, 45).len() as f32 / 4.0;
                    assert!(felt < 0.27 && (0.7..=7.5).contains(&many), "{flat:?} at {v}: {many} per s, {felt}");
                    levels_at.push(over(&all)[0]);
                }
                // With several wheels, some pulses coincide.
                assert!(state == RIM || flat[1] != 0 || levels_at[0] > levels_at[4] + 0.8, "{flat:?}: {levels_at:?}");
                assert!(levels_at.iter().all(|x| (26.0..37.0).contains(x)), "{flat:?}: {levels_at:?}");
            }
        }
        // Every other rotation fades out gradually, not at once.
        let odd = [2.0, 3.0, 4.0, 4.5, 6.0].map(|often| kept(7, often, FLOPS));
        assert!(odd[0] == 1.0 && odd.windows(2).all(|w| w[0] > w[1]) && odd[4] == 0.0 && kept(6, 5.0, FLOPS) == 1.0 && kept(6, 10.0, FLOPS) == 0.0 && kept(0, 50.0, FLOPS) == 1.0, "{odd:?}");
    }

    #[test]
    fn constant_conditions_are_attenuated_until_the_speed_changes() {
        for state in [FLAT, RIM] {
            let speed = |t: f32| if t < 14.0 { 5.0 } else { 8.0 };
            let (all, _) = drive(&mut Tyres::new(5), 17.0, |t| at(speed(t), On::Asphalt, [state, 0, 0, 0]));
            let [first, later, again] = [0.0, 11.0, 14.0].map(|from| over(&all[(from * RATE) as usize..((from + 2.0) * RATE) as usize])[0]);
            assert!((2.0..6.0).contains(&(first - later)) && again > later + 0.5, "{state}: {first} {later} {again}");
        }
        // A long drive at varying speed: weaker, but still perceptible. After a standstill, or with another damaged
        // tyre, the effect has its full level again.
        let speed = |t: f32| if (60.0..75.0).contains(&t) { 0.0 } else { 6.0 + 3.0 * (0.4 * t).sin() };
        let flat = |t: f32| if t < 90.0 { [FLAT, 0, 0, 0] } else { [FLAT, FLAT, 0, 0] };
        let (all, bursts) = drive(&mut Tyres::new(5), 95.0, |t| at(speed(t), On::Asphalt, flat(t)));
        let level = |from: f32| over(&all[(from * RATE) as usize..((from + 4.0) * RATE) as usize])[0];
        let [first, later, rested, another] = [0.0, 55.0, 75.0, 90.1].map(level);
        assert!((1.5..8.0).contains(&(first - later)) && later > 23.0 && rested > first - 1.5 && another > first - 1.5 && bursts.len() == 1, "{first} {later} {rested} {another}");
    }

    /// At any speed: three to five hits a second at irregular intervals, each at least 23 dB strong even after a long
    /// drive under constant conditions, in both hands.
    #[test]
    fn a_bare_rim_is_an_uneven_metallic_rattle() {
        for (wheel, v) in [(0, 3.0), (0, 12.0), (2, 27.0), (1, 40.0)] {
            let all = goes(60.0, at(v, On::Asphalt, std::array::from_fn(|i| if i == wheel { RIM } else { 0 })));
            let near = wheel % 2;
            let times = pulses(&all, near, 21.6, 70);
            let gaps: Vec<f32> = times.windows(2).map(|w| (w[1] - w[0]) as f32).collect();
            let mean = gaps.iter().sum::<f32>() / gaps.len() as f32;
            let varies = (gaps.iter().map(|g| (g - mean).powi(2)).sum::<f32>() / gaps.len() as f32).sqrt() / mean;
            let ms = levels(&one(&all, near), 3);
            let hits: Vec<f32> = times.iter().map(|&t| ms[t]).collect();
            let [first, least] = [&hits[..8], &hits[..]].map(|h| h.iter().copied().fold(f32::MAX, f32::min));
            let ([left, right], bands) = (over(&all), parts(&one(&all, near), [[120, 230], [20, 100]]));
            println!("{wheel} at {v}: {mean:.0} ms apart, varies {varies:.2}, first {first:.1}, least {least:.1}, {left:.1} and {right:.1} dB, {bands:.2?}");
            assert!((200.0..330.0).contains(&mean) && varies > 0.2 && least >= 23.0 && first > 26.0, "{wheel} at {v}");
            assert!((28.0..31.5).contains(&left.max(right)) && (4.5..7.5).contains(&(left - right).abs()) && bands[0] > 0.6 && bands[1] < 0.15, "{wheel} at {v}");
        }
        let [flat, rim, soft] = [(FLAT, On::Asphalt), (RIM, On::Asphalt), (RIM, On::Grass)].map(|(state, on)| goes(4.0, at(5.0, on, [state, 0, 0, 0])));
        let ([rim_db, _], [soft_db, _]) = (over(&rim), over(&soft));
        assert!(sharp(&rim, 0) > 2.0 * sharp(&flat, 0) && sharp(&soft, 0) < 0.6 * sharp(&rim, 0), "{} {} {}", sharp(&rim, 0), sharp(&flat, 0), sharp(&soft, 0));
        assert!((24.0..rim_db - 1.0).contains(&soft_db), "{rim_db} {soft_db}");
        // An edge: harder than the rattle, and only one hit for several edges in succession.
        let mut tyres = Tyres::new(5);
        let (all, _) = drive(&mut tyres, 2.0, |t| Rolls { over: [u32::from(t > 1.0) + u32::from(t > 1.1), 0, 0, 0], ..at(3.0, On::Asphalt, [RIM, 0, 0, 0]) });
        let [before, edge] = [0.0, 1.0].map(|from| over(&all[(from * RATE) as usize..((from + 0.2) * RATE) as usize])[0]);
        assert!(tyres.told[2] == 1 && edge > before + 1.5 && edge < 40.0, "{before} {edge}");
        assert!(tyres.told().is_some_and(|t| t.contains(" hits of a rim, 1 edges")) && tyres.told().is_none());
    }

    #[test]
    fn a_tyre_bursts_once_and_not_as_the_player_enters_the_vehicle() {
        // Bursts within two seconds, where the state of the tyres changes from `then` to `now` after one second.
        let of = |then: [u32; 4], now: [u32; 4], one: u32| drive(&mut Tyres::new(5), 2.0, |t| Rolls { one, ..at(10.0, On::Asphalt, if t < 1.0 { then } else { now }) }).1;
        let burst = |side: f32, rim: bool| Burst { side, rim, own: false };
        for (then, now, one, is) in [
            ([0; 4], [0, FLAT, 0, 0], 0, burst(ASIDE, false)),
            ([0; 4], [0, 0, FLAT, 0], 0, burst(-ASIDE, false)),
            ([0; 4], [FLAT, FLAT, 0, 0], 0, burst(0.0, false)),
            ([0, 0, 0, FLAT], [0, 0, 0, RIM], 0, burst(ASIDE, true)),
            ([0; 4], [0, 0, FLAT, FLAT], 1, burst(0.0, false)),
        ] {
            let all = of(then, now, one);
            assert!(all.len() == 1 && all[0].1 == is && (102..110).contains(&all[0].0), "{then:?} {now:?}: {all:?}");
        }
        assert!(of([FLAT; 4], [FLAT; 4], 0).is_empty() && of([UNKNOWN; 4], [FLAT; 4], 0).is_empty() && of([RIM; 4], [0; 4], 0).is_empty());
        // The title's own sound, shortly before the report or shortly after it.
        for heard in [84, 101] {
            let (mut tyres, mut bursts) = (Tyres::new(5), vec![]);
            for i in 0..130 {
                if i % 4 == 0 {
                    tyres.tells(&at(10.0, On::Asphalt, [u32::from(i >= 100), 0, 0, 0]));
                }
                if i == heard {
                    tyres.hears();
                }
                bursts.extend(tyres.turn(480, 1.0).map(|b| (i, b)));
            }
            assert_eq!(bursts, [(heard.max(100), Burst { own: true, ..burst(-ASIDE, false) })]);
        }
        // After the game's menu, tyres that burst in the meantime are not new.
        let mut tyres = Tyres::new(5);
        tyres.tells(&at(10.0, On::Asphalt, [0; 4]));
        (0..60).for_each(|_| assert_eq!(tyres.turn(480, 1.0), None));
        tyres.tells(&at(10.0, On::Asphalt, [FLAT; 4]));
        assert!((0..10).all(|_| tyres.turn(480, 1.0).is_none()));
    }

    #[test]
    fn the_triggers_follow_the_pulses_in_the_grips() {
        // Felt at 1000 ms: the trigger's pulse starts 10 ms earlier and lasts 45 ms.
        let on: Vec<u64> = (900..1200).filter(|&ms| in_triggers(1000, ms)).collect();
        assert_eq!((on[0], on.len(), on[44]), (990, 45, 1034));
        assert!(!in_triggers(0, 1000) && !in_triggers(2000, 1000));
    }

    #[test]
    fn implausible_values_and_a_strength_of_zero_have_no_effect() {
        let odd = f32::NAN;
        let mut tyres = Tyres::new(3);
        let (all, _) = drive(&mut tyres, 3.0, |t| {
            let mut now = at(12.0, On::Asphalt, [if t < 1.0 { 9 } else { RIM }; 4]);
            (now.sides[0].along, now.sides[1].on, now.sides[0].cover, now.over, now.long) = (odd, 99, odd, [(t * 9.0) as u32; 4], odd);
            now.turns = [1e9, 6.0, f32::INFINITY, odd];
            now
        });
        assert!(all.iter().flatten().all(|x| x.is_finite() && x.abs() <= HIGHEST) && over(&all)[1] > 20.0);
        let mut tyres = Tyres::new(3);
        let mut block = [[0.0; 2]; 480];
        for i in 0..200 {
            tyres.tells(&at(8.0, On::Asphalt, [u32::from(i > 100); 4]));
            assert!(tyres.turn(480, 0.0).is_none());
            tyres.add(&mut block);
        }
        assert!(block.iter().all(|x| *x == [0.0; 2]) && tyres.told().is_none());
    }
}
