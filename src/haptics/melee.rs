//! Strikes with a weapon in the hand, which is a melee weapon or a gun used as a club, and takedowns in which the
//! player rams an opponent into something hard. src/fists.rs detects what the weapon hits and which kind of weapon it
//! is, src/slam.rs what the opponent hits.
//!
//! The title's own haptics of such a strike are a click of 200 to 450 Hz. It accelerates the shell of the controller by
//! 1 to 2.4 m/s², a pistol's recoil (recoil.rs) by 10 m/s² (measured with the controller's accelerometer). A strike
//! therefore consists of:
//!
//! - A push towards the player (push.rs), at the resonance of the shell, where the actuators are strongest. The mass of
//!   the weapon determines its level and that of the body after it. Both hands receive it, the right one, which holds the
//!   weapon, at a higher level.
//! - Short grains for the material hit: the handle rings on stone and metal, wood adds a knock, glass splinters, and
//!   the body of a vehicle booms and springs back.
//! - The title's click, attenuated to [`BESIDE`] until the push is over. The sum of both at full level exceeds the
//!   range of the actuators, and the limiter would then reduce the push by up to 25%.
//!
//! The push begins together with the title's sound, so that both are perceived as one event. A strike that hits nothing
//! has no effect.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};

use super::RING;
use super::fists::{MET, Met};
use super::grain::{Grains, Shape::*};
use super::heard::{Begun, Reader, What};
use super::kinds::Kind;
use super::rain::RATE;
use super::push::{Push, Pushes};

/// What hits something: kinds of weapons, by the mass and the stiffness that reach the hand, and an opponent.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Arm {
    /// Knives: a short push without a body.
    Blade,
    /// A gun used as a club, and other compact objects.
    Butt,
    /// Crowbars, wrenches, golf clubs: light and stiff.
    Bar,
    /// Axes and hammers: the mass is at the far end.
    Axe,
    /// Baseball bats.
    Bat,
    /// An opponent whom the player holds.
    Opponent,
    /// The fist in a scene of the title, whose sound shows the moment of the impact ([`lands`]).
    Fist,
    /// A knuckleduster: a punch with a hard, metallic edge.
    Knuckles,
    /// A steel pipe: hollow, it rings on everything.
    Pipe,
    /// A machete: it chops into a body, cuts through it and is pulled out again.
    Machete,
}
pub(crate) const ARMS: [Arm; 10] =
    [Arm::Blade, Arm::Butt, Arm::Bar, Arm::Axe, Arm::Bat, Arm::Opponent, Arm::Fist, Arm::Knuckles, Arm::Pipe, Arm::Machete];

/// Effect of a kind of weapon on a body, at 100%. Levels are those of the right hand; 1 is the full range of the
/// actuators.
struct Has {
    /// Waveform and level of the push, and the level of the body after it ([`Push::Short`]).
    push: (Push, f32),
    body: f32,
    /// Level in the left hand as a share of that in the right one.
    left: f32,
    /// Frequency (Hz) and level at which the handle rings; for an opponent, those of the knock that replaces the
    /// ringing.
    rings: (f32, f32),
    /// The edge of the impact, a click at the peak of the push: frequency (Hz) and level; 0: none.
    edge: (f32, f32),
}
/// In the order of [`ARMS`]. On a body the shell reaches 4.3, 5.1, 5.8, 6.3, 6.5, 6.4, 4.8, 6.0, 6.5 and 6.1 m/s² towards the
/// player.
const HAS: [Has; ARMS.len()] = [
    Has { push: (Push::First, 0.70), body: 0.0, left: 0.70, rings: (235.0, 0.30), edge: NO_EDGE },
    Has { push: (Push::Open, 0.82), body: 0.40, left: 0.75, rings: (215.0, 0.26), edge: NO_EDGE },
    Has { push: (Push::Open, 0.90), body: 0.58, left: 0.80, rings: (240.0, 0.32), edge: NO_EDGE },
    Has { push: (Push::Open, 0.95), body: 0.64, left: 0.85, rings: (205.0, 0.30), edge: NO_EDGE },
    Has { push: (Push::Open, 0.95), body: 0.70, left: 0.90, rings: (190.0, 0.30), edge: NO_EDGE },
    Has { push: (Push::Open, 0.92), body: 0.62, left: 0.95, rings: (165.0, 0.30), edge: NO_EDGE },
    Has { push: (Push::Open, 0.62), body: 0.34, left: 1.15, rings: (180.0, 0.26), edge: NO_EDGE },
    Has { push: (Push::First, 0.90), body: 0.0, left: 0.70, rings: (228.0, 0.62), edge: (214.0, 0.60) },
    Has { push: (Push::First, 0.92), body: 0.0, left: 0.80, rings: (236.0, 0.90), edge: (236.0, 0.50) },
    Has { push: (Push::First, 0.94), body: 0.0, left: 0.65, rings: (252.0, 0.80), edge: (230.0, 0.62) },
];
const NO_EDGE: (f32, f32) = (0.0, 0.0);

/// What follows the push, depending on the material. Levels are relative to those in [`Has::rings`].
#[derive(Clone, Copy)]
enum Then {
    Nothing,
    /// Grains at the frequency of the handle: level of the first one, number, and level of each as a share of the
    /// previous one's.
    Rings(f32, i8, f32),
    /// One click of this frequency (Hz) and level.
    Knocks(f32, f32),
    /// Irregular clicks of this level.
    Splinters(f32),
    /// Decaying tones of a bell at the frequency of the weapon, one after the other: as for [`Then::Rings`].
    Tones(f32, i8, f32),
    /// A blade cuts through a body with this level, and is pulled out: [`CUT`] and [`OUT`].
    Cuts(f32),
    /// A blade sticks in the material and is pulled out.
    Sticks,
}

/// What follows the push of a weapon that has its own answer to a material. None: that of [`ONTO`].
fn own_way(arm: Arm, met: Met) -> Option<Then> {
    Some(match (arm, met) {
        (Arm::Knuckles, Met::Body | Met::Head) => Then::Knocks(238.0, 0.62),
        (Arm::Knuckles, Met::Wall | Met::Metal) => Then::Tones(0.85, 1, 1.0),
        (Arm::Pipe, Met::Body | Met::Head | Met::Wood) => Then::Tones(0.55, 1, 1.0),
        (Arm::Pipe, Met::Wall | Met::Metal) => Then::Tones(1.0, 3, 0.52),
        (Arm::Machete, Met::Body | Met::Head) => Then::Cuts(1.0),
        (Arm::Machete, Met::Wood) => Then::Sticks,
        (Arm::Machete, Met::Wall | Met::Metal) => Then::Tones(1.0, 2, 0.5),
        _ => return None,
    })
}
/// The cut: delay (s), frequency (Hz) and level of each grain, falling as the blade slows down.
const CUT: [(f32, f32, f32); 5] = [(0.008, 215.0, 0.50), (0.016, 196.0, 0.42), (0.025, 176.0, 0.34), (0.035, 158.0, 0.26), (0.046, 140.0, 0.18)];
/// The blade is pulled out: delay of the peak of that push after the impact (frames), its level (forwards), and frequency
/// (Hz) and level of the click at it.
const OUT: (i32, f32, f32, f32) = (6480, 0.38, 200.0, 0.24);
/// Delay of the first tone after the peak of the push (s): it is then not masked by it.
const TONE: f32 = 0.003;

/// A material as [`MET`]: its hardness, which decides if one swing hits several materials; the levels of push and body
/// relative to those for a body; and what follows.
const ONTO: [(u8, f32, f32, Then); MET.len()] = [
    (1, 1.0, 1.0, Then::Nothing),
    (4, 1.05, 1.0, Then::Knocks(210.0, 0.60)),
    (6, 1.12, 1.1, Then::Rings(1.0, 4, 0.78)),
    (5, 1.08, 1.05, Then::Rings(1.1, 6, 0.84)),
    (3, 1.03, 1.0, Then::Knocks(135.0, 1.15)),
    (2, 0.80, 0.70, Then::Splinters(0.75)),
    (0, 0.60, 0.55, Then::Nothing),
    (0, 0.60, 0.55, Then::Nothing),
];
/// Delay of the first ring and the interval between two of them, delay of the knock (s); and of the splinters: the
/// delay of the first one, the time over which they are spread (s), their number and their frequencies (Hz).
const RINGS: [f32; 2] = [0.002, 0.009];
const KNOCKS: f32 = 0.004;
/// Lead time of the edge's click to its own peak (s).
const EDGE: f32 = 0.001;
const SPLINTERS: ([f32; 2], u8, [f32; 2]) = ([0.003, 0.080], 7, [250.0, 400.0]);
/// Hollow sheet metal, regardless of its material: frequency of its boom (Hz), delay (s) and level of each grain. Then
/// the sheet springs back: range of the delay (s), frequencies of the click and of the low-frequency pulse (Hz), and
/// level of the latter. All levels are relative to that of the push.
const BOOMS: (f32, [(f32, f32); 3]) = (156.0, [(0.012, 0.42), (0.031, 0.30), (0.056, 0.20)]);
const BACK: ([f32; 2], [f32; 2], f32) = ([0.078, 0.112], [184.0, 75.0], 0.45);

/// Strength of the title's move for which the levels apply, the exponent by which they depend on it, and the limits of
/// that factor. The strength is 10 to 35 for bare fists and 50 for kicks.
const USUAL: f32 = 40.0;
const POWER: f32 = 0.25;
const LIMITS: [f32; 2] = [0.85, 1.10];
/// Random variation of the levels and of the frequencies.
const UNLIKE: [f32; 2] = [0.06, 0.04];
/// Highest gain of the grains at strengths above 100%, where push and body reach the full range of the actuators.
const GRAINS: f32 = 1.5;

/// Hits that are closer to each other belong to the same swing (frames: 180 ms).
const SWING: u64 = 8640;
/// Time from the strike to the title's sound of it (frames): the initial value of the average (65 ms), the weight of a
/// new one, and the range in which a sound counts (25 to 120 ms). Measured: 43 to 107 ms, usually 59 to 75.
const LATE: f32 = 3120.0;
const FOLLOWS: f32 = 0.3;
const RANGE: [u64; 2] = [1200, 5760];
/// How much longer than the average the push waits for that sound, if the previous strike had one (frames: 20 ms).
const LATER: u64 = 960;
/// Peak of the push after the start of that sound (frames: 8 ms). Its waveform starts [`Push::lead`] earlier, or at
/// once.
const PEAK: u64 = 384;
/// Banks of the title's sounds of strikes. Sounds of an unknown kind count as well from the second level on.
const BLOWS: [u32; 5] = [14, 436, 1483, 1627, 1631];
const UNKNOWN: f32 = 0.05;

/// Level of the title's mix during a push, how long that lasts after the peak (frames: 30 ms), and the steps per frame
/// down to it and back (2 and 25 ms).
const BESIDE: f32 = 0.4;
const LASTS: usize = 1440;
const DOWN: f32 = (1.0 - BESIDE) / 96.0;
const UP: f32 = (1.0 - BESIDE) / 1200.0;

/// A strike that hits something.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Strike {
    arm: Arm,
    met: Met,
    /// Whether it is hollow sheet metal.
    sheet: bool,
    /// Strength of the title's move; 0: unknown.
    hard: u8,
}

/// Queue to the audio thread. Each entry: 1, the kind of weapon, the material, whether it is sheet metal, the strength,
/// and from bit 17 on the position in the title's mix (`Ring::got`). 0: empty.
static WAITS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// Position of the last strike.
static LAST: AtomicU64 = AtomicU64::new(0);
/// Diagnostic builds: level of the push and of the body for the last swing, and the time from the strike to the peak of
/// the push (ms).
static GIVEN: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

/// Reports that a weapon hits something now, or that an opponent does in `after` seconds. `sheet`: whether it is hollow
/// sheet metal; `hard`: the strength of the title's move. Called on the title's thread and by the script.
pub(crate) fn strikes(arm: Arm, met: Met, sheet: bool, hard: f32, after: f32) {
    queue(arm, met, sheet, hard, RING.got().max(1) + (after.clamp(0.0, 1.0) * RATE) as u64);
}

/// Reports that the player's fist hits an object of sheet metal in a scene of the title, with the peak of the push at the
/// position `at` in the title's mix.
pub(super) fn lands(at: u64) {
    queue(Arm::Fist, Met::Metal, true, 0.0, at.max(1));
}

fn queue(arm: Arm, met: Met, sheet: bool, hard: f32, at: u64) {
    LAST.store(at, Relaxed);
    let is = 1 | (arm as u64) << 1 | (met as u64) << 5 | u64::from(sheet) << 8 | (hard.clamp(0.0, 255.0) as u64) << 9 | at << 17;
    // If the queue is full, the strike is omitted.
    let _ = WAITS.iter().any(|to| to.compare_exchange(0, is, Release, Relaxed).is_ok());
}

/// Position of the last strike in the title's mix.
pub(crate) fn last() -> u64 {
    LAST.load(Relaxed)
}

/// Diagnostic builds: the effect of the last swing, as text for the log.
pub(crate) fn given() -> String {
    let [push, body, late] = GIVEN.each_ref().map(|x| f32::from_bits(x.load(Relaxed)));
    format!("push {push:.2} and body {body:.2}, {late:.0} ms after the strike")
}

/// Takes the next strike and its position from the queue.
fn next() -> Option<(Strike, u64)> {
    let n = WAITS.iter().find_map(|w| Some(w.load(Relaxed)).filter(|n| *n != 0).map(|_| w.swap(0, Acquire)))?;
    let (arm, met) = (ARMS.get((n >> 1 & 15) as usize)?, MET.get((n >> 5 & 7) as usize)?);
    Some((Strike { arm: *arm, met: *met, sheet: n >> 8 & 1 != 0, hard: (n >> 9) as u8 }, n >> 17))
}

/// Whether a sound of the title can be that of a strike.
fn is_blow(sound: &Begun) -> bool {
    matches!(sound.what, What::Bank(bank) if BLOWS.contains(&bank)) || sound.kind == Kind::Other && sound.loud.iter().any(|loud| *loud >= UNKNOWN)
}

/// Source of the effect, used on the audio thread.
pub(super) struct Melee {
    pushes: Pushes,
    grains: Grains,
    heard: Reader,
    /// The last swing, whether its push is still to be scheduled, and where the title's sound of it starts.
    swing: Option<(Strike, u64)>,
    waits: bool,
    own: Option<u64>,
    /// Average time from a strike to that sound (frames), and whether the swing before had one.
    late: f32,
    sounds: bool,
    /// Attenuation of the title's mix: how many more frames it lasts, and the current gain.
    beside: usize,
    gain: f32,
    /// The last strike has an edge: its click and the push together exceed the range of the actuators and are cut off there
    /// ([`super::grain::bends`]), as the limiter would weaken the push instead.
    edged: bool,
    /// For the log: strikes per kind of weapon.
    came: [u32; ARMS.len()],
}

impl Melee {
    pub(super) fn new(seed: u64) -> Self {
        // Strikes from before the start of playback are discarded.
        while next().is_some() {}
        Self { pushes: Pushes::new(), grains: Grains::new(seed), heard: Reader::new(), swing: None, waits: false, own: None, late: LATE, sounds: true, beside: 0, gain: 1.0, edged: false, came: [0; ARMS.len()] }
    }

    /// Processes the strikes up to this block, which holds the title's mix from the position `from` on, and attenuates
    /// that mix during a push. `strong`: the configured strength; 1 is 100%, 0 is off.
    pub(super) fn turn(&mut self, from: u64, block: &mut [[f32; 2]], strong: f32) {
        while let Some((strike, at)) = next() {
            if !(strong > 0.0) {
                continue;
            }
            match &mut self.swing {
                // A takedown can contain a strike of the player on the opponent. What the opponent hits is a separate
                // event.
                Some((last, then)) if at.saturating_sub(*then) < SWING && (strike.arm != Arm::Opponent || last.arm == Arm::Opponent) => {
                    if self.waits && ONTO[strike.met as usize].0 > ONTO[last.met as usize].0 {
                        (last.met, last.sheet) = (strike.met, strike.sheet);
                    }
                }
                last => {
                    self.sounds = last.is_none() || self.own.is_some();
                    (*last, self.waits, self.own) = (Some((strike, at)), true, None);
                }
            }
        }
        for sound in self.heard.by_ref() {
            if let (Some((_, at)), None) = (self.swing, self.own)
                && (at + RANGE[0]..at + RANGE[1]).contains(&sound.at)
                && is_blow(&sound)
            {
                self.late += FOLLOWS * ((sound.at - at) as f32 - self.late);
                self.own = Some(sound.at);
            }
        }
        if let Some((strike, at)) = self.swing.filter(|_| self.waits) {
            // No sound of the title is expected for the impact of an opponent, so the push does not wait for one. That of a fist
            // is already known.
            let waits = self.sounds && strike.arm != Arm::Opponent;
            let peak = if strike.arm == Arm::Fist { at } else { PEAK + self.own.unwrap_or(at + self.late as u64 + if waits { LATER } else { 0 }) };
            let lead = HAS[strike.arm as usize].push.0.lead();
            let after = i32::try_from(peak.saturating_sub(from)).unwrap_or(i32::MAX);
            if after < lead.saturating_add(block.len() as i32) {
                self.waits = false;
                let after = after.max(lead);
                let [push, body] = self.begin(strike, after, strong);
                let late = (from + after as u64).saturating_sub(at) as f32 * 1000.0 / RATE;
                GIVEN.iter().zip([push, body, late]).for_each(|(to, x)| to.store(x.to_bits(), Relaxed));
            }
        }
        self.attenuate(block);
    }

    /// Schedules the effect of a strike, with the peak of its push `after` frames after the start of the block. Returns
    /// the levels of push and body.
    fn begin(&mut self, Strike { arm, met, sheet, hard }: Strike, after: i32, strong: f32) -> [f32; 2] {
        let (has, (_, push, body, then)) = (&HAS[arm as usize], ONTO[met as usize]);
        let then = match then {
            // An opponent has no handle that could ring.
            Then::Rings(..) if arm == Arm::Opponent => Then::Knocks(has.rings.0, 1.0),
            then => own_way(arm, met).unwrap_or(then),
        };
        let force = if hard == 0 { 1.0 } else { (f32::from(hard) / USUAL).powf(POWER).clamp(LIMITS[0], LIMITS[1]) };
        let by = strong * force * self.grains.unlike(UNLIKE[0]);
        let levels = [has.push.1 * push, has.body * body].map(|level| (level * by).min(1.0));
        for (push, level) in [has.push.0, Push::Short].into_iter().zip(levels).filter(|p| p.1 > 0.0) {
            self.pushes.put(push, after, [level * has.left, level]);
        }
        let (at, side) = (after as f32 / RATE, super::grain::side(has.left));
        let (hz, level) = (has.rings.0 * self.grains.unlike(UNLIKE[1]), has.rings.1 * by.min(GRAINS));
        self.edged = has.edge.1 > 0.0;
        if self.edged {
            let hz = has.edge.0 * self.grains.unlike(UNLIKE[1]);
            self.grains.click(at - EDGE, hz, (has.edge.1 * by).min(1.0), side, true);
        }
        match then {
            _ if sheet && !matches!(then, Then::Tones(..)) => {
                let (hz, level) = (BOOMS.0 * self.grains.unlike(UNLIKE[1]), levels[0]);
                for (delay, part) in BOOMS.1 {
                    self.grains.hit(at + delay, hz, Long, level * part, side);
                }
                let ([first, last], [click, low], part) = BACK;
                let back = at + first + (last - first) * self.grains.dice.roll();
                self.grains.strike(back, (click, Crisp, 0.5 * level * part), (low, Thud, level * part), KNOCKS, side);
            }
            Then::Nothing => {}
            Then::Rings(first, many, dies) => {
                for i in 0..many {
                    self.grains.hit(at + RINGS[0] + RINGS[1] * f32::from(i), hz, Long, level * first * dies.powi(i.into()), side);
                }
            }
            Then::Knocks(hz, loud) => {
                let hz = hz * self.grains.unlike(UNLIKE[1]);
                self.grains.hit(at + KNOCKS, hz, Crisp, level * loud, side);
            }
            Then::Tones(first, many, dies) => {
                for i in 0..many {
                    self.grains.hit(at + TONE + f32::from(i) * Chime.turns() / hz, hz, Chime, level * first * dies.powi(i.into()), side);
                }
            }
            Then::Cuts(..) | Then::Sticks => {
                if let Then::Cuts(loud) = then {
                    for (delay, hz, part) in CUT {
                        let hz = hz * self.grains.unlike(UNLIKE[1]);
                        self.grains.hit(at + delay, hz, Crisp, part * loud * by.min(GRAINS), side);
                    }
                }
                let (late, push, hz, click) = OUT;
                let out = (push * by).min(1.0);
                self.pushes.put(Push::Sharp, after + late, [-out * has.left, -out]);
                self.grains.click(at + late as f32 / RATE - EDGE, hz, click * by.min(GRAINS), side, false);
            }
            Then::Splinters(loud) => {
                let ([first, spread], many, [low, high]) = SPLINTERS;
                for _ in 0..many {
                    let [when, hz, part] = [0; 3].map(|_| self.grains.dice.roll());
                    // Their density decreases with time.
                    self.grains.hit(at + first + spread * when * when, low + (high - low) * hz, Crisp, level * loud * (0.5 + 0.5 * part), side);
                }
            }
        }
        self.beside = after as usize + LASTS;
        self.came[arm as usize] += 1;
        levels
    }

    /// Attenuates the title's mix to [`BESIDE`] while a push is active.
    fn attenuate(&mut self, block: &mut [[f32; 2]]) {
        if self.beside == 0 && self.gain == 1.0 {
            return;
        }
        for frame in block {
            self.gain = if self.beside > 0 { (self.gain - DOWN).max(BESIDE) } else { (self.gain + UP).min(1.0) };
            self.beside = self.beside.saturating_sub(1);
            *frame = frame.map(|x| x * self.gain);
        }
    }

    /// Adds the effect to a part of the current block, multiplied by `by` (a level of 1 is the full range of the
    /// actuators). Returns the level that it has now or soon after (for order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]], by: f32) -> f32 {
        let loud = self.pushes.loudest().max(self.grains.soon(super::order::AHEAD)) * by;
        if self.edged {
            const PART: usize = 128;
            for piece in to.chunks_mut(PART) {
                let mut own = [[0.0f32; 2]; PART];
                self.pushes.add(&mut own[..piece.len()], 1.0);
                self.grains.add(&mut own[..piece.len()], 1.0);
                piece.iter_mut().zip(own).for_each(|(to, x)| *to = [0, 1].map(|hand| to[hand] + by * super::grain::bends(x[hand])));
            }
        } else {
            self.pushes.add(to, by);
            self.grains.add(to, by);
        }
        loud
    }

    /// Text for the log about the time since the last call. None: there was no strike.
    pub(super) fn told(&mut self) -> Option<String> {
        let came = std::mem::take(&mut self.came);
        let each: Vec<String> = came.iter().zip(ARMS).filter(|(n, _)| **n > 0).map(|(n, arm)| format!("{arm:?} {n}x")).collect();
        (!each.is_empty()).then(|| format!("melee: {}; the title's sound {:.0} ms after the strike", each.join(", "), self.late * 1000.0 / RATE))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{FRAME, heard, push::tests::{played, ways}};
    use super::*;

    /// First id of the title's sources in these tests; no other test uses it.
    const ID: u16 = 3300;
    /// Frames of the title's mixer by which the output lags behind it.
    const LAG: usize = 3;
    /// Index in the output for a position given in frames of the title's mixer.
    const fn index(frame: usize) -> usize {
        (frame + LAG - 1) * FRAME
    }

    /// The title's mixer and the audio thread behind it.
    struct Pad {
        melee: Melee,
        /// Whether all that is hit is sheet metal.
        sheet: bool,
        _one: std::sync::MutexGuard<'static, ()>,
    }

    impl Pad {
        fn new() -> Self {
            let one = super::super::tests::one();
            (0..400).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
            Self { melee: Melee::new(5), sheet: false, _one: one }
        }

        /// Plays 80 frames of the title's mixer (427 ms) with these strikes and these sounds of the title, each in the
        /// frame given. The title's mix is constantly 1. Returns that mix and the effect.
        fn with(&mut self, strong: f32, hits: &[(usize, Arm, Met)], sounds: &[(usize, u32)]) -> [Vec<[f32; 2]>; 2] {
            let mut all = [Vec::new(), Vec::new()];
            for n in 0..80 {
                hits.iter().filter(|hit| hit.0 == n).for_each(|&(_, arm, met)| strikes(arm, met, self.sheet, USUAL, 0.0));
                for (id, &(_, bank)) in (ID..).zip(sounds).filter(|(_, s)| s.0 == n) {
                    heard::plays(id, What::Bank(bank), 0, [0.3; 2], RING.got(), || (Kind::Other, 300.0));
                }
                RING.push(&[0.0; FRAME], &[0.0; FRAME]);
                let (mut block, mut own) = ([[1.0; 2]; FRAME], [[0.0; 2]; FRAME]);
                self.melee.turn(RING.got() - (LAG * FRAME) as u64, &mut block, strong);
                own.chunks_mut(128).for_each(|piece| _ = self.melee.add(piece, 1.0));
                all[0].extend(block);
                all[1].extend(own);
            }
            all
        }

        /// A single strike at 100%, with the title's sound 64 ms after it.
        fn one(&mut self, arm: Arm, met: Met) -> Vec<[f32; 2]> {
            let [_, own] = self.with(1.0, &[(0, arm, met)], &[(12, 1627)]);
            own
        }
    }

    fn top(of: &[[f32; 2]], hand: usize) -> f32 {
        of.iter().fold(0.0, |top, x| top.max(x[hand].abs()))
    }

    /// First and last index with a level of more than 1% of the range.
    fn span(of: &[[f32; 2]]) -> Option<[usize; 2]> {
        let there = |x: &[f32; 2]| x[1].abs() > 0.01;
        Some([of.iter().position(there)?, of.iter().rposition(there)?])
    }

    #[test]
    fn a_strike_reaches_the_audio_thread_unchanged() {
        let _pad = Pad::new();
        for (arm, met) in ARMS.into_iter().flat_map(|arm| MET.map(|met| (arm, met))) {
            for (given, hard) in [(0.0, 0), (12.7, 12), (50.0, 50), (900.0, 255), (f32::NAN, 0)] {
                let sheet = hard % 2 == 0;
                strikes(arm, met, sheet, given, 0.0);
                assert_eq!(next(), Some((Strike { arm, met, sheet, hard }, RING.got())));
            }
        }
        assert!(ARMS.iter().enumerate().all(|(i, arm)| *arm as usize == i));
        strikes(Arm::Opponent, Met::Metal, true, 40.0, 0.020);
        assert_eq!(next().map(|n| n.1), Some(RING.got() + 960));
        (0..9).for_each(|_| strikes(Arm::Bat, Met::Wall, false, 0.0, 0.0));
        assert_eq!(std::iter::from_fn(next).count(), WAITS.len());
    }

    /// Acceleration of the shell towards the player for every weapon and material: higher for a heavier weapon, higher
    /// on hard materials than on a body, lower on soft ones. The left hand receives its share, and the effect ends
    /// within 170 ms.
    #[test]
    fn heavier_weapons_and_harder_materials_are_stronger() {
        let mut pad = Pad::new();
        let mut on_a_body = [0.0f64; ARMS.len()];
        for (arm, has) in ARMS.into_iter().zip(&HAS) {
            let moves = MET.map(|met| {
                let mean = |of: [f64; 2]| of.map(|x| x / 12.0);
                (0..12).fold([0.0; 2], |sum, _| {
                    let of = pad.one(arm, met);
                    let ([left, right], [from, to]) = ([0, 1].map(|hand| top(&of, hand)), span(&of).unwrap());
                    let sides = if has.edge.1 > 0.0 { 0.35 } else { 0.001 };
                    assert!((left / right - has.left).abs() < sides && (0.35..1.15).contains(&right), "{arm:?}, {met:?}: {left} and {right}");
                    assert!((25.0..200.0).contains(&((to - from) as f32 / 48.0)), "{arm:?}, {met:?}: {} ms", (to - from) as f32 / 48.0);
                    let is = mean(ways(&played(&of.iter().map(|x| 0.5 * (x[0] + x[1])).collect::<Vec<_>>())));
                    [sum[0] + is[0], sum[1] + is[1]]
                })
            });
            println!("{arm:?}: {}", MET.iter().zip(moves).map(|(met, [to, from])| format!("{met:?} {to:.1}/{from:.1}")).collect::<Vec<_>>().join(", "));
            let [body, head, wall, metal, wood, glass, soft, bag] = moves.map(|m| m[0]);
            assert!(head > body && wall > body && metal > body && wood > 0.98 * body && glass < 0.95 * body && soft.max(bag) < 0.8 * body, "{arm:?}: {moves:?}");
            on_a_body[arm as usize] = body;
        }
        assert!(on_a_body[..5].windows(2).all(|w| w[0] < w[1]), "{on_a_body:?}");
        assert!(on_a_body.iter().zip([4.3, 5.1, 5.8, 6.3, 6.5, 6.4, 4.8, 6.0, 6.5, 6.1]).all(|(is, meant)| (is - meant).abs() < 0.4), "{on_a_body:?} m/s²");
    }

    /// Share of the energy of the drive above 160 Hz, from the peak of the push on for this time (ms).
    fn bright(of: &[[f32; 2]], arm: Arm, from: usize, to: usize) -> f32 {
        let peak = span(of).unwrap()[0] + HAS[arm as usize].push.0.lead() as usize;
        let part: Vec<f32> = of[peak + 48 * from..(peak + 48 * to).min(of.len())].iter().map(|x| x[1]).collect();
        super::super::grain::tests::between(&part, 160, 500)
    }

    /// A steel pipe rings after the push, longest on metal, and a knuckleduster has a metallic edge; a bar and a bottle do
    /// not on a body.
    #[test]
    fn steel_rings_on_a_body_too() {
        let mut pad = Pad::new();
        let mut rings = |arm, met| bright(&pad.one(arm, met), arm, 12, 45);
        let [bar, pipe, bottle, knuckles] = [Arm::Bar, Arm::Pipe, Arm::Butt, Arm::Knuckles].map(|arm| rings(arm, Met::Body));
        let long = |of: &[[f32; 2]]| { let [from, to] = span(of).unwrap(); (to - from) as f32 / 48.0 };
        println!("on a body: bar {bar:.2}, pipe {pipe:.2}, bottle {bottle:.2}, knuckleduster {knuckles:.2}");
        assert!(bar < 0.05 && bottle < 0.05 && pipe > 0.12 && knuckles > 0.045, "{bar} {pipe} {bottle} {knuckles}");
        assert!(long(&pad.one(Arm::Pipe, Met::Metal)) > long(&pad.one(Arm::Pipe, Met::Body)) + 40.0);
    }

    /// A machete cuts for 50 ms after the push, and is pulled out of a body and of wood, but not of what it bounces off.
    #[test]
    fn a_machete_is_pulled_out_again() {
        let mut pad = Pad::new();
        for met in MET {
            let of = pad.one(Arm::Machete, met);
            let shell = played(&of.iter().map(|x| 0.5 * (x[0] + x[1])).collect::<Vec<_>>());
            let peak = span(&of).unwrap()[0] + HAS[Arm::Machete as usize].push.0.lead() as usize;
            let back = shell[peak + 48 * 120..peak + 48 * 150].iter().fold(0.0f64, |top, x| top.max(-x));
            assert_eq!(back > 1.5, matches!(met, Met::Body | Met::Head | Met::Wood), "{met:?}: {back:.1} m/s²");
        }
    }

    /// The body of a vehicle: the push, a boom that fades out, then the sheet springs back after 78 to 112 ms.
    #[test]
    fn sheet_metal_booms_and_springs_back() {
        let mut pad = Pad::new();
        for (arm, sheet) in [(Arm::Opponent, true), (Arm::Bat, true), (Arm::Opponent, false)] {
            pad.sheet = sheet;
            for _ in 0..20 {
                let of = pad.one(arm, Met::Metal);
                let [from, _] = span(&of).unwrap();
                // Highest level per 2 ms, from the peak of the push on.
                let from = from + Push::Open.lead() as usize;
                let ms: Vec<f32> = of[from..from + 48 * 170].chunks(96).map(|x| top(x, 1)).collect();
                let most = |a: usize, b: usize| ms[a / 2..b / 2].iter().fold(0.0f32, |top, x| top.max(*x));
                assert!(most(0, 10) > 0.8 && (most(76, 130) > 0.3) == sheet && most(150, 170) < 0.03, "{arm:?}, sheet {sheet}: {ms:.2?}");
            }
        }
    }

    /// The push starts between 10 ms before the title's sound and 6 ms after it, once the delay of the sound is known.
    #[test]
    fn the_push_and_the_titles_sound_are_one_event() {
        for delay in [8, 12, 14, 20] {
            let mut pad = Pad::new();
            let mut starts = [0.0; 12];
            for start in &mut starts {
                let [_, own] = pad.with(1.0, &[(0, Arm::Bar, Met::Body)], &[(delay, 436)]);
                *start = (span(&own).unwrap()[0] as f32 - index(delay) as f32) / 48.0;
            }
            println!("{:.0} ms: {starts:.1?}", delay as f32 * 256.0 / 48.0);
            assert!((-32.0..7.0).contains(&starts[0]) && starts[8..].iter().all(|start| (-10.0..7.0).contains(start)), "{delay}: {starts:?}");
        }
        // Without a sound: at the average delay, but 20 ms later if the strike before had one.
        let mut pad = Pad::new();
        let starts = [(); 3].map(|()| (span(&pad.with(1.0, &[(0, Arm::Bar, Met::Body)], &[])[1]).unwrap()[0] - index(0)) as f32 / 48.0);
        assert!([75.5, 55.5, 55.5].iter().zip(starts).all(|(meant, is)| (is - meant).abs() < 1.5), "{starts:?} ms");
    }

    /// The push for a fist peaks at the reported position, without waiting for a sound.
    #[test]
    fn a_fist_lands_on_time() {
        let mut pad = Pad::new();
        for ms in [40, 60, 90] {
            lands(RING.got() + 48 * ms);
            let [_, own] = pad.with(1.0, &[], &[]);
            let mean: Vec<f32> = own.iter().map(|x| 0.5 * (x[0] + x[1])).collect();
            let shell = played(&mean);
            let at = (0..shell.len()).max_by(|a, b| shell[*a].abs().total_cmp(&shell[*b].abs())).unwrap() as f32 / 48.0;
            let meant = index(0) as f32 / 48.0 + ms as f32;
            assert!((at - meant).abs() < 4.0 && shell.iter().fold(0.0f64, |top, x| top.max(x.abs())) > 4.0, "{at} ms instead of {meant}");
        }
    }

    /// A strike of the player on an opponent does not suppress the impact of the opponent after it, and an impact is
    /// one event.
    #[test]
    fn an_opponent_hits_something_after_the_grip() {
        let mut pad = Pad::new();
        for (hits, meant) in [
            (&[(0, Arm::Butt, Met::Head), (20, Arm::Opponent, Met::Metal)][..], [1, 1]),
            // The push for the grip has not begun yet: only the impact.
            (&[(0, Arm::Butt, Met::Head), (5, Arm::Opponent, Met::Metal)], [0, 1]),
            (&[(0, Arm::Opponent, Met::Metal), (4, Arm::Opponent, Met::Glass), (12, Arm::Butt, Met::Head)], [0, 1]),
        ] {
            let [_, own] = pad.with(1.0, hits, &[]);
            assert_eq!([Arm::Butt, Arm::Opponent].map(|arm| pad.melee.came[arm as usize]), meant, "{hits:?}");
            assert!(span(&own).is_some());
            pad.melee.came = [0; ARMS.len()];
        }
    }

    #[test]
    fn one_swing_is_one_blow_on_the_hardest_thing_that_it_hits() {
        let mut pad = Pad::new();
        for (hits, meant, many) in [
            (&[(0, Met::Body), (0, Met::Wall), (0, Met::Soft)][..], Met::Wall, 1),
            (&[(0, Met::Soft), (2, Met::Head), (3, Met::Wood)], Met::Head, 1),
            // The push has begun by then.
            (&[(0, Met::Body), (25, Met::Wall)], Met::Body, 1),
            (&[(0, Met::Body), (36, Met::Wall)], Met::Wall, 2),
        ] {
            let hits: Vec<_> = hits.iter().map(|&(n, met)| (n, Arm::Bat, met)).collect();
            pad.with(1.0, &hits, &[(12, 14)]);
            assert_eq!((pad.melee.swing.unwrap().0.met, pad.melee.came[Arm::Bat as usize]), (meant, many), "{hits:?}");
            pad.melee.came = [0; ARMS.len()];
        }
    }

    /// The title's mix is attenuated during the push, without a step, and unchanged before and after it.
    #[test]
    fn the_titles_mix_gives_way_to_the_push() {
        let mut pad = Pad::new();
        let [title, own] = pad.with(1.0, &[(0, Arm::Butt, Met::Body)], &[(12, 436)]);
        let [from, _] = span(&own).unwrap();
        assert!(title[..from - FRAME].iter().chain(&title[from + 48 * 80..]).all(|x| *x == [1.0; 2]));
        assert!(title[from + 48 * 5..from + 48 * 45].iter().all(|x| *x == [BESIDE; 2]));
        assert!(title.windows(2).all(|w| (w[1][0] - w[0][0]).abs() < 0.007 && w[0][0] == w[0][1]));
        // Off: no effect, and the mix stays as it is.
        let [title, own] = pad.with(0.0, &[(0, Arm::Butt, Met::Body)], &[(12, 436)]);
        assert!(title.iter().all(|x| *x == [1.0; 2]) && own.iter().all(|x| *x == [0.0; 2]));
        assert_eq!(pad.melee.told().as_deref(), Some("melee: Butt 1x; the title's sound 65 ms after the strike"));
        assert_eq!(pad.melee.told(), None);
    }

    /// Above 100% the levels rise up to the range of the actuators, below in proportion.
    #[test]
    fn the_configured_strength_applies() {
        let mut pad = Pad::new();
        let mut felt = |strong: f32| (0..8).map(|_| top(&pad.with(strong, &[(0, Arm::Blade, Met::Body)], &[(12, 436)])[1], 1)).sum::<f32>() / 8.0;
        let [half, whole, more, most] = [0.5, 1.0, 1.4, 3.0].map(&mut felt);
        assert!((half / whole - 0.5).abs() < 0.04 && (more / whole - 1.4).abs() < 0.1 && (most - 1.0).abs() < 0.001, "{half} {whole} {more} {most}");
    }
}
