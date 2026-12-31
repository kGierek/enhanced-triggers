//! Refuelling at the pump: the fuel in the hose and in the nozzle, which the player holds in the right hand, and the valve
//! that closes when the tank is full. src/ride.rs reports both.
//!
//! The flow consists of single rounded pulses with varying pitch, level and interval, as a continuous signal is perceived
//! as a hum. At irregular intervals a larger bubble passes: three pulses close together with rising pitch, and a pause after
//! them. The fuller the tank, the higher the flow, as the sound of a can that is being filled: a whole tone for each fifth
//! ([`fifths`]). The title gives the pad only faint sounds for the flow and the valve, which are not played meanwhile
//! ([`instead`]).

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

use super::grain::{Grains, Shape::{Crisp, Round}, side};
use super::heard::What;
use super::rain::{RATE, mix};
use super::recoil::micros;
use super::{LOUDER, RING};

/// Bank of the title's sounds of a petrol pump.
pub(super) const PUMP: u32 = 2;

// Levels are shares of the range of the actuators at 100 %; the values in dB are above the perception threshold (felt.rs).
/// Level of a pulse of 21 dB at these frequencies (Hz).
const EVEN: [(f32, f32); 8] = [(34.0, 0.115), (42.0, 0.088), (50.0, 0.0725), (62.0, 0.063), (74.0, 0.060), (86.0, 0.0585), (98.0, 0.0597), (112.0, 0.0627)];
/// How much each full fifth of the tank raises all of these frequencies: a whole tone (octaves). The levels follow [`EVEN`],
/// so that the hand feels the same strength.
const TONE: f32 = 2.0 / 12.0;
/// The pulses of the flow into an empty tank: frequency (Hz), relative level (21 to 22.3 dB), and the time from one to the next (s).
const PITCH: [f32; 2] = [34.0, 62.0];
const LEVEL: [f32; 2] = [1.0, 1.16];
const EVERY: [f32; 2] = [0.0625, 0.110];
/// The three pulses of a larger bubble: frequency (Hz), relative level, and the time to the next one (s); the time after the
/// last one is the pause. They overlap a little and reach 23.5 dB together.
const LARGER: [(f32, f32, [f32; 2]); 3] = [(37.0, 1.04, [0.044, 0.052]), (47.0, 1.10, [0.038, 0.046]), (59.0, 1.16, [0.120, 0.170])];
/// Time to the first larger bubble, and from one to the next (s).
const FIRST: [f32; 2] = [0.4, 0.8];
const AGAIN: [f32; 2] = [0.8, 1.5];
/// The flow begins with this part of its level, and has the whole one after this time (s).
const FROM: f32 = 0.4;
const RISES: f32 = 0.2;
/// The left hand has 8 dB less than the right one, and 6 dB less when the valve closes.
const LEFT: [f32; 2] = [0.4, 0.5];
/// The valve closes: frequency (Hz) and level of the click and of the pulse behind it, 29 dB, and the delay of the latter (s).
const VALVE: [(f32, f32); 2] = [(178.0, 0.26), (66.0, 0.16)];
const LATE: f32 = 0.004;
/// Random variation of frequency and level.
const UNLIKE: f32 = 0.05;

/// When the script last reported that the fuel flows (µs, see [`micros`]); 0: it does not. A report that is older than
/// `STALE` (µs) is no longer valid, as in the pause menu.
static FLOWS: AtomicU64 = AtomicU64::new(0);
const STALE: u64 = 250_000;
/// The valve closes in so many ms, plus 1; 0: it does not.
static SHUTS: AtomicU64 = AtomicU64::new(0);
/// The number of fifths of the tank that are full, as last reported.
static LIT: AtomicU8 = AtomicU8::new(0);
/// Until when the title's sounds of the pump belong to the flow or to the valve (frames of the ring): for `AFTER` frames
/// after the latest block with one of them.
static COVERS: AtomicU64 = AtomicU64::new(0);
const AFTER: u64 = 7200;

/// Whether the effect is switched on and can be played.
pub(crate) fn wanted() -> bool {
    super::plays() && super::is_new() && crate::settings::haptics_fuel() > 0.0
}

/// Called by the script in every frame at the pump: whether the fuel flows.
pub(crate) fn flows(is: bool) {
    FLOWS.store(if is { micros() } else { 0 }, Relaxed);
}

/// Called by the script while the fuel flows: how many fifths of the tank are full, 0 to 5. The next pulse has the new pitch.
pub(crate) fn fifths(lit: u8) {
    LIT.store(lit.min(5), Relaxed);
}

/// Called by the script: the valve closes in `after` ms.
pub(crate) fn shuts(after: u64) {
    SHUTS.store(after + 1, Relaxed);
}

/// Whether a sound of the pump at the time `at` (frames of the ring) belongs to the flow or to the valve. items.rs makes no
/// contact of it.
pub(super) fn covers(at: u64) -> bool {
    at < COVERS.load(Relaxed)
}

/// For the tests of items.rs.
#[cfg(test)]
pub(super) fn covers_until(at: u64) {
    COVERS.store(at, Relaxed);
}

/// Whether the effects from here replace the title's own copy of that sound on the pad (level.rs).
pub(super) fn instead(what: What) -> bool {
    what == What::Bank(PUMP) && covers(RING.got())
}

/// Whether the fuel flows at `now` (µs) by the latest report, `told`, with R2 at the position `pull`. The report is up to one
/// frame of the title old; R2 is read here so that the flow ends at once when it is released.
fn runs(told: u64, now: u64, pull: u8) -> bool {
    told != 0 && now.saturating_sub(told) < STALE && pull > crate::ride::LETS_GO
}

/// The flow, up to the start of the next block (s).
#[derive(Clone, Copy)]
struct Stream {
    /// How long it has lasted; the time to the next pulse; and the time from the beginning to the next larger bubble.
    lasts: f32,
    next: f32,
    larger: f32,
    /// The next pulse is this one of a larger bubble.
    part: Option<usize>,
}

/// Source of the effect, used on the audio thread.
pub(super) struct Fuel {
    grains: Grains,
    stream: Option<Stream>,
    /// The number of fifths of the tank that are full.
    lit: u8,
    /// For the log: seconds of flow, pulses, larger bubbles, and how often the valve closed.
    seconds: f32,
    count: [u32; 3],
}

impl Fuel {
    pub(super) fn new(seed: u64) -> Self {
        Self { grains: Grains::new(seed), stream: None, lit: 0, seconds: 0.0, count: [0; 3] }
    }

    /// Called before each block of `frames` frames, which starts at the ring position `from`. `strong`: the configured
    /// strength, 0 if disabled.
    pub(super) fn turn(&mut self, from: u64, frames: usize, strong: f32) {
        self.lit = LIT.load(Relaxed);
        let flows = runs(FLOWS.load(Relaxed), micros(), crate::pad::for_triggers().1[1]);
        self.step(from, frames, strong, flows, SHUTS.swap(0, Relaxed).checked_sub(1));
    }

    /// `shuts`: the valve closes in so many ms.
    fn step(&mut self, from: u64, frames: usize, strong: f32, flows: bool, shuts: Option<u64>) {
        if !(strong > 0.0) {
            if self.stream.take().is_some() || !self.grains.rests() {
                self.grains.call_off();
                COVERS.store(0, Relaxed);
            }
            return;
        }
        if flows || shuts.is_some() {
            COVERS.store(from + frames as u64 + AFTER, Relaxed);
        }
        // Pulses that have begun are completed, within 50 ms.
        if let Some(after) = shuts {
            self.stream = None;
            self.grains.call_off();
            let g = &mut self.grains;
            let [(click, loud), (pulse, body)] = VALVE.map(|(hz, loud)| (hz * g.unlike(UNLIKE), loud * strong));
            g.strike(after as f32 / 1000.0, (click, Crisp, loud), (pulse, Round, body), LATE, side(LEFT[1]));
            self.count[2] += 1;
        } else if flows {
            self.bubbles(frames as f32 / RATE, strong);
        } else {
            self.stream = None;
        }
    }

    /// The pulses that begin in the next `block` seconds.
    fn bubbles(&mut self, block: f32, strong: f32) {
        let g = &mut self.grains;
        let mut s = self.stream.unwrap_or_else(|| Stream { lasts: 0.0, next: 0.0, larger: mix(FIRST, g.dice.roll()), part: None });
        while s.next < block {
            let (at, since) = (s.next, s.lasts + s.next);
            if s.part.is_none() && since >= s.larger {
                (s.part, s.larger) = (Some(0), since + mix(AGAIN, g.dice.roll()));
                self.count[1] += 1;
            }
            let (hz, level, every) = match s.part {
                Some(n) => (LARGER[n].0 * g.unlike(UNLIKE), LARGER[n].1, LARGER[n].2),
                None => (mix(PITCH, g.dice.roll()), mix(LEVEL, g.dice.roll()), EVERY),
            };
            let hz = hz * (TONE * f32::from(self.lit)).exp2();
            s.part = s.part.map(|n| n + 1).filter(|&n| n < LARGER.len());
            let rises = mix([FROM, 1.0], (since / RISES).min(1.0));
            g.touch(at, hz, Round, even(hz) * level * rises * strong, side(LEFT[0]));
            self.count[0] += 1;
            s.next = at + mix(every, g.dice.roll());
        }
        (s.lasts, s.next) = (s.lasts + block, s.next - block);
        self.seconds += block;
        self.stream = Some(s);
    }

    /// Adds the effect to a part of the block, limited to the range of the actuators, and returns its level in the near
    /// future (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        let soon = self.grains.soon(super::order::AHEAD).min(1.0) / LOUDER;
        self.grains.blend(to);
        soon
    }

    /// Text for the log about the time since the last call. None: there was nothing.
    pub(super) fn told(&mut self) -> Option<String> {
        let ([pulses, bubbles, valve], seconds) = (std::mem::take(&mut self.count), std::mem::take(&mut self.seconds));
        (pulses + valve > 0).then(|| format!("refuelling: {seconds:.1} s of flow, {pulses} pulses, {bubbles} larger bubbles, {} fifths full; the valve closed {valve}x", self.lit))
    }
}

/// Level of a pulse of 21 dB at the frequency `hz`.
fn even(hz: f32) -> f32 {
    let n = EVEN[1..EVEN.len() - 1].iter().take_while(|at| hz > at.0).count();
    let [(from, low), (to, high)] = [EVEN[n], EVEN[n + 1]];
    mix([low, high], ((hz - from) / (to - from)).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::super::{FRAME, felt, tests::one};
    use super::*;

    /// The signal at the actuators for so many seconds, and the blocks in which a pulse begins. `at`: for the time of each
    /// block (s) whether the fuel flows, and in how many ms the valve closes.
    fn plays(seed: u64, seconds: f32, strong: f32, at: impl Fn(f32) -> (bool, Option<u64>)) -> (Vec<[f32; 2]>, Vec<f32>, Fuel) {
        filling(seed, seconds, strong, |_| 0, at)
    }

    /// The same with the number of full fifths of the tank at the time of each block.
    fn filling(seed: u64, seconds: f32, strong: f32, lit: impl Fn(f32) -> u8, at: impl Fn(f32) -> (bool, Option<u64>)) -> (Vec<[f32; 2]>, Vec<f32>, Fuel) {
        let (mut fuel, mut all, mut begins) = (Fuel::new(seed), vec![], vec![]);
        for t in (0..(seconds * RATE) as usize / FRAME).map(|n| (n * FRAME) as f32 / RATE) {
            fuel.lit = lit(t);
            let mut block = [[0.0; 2]; FRAME];
            let ((flows, shuts), had) = (at(t), fuel.count[0]);
            fuel.step(RING.got(), FRAME, strong, flows, shuts);
            begins.extend((fuel.count[0] > had).then_some(t));
            fuel.add(&mut block);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            all.extend(block.map(|x| x.map(|x| x * LOUDER)));
        }
        (all, begins, fuel)
    }

    /// Length of a block (s).
    const BLOCK: f32 = FRAME as f32 / RATE;

    fn hand(of: &[[f32; 2]], from: f32, to: f32, i: usize) -> Vec<f32> {
        of[(from * RATE) as usize..((to * RATE) as usize).min(of.len())].iter().map(|x| x[i]).collect()
    }

    /// 9 to 16 pulses a second of 21 to 23.5 dB in the right hand, at irregular intervals and with pauses between them, and 8
    /// dB less in the left hand, however full the tank is.
    #[test]
    fn the_flow_is_irregular_and_no_hum() {
        let _one = one();
        for (seed, lit) in (1..13).zip((0..6).cycle()) {
            let (of, begins, mut fuel) = filling(seed * 7919, 6.0, 1.0, |_| lit, |_| (true, None));
            let [left, right] = [0, 1].map(|i| hand(&of, 0.0, 6.0, i));
            let levels = felt::levels(&right, 3);
            let top = |from: f32, to: f32| levels[(1000.0 * from) as usize..(1000.0 * to) as usize].iter().copied().fold(0.0, f32::max);
            let each: Vec<f32> = begins.windows(2).filter(|w| w[0] > RISES).map(|w| top(w[0], w[1])).collect();
            let [least, most] = [each.iter().copied().fold(99.0, f32::min), each.iter().copied().fold(0.0, f32::max)];
            let every: Vec<f32> = begins.windows(2).map(|w| w[1] - w[0]).collect();
            let mean = every.iter().sum::<f32>() / every.len() as f32;
            let varies = (every.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / every.len() as f32).sqrt() / mean;
            let quiet = levels[..6000].iter().filter(|x| **x < 12.0).count() as f32 / 6000.0;
            let apart = felt::over(&right) - felt::over(&left);
            println!("{lit} fifths: {} pulses, {:.0} ms apart, varies {varies:.2}, {least:.1} to {most:.1} dB, the left hand {apart:.1} less, quiet {quiet:.2}", begins.len(), 1000.0 * mean);
            assert!(least > 20.5 && (22.3..24.0).contains(&most) && (7.5..8.5).contains(&apart));
            assert!(varies > 0.2 && quiet > 0.4 && right.iter().all(|x| x.abs() < 0.2));
            for from in 0..5 {
                let n = begins.iter().filter(|at| (from as f32..from as f32 + 1.0).contains(at)).count();
                assert!((9..=16).contains(&n), "{n} from {from} s on");
            }
            // The larger bubbles, 0.8 to 1.6 s apart.
            let [n, bubbles, valve] = fuel.count;
            assert!((4..=7).contains(&bubbles) && valve == 0 && n as usize == begins.len(), "{n} {bubbles}");
            assert!(fuel.told().unwrap().starts_with("refuelling: 6.0 s of flow, ") && fuel.told().is_none());
        }
    }

    /// The time from the beginning of each pulse to its end in the right hand (s), as long as the pulses do not overlap.
    fn long(of: &[[f32; 2]]) -> Vec<f32> {
        let mut runs: Vec<[usize; 2]> = vec![];
        for (i, _) in of.iter().enumerate().filter(|(_, x)| x[1] != 0.0) {
            match runs.last_mut() {
                // A wave can pass through exactly zero.
                Some(run) if i - run[1] < 5 => run[1] = i,
                _ => runs.push([i, i]),
            }
        }
        runs.iter().map(|run| (run[1] - run[0]) as f32 / RATE).collect()
    }

    /// A whole tone higher with each full fifth of the tank: every pulse is as much shorter, and begins at the same time. A
    /// change applies from the next pulse on, and also within a larger bubble.
    #[test]
    fn the_flow_rises_as_the_tank_fills() {
        let _one = one();
        let flow = |seed: u64, seconds: f32, lit: &dyn Fn(f32) -> u8| filling(seed, seconds, 1.0, lit, |_| (true, None));
        for seed in 1..8 {
            // Before the first larger bubble.
            let (empty, begins, _) = flow(seed * 7919, 0.39, &|_| 0);
            let whole = long(&empty);
            for lit in 1..=5 {
                let (of, same, _) = flow(seed * 7919, 0.39, &|_| lit);
                let by: Vec<f32> = whole.iter().zip(long(&of)).map(|(whole, is)| whole / is).collect();
                assert!(same == begins && by.len() >= 3, "{by:?}");
                assert!(by[..by.len() - 1].iter().all(|by| (12.0 * by.log2() - 2.0 * f32::from(lit)).abs() < 0.1), "{lit}: {by:?}");
            }
            // The third pulse is the first one with the higher pitch.
            let (of, ..) = flow(seed * 7919, 0.39, &|t| u8::from(t > begins[1]));
            let by: Vec<f32> = whole.iter().zip(long(&of)).map(|(whole, is)| 12.0 * (whole / is).log2()).collect();
            assert!(by[..2].iter().all(|by| by.abs() < 0.01) && (by[2] - 2.0).abs() < 0.1, "{by:?}");
        }
        for (hz, _) in EVEN {
            // Also between the points of the table.
            for hz in [hz, 1.06 * hz].into_iter().filter(|hz| *hz < 113.0) {
                let level = felt::over(&Round.wave(hz).iter().map(|x| x * even(hz)).chain([0.0; 4800]).collect::<Vec<_>>());
                assert!((level - 21.0).abs() < 0.35, "{hz} Hz: {level}");
            }
        }
        // From the script to the audio thread.
        let mut fuel = Fuel::new(3);
        for (lit, is) in [(3, 3), (9, 5), (0, 0)] {
            fifths(lit);
            fuel.turn(RING.got(), FRAME, 1.0);
            assert_eq!(fuel.lit, is);
        }
        COVERS.store(0, Relaxed);
    }

    /// It has its whole level after 0.2 s, and ends within 0.1 s. If R2 is pulled again, it begins anew.
    #[test]
    fn it_rises_quickly_and_ends_at_once() {
        let _one = one();
        for seed in 1..12 {
            let (of, _, fuel) = plays(seed * 104_729, 3.0, 1.0, |at| ((0.5..1.5).contains(&at) || at > 2.0, None));
            let level = |from: f32, to: f32| felt::over(&hand(&of, from, to, 1));
            assert!(hand(&of, 0.0, 0.5, 1).iter().chain(&hand(&of, 1.6, 2.0, 1)).all(|x| *x == 0.0));
            let [first, then, last, again, whole] = [(0.45, 0.54), (0.72, 1.45), (1.38, 1.6), (2.0, 2.05), (2.25, 3.0)].map(|(from, to)| level(from, to));
            println!("{first:.1} {then:.1} {last:.1} {again:.1} {whole:.1} dB");
            assert!((11.0..18.0).contains(&first) && then > 21.0 && last > 18.0 && (11.0..18.0).contains(&again) && whole > 21.0);
            assert!(fuel.count[0] < 40);
        }
    }

    /// The valve: one knock of 28 to 30 dB in the right hand and 6 dB less in the left one, at the time that was given. The
    /// flow ends with it; a pulse that has begun before is added to it.
    #[test]
    fn the_valve_closes_with_one_knock() {
        let _one = one();
        for (seed, after) in (1..12).zip([0, 14].into_iter().cycle()) {
            let at = 1.0;
            let valve = |t: f32| (t..t + BLOCK).contains(&at).then_some(after);
            let with = felt::over(&hand(&plays(seed * 15_485_863, 1.6, 1.0, |t| (t < at, valve(t))).0, at, 1.6, 1));
            let (of, _, fuel) = plays(seed * 15_485_863, 1.6, 1.0, |t| (false, valve(t)));
            let begins = ((at / BLOCK).floor() * BLOCK) + after as f32 / 1000.0;
            let [left, right] = [0, 1].map(|i| hand(&of, begins, 1.6, i));
            let (levels, is) = (felt::levels(&right, 3), felt::over(&right));
            let long = levels.iter().rposition(|x| *x > is - 12.0).unwrap();
            println!("{is:.1} dB for {long} ms, {with:.1} dB with the flow");
            assert!((27.9..30.4).contains(&is) && (5.5..6.5).contains(&(is - felt::over(&left))) && (27.0..33.0).contains(&with));
            assert!((25..60).contains(&long) && levels.iter().take(3).all(|x| *x < is) && levels[..12].iter().any(|x| *x > is - 6.0), "{long} ms");
            assert!(right[4800..].iter().all(|x| *x == 0.0) && fuel.count[2] == 1);
        }
    }

    /// Without the scene, after R2 has been released, without news from the script and with the option off there is nothing,
    /// and the title's sounds remain.
    #[test]
    fn only_while_the_fuel_flows() {
        let _one = one();
        let now = 1_000_000;
        assert!(runs(now - 40_000, now, 255) && runs(now, now, 60));
        assert!(!runs(0, now, 255) && !runs(now - STALE, now, 255) && !runs(now, now, crate::ride::LETS_GO) && !runs(now, now, 0));
        let sound = What::Bank(PUMP);
        COVERS.store(0, Relaxed);
        assert!(plays(3, 1.0, 1.0, |_| (false, None)).0.iter().all(|x| *x == [0.0; 2]) && !instead(sound));
        assert!(plays(3, 1.0, 0.0, |at| (true, (at == 0.0).then_some(0))).0.iter().all(|x| *x == [0.0; 2]) && !instead(sound));
        // The sounds are muted during the flow and shortly after it, but no others.
        let (_, _, mut fuel) = plays(3, 0.5, 1.0, |_| (true, None));
        assert!(instead(sound) && !instead(What::Bank(PUMP + 1)) && covers(RING.got()) && !covers(RING.got() + AFTER));
        (0..AFTER as usize / FRAME + 1).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
        assert!(!instead(sound));
        // Switched off during the flow: the pulse that has begun is completed, and the title's sounds are back at once.
        fuel.step(RING.got(), FRAME, 1.0, true, None);
        assert!(instead(sound));
        fuel.step(RING.got(), FRAME, 0.0, true, None);
        assert!(!instead(sound) && fuel.stream.is_none());
        // From the script to the audio thread; R2 is not held here.
        flows(true);
        assert!(runs(FLOWS.load(Relaxed), micros(), 255));
        flows(false);
        assert_eq!(FLOWS.load(Relaxed), 0);
        shuts(14);
        fuel.turn(RING.got(), FRAME, 1.0);
        assert_eq!((fuel.count[2], SHUTS.load(Relaxed)), (1, 0));
        COVERS.store(0, Relaxed);
    }

    #[test]
    fn the_configured_strength_applies() {
        let _one = one();
        let [half, whole, most] = [0.5, 1.0, 3.0].map(|strong| felt::over(&hand(&plays(5, 2.0, strong, |_| (true, None)).0, 0.0, 2.0, 1)));
        assert!((5.9..6.1).contains(&(whole - half)) && (9.4..9.7).contains(&(most - whole)), "{half} {whole} {most}");
        let (of, ..) = plays(5, 0.3, 3.0, |at| (false, (at == 0.0).then_some(0)));
        assert!(of.iter().flatten().all(|x| x.abs() <= 1.0) && felt::over(&hand(&of, 0.0, 0.3, 1)) > 37.0);
        COVERS.store(0, Relaxed);
    }
}
