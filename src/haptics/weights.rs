//! Weights in the gym: one short impact when a weight comes down or is put away, and nothing else.
//!
//! During an exercise the title plays three kinds of haptic sounds (levels in dB above the perception threshold, see
//! felt.rs):
//!
//! - a hiss that alternates between both actuators while a weight moves (14 to 25 dB),
//! - a tremor under strain, 20 pulses of 70 Hz per second (24 to 27 dB),
//! - the contacts of the weights (27 to 40 dB).
//!
//! With this option all of them are muted (level.rs), and each contact is synthesized instead:
//!
//! - a bar with plates: a dull impact followed by metallic ticks,
//! - the stack of a machine: a clack,
//! - a kettlebell on a rubber floor: a single soft impact,
//! - a bar that leaves the rack: a double tick.
//!
//! Two sources report a contact: src/gym.rs, when the tracked hand or foot stops at the end of its descent, up to 65 ms
//! before the title's sound begins; and the title's contact sounds on the controller, which also cover what the hand
//! does not show, for example the bar being racked at the end of a set. The first report triggers the impact, the other
//! one belongs to the same contact. The strength is derived from the descent speed, the load and the gain at which the
//! title plays its sound.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};

use super::grain::{Grains, Shape::*};
use super::heard::{Reader, What};
use super::kinds::Kind::{self, *};
use super::rain::mix;
use super::{LOUDER, RING};

/// Equipment in use.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Gear {
    /// A bar with plates, or dumbbells.
    Bar,
    /// A machine that is worked with the feet.
    Stack,
    Kettlebell,
}
const GEAR: [Gear; 3] = [Gear::Bar, Gear::Stack, Gear::Kettlebell];

/// Phase of a set. It determines the meaning of a contact sound.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Phase {
    /// The first repetition has not begun.
    Ready,
    /// First lift of the set.
    First,
    /// A later lift, or the weight is held.
    Lift,
    /// The triggers are released: the weight descends, rests or is put away.
    Released,
}
const PHASES: [Phase; 4] = [Phase::Ready, Phase::First, Phase::Lift, Phase::Released];

/// Highest value of [`State::load`].
pub(crate) const HEAVIEST: u8 = 12;

/// State of the exercise.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct State {
    pub gear: Gear,
    pub phase: Phase,
    /// Load relative to the character's strength, 0 to [`HEAVIEST`].
    pub load: u8,
    /// Highest speed of the descent in progress (1/20 m/s), 0: none.
    pub speed: u8,
}

/// [`State`] as a number (0: no exercise with weights), and the mixer frame until which it is valid.
static STATE: AtomicU32 = AtomicU32::new(0);
static UNTIL: AtomicU64 = AtomicU64::new(0);
/// Validity of one report of the state (frames): the sending thread renews it about every 5 ms.
const VALID: u64 = 24_000;

impl State {
    fn number(self) -> u32 {
        1 | (self.gear as u32) << 1 | (self.phase as u32) << 3 | u32::from(self.load.min(HEAVIEST)) << 5 | u32::from(self.speed) << 9
    }

    fn of(number: u32) -> Option<Self> {
        let at = |shift: u32| (number >> shift & 3) as usize;
        (number & 1 != 0).then(|| Self { gear: *GEAR.get(at(1)).unwrap_or(&Gear::Bar), phase: PHASES[at(3)], load: (number >> 5 & 15) as u8, speed: (number >> 9) as u8 })
    }

    /// The current state; None: no exercise with weights, or the option is off.
    fn now() -> Option<Self> {
        if RING.got() < UNTIL.load(Relaxed) { Self::of(STATE.load(Relaxed)) } else { None }
    }
}

/// From src/gym.rs, on the sending thread: the state of the exercise.
pub(crate) fn state(is: Option<State>) {
    let is = is.filter(|_| crate::settings::haptics_gym() > 0.0 && super::is_new());
    STATE.store(is.map_or(0, State::number), Relaxed);
    UNTIL.store(if is.is_some() { RING.got() + VALID } else { 0 }, Relaxed);
}

/// A weight that has come down, detected from the movement of the hand or foot.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Landing {
    /// Highest speed of the descent (m/s).
    pub speed: f32,
    /// It lies on the floor, not on the body or in a rack.
    pub floor: bool,
    /// The bar is put down after the set.
    pub away: bool,
}

/// Landings on their way to the sound thread: speed (cm/s) in bits 0 to 9, the floor in bit 10, bit 11 always set, after
/// the set in bit 12, and the mixer frame from bit 16 on; 0: free.
static LANDINGS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// From src/gym.rs, on the script thread: a weight has just come down.
pub(crate) fn lands(landing: Landing) {
    let speed = (landing.speed.clamp(0.0, 10.0) * 100.0) as u64;
    let is = speed | u64::from(landing.floor) << 10 | 1 << 11 | u64::from(landing.away) << 12 | RING.got() << 16;
    let _ = LANDINGS.iter().any(|to| to.compare_exchange(0, is, Release, Relaxed).is_ok());
}

fn landing() -> Option<(Landing, u64)> {
    let is = LANDINGS.iter().find_map(|w| (w.load(Relaxed) != 0).then(|| w.swap(0, Acquire)))?;
    Some((Landing { speed: (is & 0x3FF) as f32 / 100.0, floor: is >> 10 & 1 != 0, away: is >> 12 & 1 != 0 }, is >> 16))
}

/// Sound banks of the title: plates that rattle on the bar, and hands that grip it. Their meaning is derived from when
/// they sound during an exercise. The other banks that the controller plays then are contacts of the weight (1541
/// landing, 1537 racked, 1545 iron on iron, 1570 heavy); the same applies to the designed impact 328D33CF.
const PLATES: u16 = 1540;
const GRIP: u16 = 639;
const IMPACT: u32 = 0x328D_33CF;

/// A contact sound of the title.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Contact {
    /// Sound bank (0: the impact, which has none), and the wave in it.
    bank: u16,
    wave: u16,
    /// Gain of the voice, left and right.
    gains: [f32; 2],
}

/// Contact sounds on their way to the sound thread: bank and wave in bits 0 to 31 of the first number, the gains (in
/// 1/4096) above; the second one is the mixer frame, 0: free.
static CONTACTS: [[AtomicU64; 2]; 8] = [const { [const { AtomicU64::new(0) }; 2] }; 8];

/// From kinds.rs, on the mixer's thread: a haptic sound of the title begins, at this gain left and right.
pub(super) fn begins(what: What, wave: u32, kind: Kind, gains: [f32; 2]) {
    if RING.got() >= UNTIL.load(Relaxed) {
        return;
    }
    let bank = match what {
        What::Bank(bank) if matches!(kind, Other | Falls | Crashes) => u16::try_from(bank).unwrap_or(0),
        What::Piece(IMPACT) => 0,
        _ => return,
    };
    let [left, right] = gains.map(|g| (g.clamp(0.0, 15.9) * 4096.0) as u64);
    let is = u64::from(bank) | (u64::from(wave) & 0xFFFF) << 16 | left << 32 | right << 48;
    for [to, at] in &CONTACTS {
        if at.load(Acquire) == 0 {
            to.store(is, Relaxed);
            // Never 0: the first frame counts as the second.
            at.store(RING.got().max(1), Release);
            return;
        }
    }
}

fn contact() -> Option<(Contact, u64)> {
    let [from, at] = CONTACTS.iter().find(|c| c[1].load(Acquire) != 0)?;
    let is = from.load(Relaxed);
    let gain = |shift: u32| (is >> shift & 0xFFFF) as f32 / 4096.0;
    Some((Contact { bank: is as u16, wave: (is >> 16) as u16, gains: [gain(32), gain(48)] }, at.swap(0, AcqRel)))
}

/// Meaning of a contact sound of the title.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Meaning {
    Down,
    LiftOff,
    Nothing,
}

/// Whether a haptic sound of the title is muted when it begins: everything that belongs to the exercise. The clicks of
/// the interface (kind `Phone`) and events unrelated to the exercise remain.
pub(super) fn muted(kind: Kind) -> bool {
    matches!(kind, Fights | Falls | Jumps | Handling | Crashes | Menus | Other) && RING.got() < UNTIL.load(Relaxed)
}

/// Reports within this time belong to the same contact (frames). A report that is stronger by at least [`STRONGER`],
/// and no earlier than [`APART`], is a second contact, for example a bar that touches the rack before it drops into it.
const SAME: u64 = 12_000;
const APART: u64 = 3600;
const STRONGER: f32 = 0.25;
/// Impacts that follow within this time alternate between the sides: the two ends of a bar (frames).
const SEQUENCE: u64 = 62_400;

/// Delay of an impact that the hand reports (s): the title's sound of it follows by up to 65 ms.
const STOPPED: f32 = 0.030;

/// Descent speeds (m/s) of the weakest and the strongest impact: a bar lowered slowly reaches 1.1 to 1.5 m/s, a dropped
/// one 3.6 m/s.
const SPEEDS: [f32; 2] = [0.3, 3.6];
/// Gain of the title's strongest contact, and the lowest gain of a contact of the weight: below it are small movements
/// of the plates and hands. During a lift only strong contacts count, for example when the lift fails.
const FULL: f32 = 0.50;
const FAINT: f32 = 0.025;
const FAILS: f32 = 0.25;
/// Bank of the sound of a bar that is put down at the end of a set, its lowest gain, and the lowest strength of the
/// impact (0 to 1).
const PUT_AWAY: u16 = 1570;
const CLEAR: f32 = 0.12;
const PUT_AWAY_IS: f32 = 0.80;

/// Amplitude (1: full scale) of the weakest and the strongest impact at 100%, and its range over the load. The weakest
/// one is about 32 dB above the perception threshold, because a weaker single event is easily missed during the game.
const AMPLITUDE: [f32; 2] = [0.220, 0.67];
const LOADS: [f32; 2] = [0.82, 1.18];
/// Frequencies (Hz) of the first contact and of the mass behind it, for the weakest and the strongest impact, and the
/// delay of the mass (s).
const EDGE: [f32; 2] = [150.0, 132.0];
const MASS: [f32; 2] = [74.0, 61.0];
const DELAY: f32 = 0.004;
/// Ticks of the plates: time after the impact (s), frequency (Hz), amplitude, side; and their level with the weakest
/// and the strongest impact. They remain perceptible with weak impacts.
const TICKS: [(f32, f32, f32, f32); 3] = [(0.021, 238.0, 0.42, -0.35), (0.043, 204.0, 0.32, 0.35), (0.072, 252.0, 0.24, -0.30)];
const TICKING: [f32; 2] = [0.38, 0.88];
/// Above this strength an impact on the floor that only the hand reports is followed by a rebound: earliest and latest
/// time (s), and relative strength.
const REBOUNDS: f32 = 0.55;
const REBOUND: ([f32; 2], f32) = ([0.150, 0.205], 0.40);
/// Stack of a machine: contact, mass and second contact (Hz, amplitude relative to the impact), and the time of the
/// second one (s).
const CLACK: ([(f32, f32); 3], f32) = ([(198.0, 1.15), (92.0, 0.80), (232.0, 0.70)], 0.021);
/// Kettlebell on the floor: strength when put down, frequencies of mass and edge (Hz), amplitude of the edge relative
/// to the mass.
const PUT_DOWN: f32 = 0.42;
const RUBBER: ([f32; 2], f32) = ([62.0, 108.0], 0.30);
/// A bar that leaves the rack: two ticks (Hz, amplitude), and the time between them (s). A kettlebell that leaves the
/// floor: one soft impact of two pulses. Both last 28 to 30 ms in all.
const UNRACKED: ([(f32, f32); 2], f32) = ([(236.0, 0.385), (212.0, 0.455)], 0.022);
const PICKED_UP: ([(f32, f32); 2], f32) = ([(112.0, 0.168), (74.0, 0.190)], 0.008);

/// Strength (0 to 1) by the descent speed, and by the gain of the title's sound.
fn by_speed(speed: f32) -> f32 {
    ((speed - SPEEDS[0]) / (SPEEDS[1] - SPEEDS[0])).clamp(0.0, 1.0).powf(0.85)
}

fn by_gain(gain: f32) -> f32 {
    (gain / FULL).clamp(0.0, 1.0).sqrt()
}

/// A weight that is down.
#[derive(Clone, Copy)]
struct Impact {
    /// Mixer frame of the report, and the delay of the impact (s).
    at: u64,
    after: f32,
    /// Strength, 0 to 1.
    hard: f32,
    /// It lies on the floor and may rebound.
    floor: bool,
    /// Side, -1 (left) to 1 (right), as far as it is known.
    lean: f32,
}

/// Lean from which on a contact belongs to one hand, and the highest one used: the other hand then still has half the
/// level (6 dB less), as an impact in one hand only is easily missed.
const ONE_HAND: [f32; 2] = [0.4, 0.6];

/// Impacts of the weights, on the sound thread.
pub(super) struct Weights {
    grains: Grains,
    /// Mixer frame and strength of the last impact, and the side of the next one in a sequence.
    last: (u64, f32),
    side: f32,
    /// The weight has left the rack or the floor in this set; and it has come down since the triggers were released.
    lifted: bool,
    rests: bool,
    /// Counted for the log file: impacts and lift-offs, the strongest impact, and the lines written so far.
    count: [u32; 2],
    strongest: f32,
    lines: u32,
    /// Only used in diagnostic builds: the title's haptic sounds during an exercise.
    heard: Reader,
}

impl Weights {
    pub(super) fn new(seed: u64) -> Self {
        // Reports from before the start are outdated.
        while landing().is_some() || contact().is_some() {}
        Self { grains: Grains::new(seed), last: (0, 0.0), side: 1.0, lifted: false, rests: false, count: [0; 2], strongest: 0.0, lines: 0, heard: Reader::new() }
    }

    /// Before each block: new reports. `share`: configured strength; None: not with this feel.
    pub(super) fn hears(&mut self, share: Option<f32>) {
        let state = State::now();
        if state.is_none_or(|s| s.phase == Phase::Ready) {
            self.lifted = false;
        }
        self.rests &= state.is_some_and(|s| s.phase == Phase::Released);
        while let Some((landing, at)) = landing() {
            if let (Some(state), Some(share)) = (state, share.filter(|s| *s > 0.0)) {
                // Once the title has reported the weight, for example as racked, only the empty hands come down.
                let empty = std::mem::replace(&mut self.rests, true) && !landing.away;
                self.log(|| format!("{:?} down at {:.2} m/s, load {}{}{}", state.gear, landing.speed, state.load, if landing.floor { ", floor" } else { "" }, if empty { ", empty hands" } else { "" }));
                if !empty {
                    let hard = if state.gear == Gear::Kettlebell { PUT_DOWN } else if landing.away { by_speed(landing.speed).max(PUT_AWAY_IS) } else { by_speed(landing.speed) };
                    self.impact(state, Impact { at, after: STOPPED, hard, floor: landing.floor, lean: 0.0 }, share);
                }
            }
        }
        while let Some((contact, at)) = contact() {
            if let (Some(state), Some(share)) = (state, share.filter(|s| *s > 0.0)) {
                self.sounds(state, contact, at, share);
            }
        }
        if super::measure::ON {
            for sound in self.heard.by_ref().filter(|_| state.is_some()) {
                self.lines += 1;
                if self.lines < 400 {
                    let [left, right] = sound.loud;
                    tracing::info!("TEST weights: {:?} no {} {:?}, {left:.4} {right:.4} at first, at {:.0} Hz, {:?}", sound.what, sound.wave, sound.kind, sound.hz, state.map(|s| s.phase));
                }
            }
        }
    }

    fn log(&self, line: impl FnOnce() -> String) {
        if super::measure::ON && self.lines < 400 {
            tracing::info!("weights: {}", line());
        }
    }

    /// A contact sound of the title.
    fn sounds(&mut self, state: State, contact: Contact, at: u64, share: f32) {
        let gain = contact.gains[0].max(contact.gains[1]);
        let meaning = match state.phase {
            _ if contact.bank == GRIP => Meaning::Nothing,
            Phase::Ready | Phase::First | Phase::Lift if gain >= FAILS => Meaning::Down,
            Phase::First if !self.lifted && (contact.bank == PLATES || gain >= FAINT) => Meaning::LiftOff,
            Phase::Released if gain >= FAINT && contact.bank != PLATES => Meaning::Down,
            _ => Meaning::Nothing,
        };
        self.log(|| format!("bank {} no {}, gain {:.3} {:.3}, {:?}: {meaning:?}", contact.bank, contact.wave, contact.gains[0], contact.gains[1], state.phase));
        match meaning {
            Meaning::Down => {
                self.rests = state.phase == Phase::Released;
                // The sound may begin before the hand has stopped.
                let hard = match state.gear {
                    Gear::Kettlebell => PUT_DOWN.max(0.8 * by_gain(gain)),
                    // A light bar that is put down has a faint sound of the kind that belongs to falling objects.
                    Gear::Bar if state.phase == Phase::Released && contact.bank == PUT_AWAY && gain >= CLEAR => by_gain(gain).max(PUT_AWAY_IS),
                    _ => by_gain(gain).max(by_speed(f32::from(state.speed) / 20.0)),
                };
                let lean = (contact.gains[1] - contact.gains[0]) / gain;
                // For a rebound the title plays another sound.
                self.impact(state, Impact { at, after: 0.0, hard, floor: false, lean }, share);
            }
            Meaning::LiftOff => self.lift_off(state, share),
            Meaning::Nothing => {}
        }
    }

    /// The bar leaves the rack, or the kettlebell the floor.
    fn lift_off(&mut self, state: State, share: f32) {
        self.lifted = true;
        self.count[1] += 1;
        let g = &mut self.grains;
        if state.gear == Gear::Kettlebell {
            let (([edge, mass], apart), pitch) = (PICKED_UP, g.unlike(0.06));
            g.strike(0.0, (edge.0 * pitch, Round, edge.1 * share), (mass.0 * pitch, Round, mass.1 * share), apart, 0.0);
            return;
        }
        let ([first, second], apart) = UNRACKED;
        let [hz, time] = [0.05, 0.15].map(|by| g.unlike(by));
        g.hit(0.0, first.0 * hz, Crisp, first.1 * share, -0.35);
        g.hit(apart * time, second.0 * hz, Crisp, second.1 * share, 0.35);
    }

    /// A weight is down.
    fn impact(&mut self, state: State, Impact { at, after, hard, floor, lean }: Impact, share: f32) {
        let since = at.saturating_sub(self.last.0);
        if self.last.0 != 0 && since < SAME && (since < APART || hard < self.last.1 + STRONGER) {
            return;
        }
        let follows = self.last.0 != 0 && since < SEQUENCE;
        self.last = (at.max(1), hard);
        self.count[0] += 1;
        self.strongest = self.strongest.max(hard);
        self.side = -self.side;
        let side = if lean.abs() > ONE_HAND[0] { lean.clamp(-ONE_HAND[1], ONE_HAND[1]) } else if follows { 0.45 * self.side } else { 0.0 };
        let by = mix(LOADS, f32::from(state.load) / f32::from(HEAVIEST)) * self.grains.unlike(0.06) * share;
        let loud = mix(AMPLITUDE, hard) * by;
        match state.gear {
            Gear::Bar => {
                self.bar(after, hard, by, side);
                if floor && hard > REBOUNDS && !follows {
                    let ([least, most], part) = REBOUND;
                    let later = mix([least, most], self.grains.dice.roll());
                    self.bar(after + later, part * hard, by, -0.3 * self.side);
                }
            }
            Gear::Stack => {
                let ([first, mass, second], apart) = CLACK;
                let g = &mut self.grains;
                let [hz, time] = [0.05, 0.15].map(|by| g.unlike(by));
                g.strike(after, (first.0 * hz, Crisp, (first.1 * loud).min(0.9)), (mass.0 * hz, Round, mass.1 * loud), 0.003, side);
                g.hit(after + apart * time, second.0 * hz, Crisp, (second.1 * loud).min(0.8), side);
            }
            Gear::Kettlebell => {
                let ([mass, edge], part) = RUBBER;
                let g = &mut self.grains;
                let hz = g.unlike(0.05);
                g.strike(after, (edge * hz, Round, part * loud), (mass * hz, Thud, loud), DELAY, side);
            }
        }
    }

    /// A bar with its plates, `after` this many seconds: the impact, then the ticks, `by` times as strong as usual.
    fn bar(&mut self, after: f32, hard: f32, by: f32, side: f32) {
        let g = &mut self.grains;
        let [edge, mass, ticks] = [0.07, 0.06, 0.05].map(|by| g.unlike(by));
        let (loud, shape) = (mix(AMPLITUDE, hard) * by, if hard > 0.8 { Thud } else { Round });
        g.strike(after, (mix(EDGE, hard) * edge, Round, (0.72 * loud).min(0.92)), (mix(MASS, hard) * mass, shape, loud), DELAY, side);
        let many = if hard > 0.35 { TICKS.len() } else { TICKS.len() - 1 };
        for (time, hz, part, aside) in &TICKS[..many] {
            let time = time * g.unlike(0.15);
            g.hit(after + time, hz * ticks, Crisp, (part * mix(TICKING, hard) * by).min(0.7), (aside + side).clamp(-ONE_HAND[1], ONE_HAND[1]));
        }
    }

    /// Adds the impacts to `block`; returns how strong they are going to be soon (order.rs).
    pub(super) fn add(&mut self, block: &mut [[f32; 2]]) -> f32 {
        self.grains.blend(block);
        self.grains.soon(super::order::AHEAD) / LOUDER
    }

    /// Line for the log file: impacts and lift-offs since the last call; None: none.
    pub(super) fn told(&mut self) -> Option<String> {
        let ([impacts, lifts], strongest) = (std::mem::take(&mut self.count), std::mem::take(&mut self.strongest));
        (impacts + lifts > 0).then(|| format!("weights: {impacts} down (strongest {strongest:.2} of 1), {lifts} taken up"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt;
    use super::*;

    /// Frames that the title's mixer produces at once.
    const BLOCK: usize = 256;

    /// The title's mixer and the sound thread behind it, reserved for one test.
    struct Pad {
        weights: Weights,
        _one: std::sync::MutexGuard<'static, ()>,
    }

    impl Drop for Pad {
        fn drop(&mut self) {
            state(None);
            crate::settings::to_default(crate::settings::HAPTICS_FEEL);
        }
    }

    impl Pad {
        /// With the feel "clear", the only one that has these impacts.
        fn new() -> Self {
            let one = super::super::tests::one();
            crate::settings::read_for_tests("haptics_feel = clear\r\n");
            (0..400).for_each(|_| RING.push(&[0.0; BLOCK], &[0.0; BLOCK]));
            state(None);
            Self { weights: Weights::new(5), _one: one }
        }

        /// Runs this many blocks and returns the output, 1 being full scale of the actuators; `each` is called before
        /// each of them.
        fn goes(&mut self, blocks: usize, share: Option<f32>, mut each: impl FnMut(usize)) -> Vec<[f32; 2]> {
            let mut all = Vec::new();
            for n in 0..blocks {
                each(n);
                RING.push(&[0.0; BLOCK], &[0.0; BLOCK]);
                self.weights.hears(share);
                let mut block = [[0.0; 2]; BLOCK];
                block.chunks_mut(128).for_each(|piece| _ = self.weights.add(piece));
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
            }
            all
        }

        /// A single report, preceded by more than a second of silence.
        fn one(&mut self, is: State, report: impl Fn()) -> Vec<[f32; 2]> {
            self.goes(300, Some(1.0), |_| state(Some(State { phase: Phase::Ready, ..is })));
            self.goes(120, Some(1.0), |n| {
                state(Some(is));
                if n == 0 {
                    report();
                }
            })
        }

        /// Average strength over ten of them (dB above the threshold, stronger hand).
        fn strong(&mut self, is: State, report: impl Fn()) -> f32 {
            (0..10).map(|_| felt::best(&self.one(is, &report))).sum::<f32>() / 10.0
        }
    }

    const BAR: State = State { gear: Gear::Bar, phase: Phase::Released, load: 6, speed: 0 };
    const HISS: What = What::Piece(0x13BB_2756);

    fn sound(bank: u32, gain: f32) {
        sound_at(bank, [gain; 2]);
    }

    fn sound_at(bank: u32, gains: [f32; 2]) {
        begins(What::Bank(bank), 3, if bank == 1570 { Falls } else { Other }, gains);
    }

    fn down(speed: f32, floor: bool) {
        lands(Landing { speed, floor, away: false });
    }

    fn peak(of: &[[f32; 2]]) -> f32 {
        of.as_flattened().iter().fold(0.0, |top, x| top.max(x.abs()))
    }

    /// Start times (s) of the impacts in `of`: sound after at least 100 ms of silence.
    fn starts(of: &[[f32; 2]]) -> Vec<f32> {
        let (mut all, mut last) = (vec![], None::<usize>);
        for (i, _) in of.iter().enumerate().filter(|(_, x)| x[0].abs().max(x[1].abs()) > 0.004) {
            if last.is_none_or(|l| i - l > 4800) {
                all.push(i as f32 / 48_000.0);
            }
            last = Some(i);
        }
        all
    }

    #[test]
    fn the_state_and_the_reports_are_transferred_unchanged() {
        let mut pad = Pad::new();
        for gear in GEAR {
            for phase in PHASES {
                for load in [0, 5, HEAVIEST] {
                    let is = State { gear, phase, load, speed: 17 * load };
                    state(Some(is));
                    assert_eq!(State::now(), Some(is));
                }
            }
        }
        down(3.63, true);
        down(0.41, false);
        let mut all: Vec<_> = std::iter::from_fn(landing).map(|l| l.0).collect();
        all.sort_by(|a, b| a.speed.total_cmp(&b.speed));
        assert_eq!(all, [Landing { speed: 0.41, floor: false, away: false }, Landing { speed: 3.63, floor: true, away: false }]);
        begins(What::Bank(1541), 16, Other, [0.5, 0.25]);
        assert_eq!(contact().map(|c| c.0), Some(Contact { bank: 1541, wave: 16, gains: [0.5, 0.25] }));
        // Not a contact, and more reports than there is room for.
        begins(HISS, 0, Menus, [0.5; 2]);
        begins(What::Bank(13), 0, Fights, [0.5; 2]);
        assert_eq!(contact(), None);
        (0..20).for_each(|_| { sound(1541, 0.1); down(1.0, false); });
        assert_eq!((std::iter::from_fn(contact).count(), std::iter::from_fn(landing).count()), (CONTACTS.len(), LANDINGS.len()));
        // Another feel has the title's own sounds.
        crate::settings::read_for_tests("haptics_feel = smooth\r\n");
        state(Some(BAR));
        assert!(State::now().is_none() && !muted(Other));
        crate::settings::read_for_tests("haptics_feel = clear\r\n");
        state(Some(BAR));
        // The state expires without a new report.
        pad.goes(100, None, |_| ());
        assert_eq!(State::now(), None);
        sound(1541, 0.5);
        assert!(contact().is_none() && !muted(Other));
    }

    /// Everything that belongs to the exercise is muted, but not the interface and unrelated events; without weights
    /// nothing is.
    #[test]
    fn the_titles_sounds_of_the_exercise_are_muted() {
        let _pad = Pad::new();
        let all = [Steps, Fights, Shots, Handling, Explosions, Engines, Road, Crashes, Doors, Water, Weather, Parachute, Phone, Other, Falls, Jumps, Menus];
        assert!(!all.into_iter().any(muted));
        state(Some(BAR));
        assert_eq!(all.into_iter().filter(|k| muted(*k)).collect::<Vec<_>>(), [Fights, Handling, Crashes, Other, Falls, Jumps, Menus]);
        state(None);
        assert!(!all.into_iter().any(muted));
    }

    /// Strength in dB above the threshold (felt.rs). For comparison: magazine 31, boot lid 35, car door from outside
    /// 37.
    #[test]
    fn each_impact_has_its_strength() {
        let mut pad = Pad::new();
        let with = |gear, phase| State { gear, phase, load: 6, speed: 0 };
        let mut far = vec![];
        for (name, is, expected) in [
            ("dropped, 3.6 m/s", pad.strong(BAR, || down(3.63, false)), 42.0),
            ("2.4 m/s", pad.strong(BAR, || down(2.4, false)), 39.5),
            ("lowered, 1.3 m/s", pad.strong(BAR, || down(1.3, false)), 36.5),
            ("lowered slowly, 0.4 m/s", pad.strong(BAR, || down(0.4, false)), 32.5),
            ("racked", pad.strong(BAR, || sound(1537, 0.36)), 41.3),
            ("light contact", pad.strong(BAR, || sound(1545, 0.09)), 37.0),
            ("dropped, lightest load", pad.strong(State { load: 0, ..BAR }, || down(3.63, false)), 40.5),
            ("dropped, heaviest load", pad.strong(State { load: HEAVIEST, ..BAR }, || down(3.63, false)), 44.0),
            ("stack, 1.3 m/s", pad.strong(with(Gear::Stack, Phase::Released), || down(1.3, false)), 35.0),
            ("kettlebell put down", pad.strong(with(Gear::Kettlebell, Phase::Released), || down(0.5, true)), 38.0),
            ("bar leaves the rack", pad.strong(with(Gear::Bar, Phase::First), || sound(1540, 0.01)), 32.5),
            ("kettlebell leaves the floor", pad.strong(with(Gear::Kettlebell, Phase::First), || sound(1541, 0.09)), 32.5),
        ] {
            println!("{name}: {is:.1} dB");
            if (is - expected).abs() > 1.0 {
                far.push(format!("{name}: {is:.1}, not {expected}"));
            }
        }
        assert!(far.is_empty(), "{}", far.join("; "));
    }

    /// What is reported during a set: the phase, a sound of the title (bank, gain), or a weight that has come down
    /// (m/s). The courses below are measured (s; relative to the first press).
    #[derive(Clone, Copy)]
    enum Report {
        Is(Phase),
        Sound(u32, f32),
        Down(f32),
    }
    use Report::*;

    fn set(gear: Gear, reports: &[(f32, Report)], seconds: f32) -> Vec<[f32; 2]> {
        let mut pad = Pad::new();
        let (mut is, mut next) = (State { gear, phase: Phase::Ready, load: 6, speed: 0 }, 0);
        pad.goes((seconds * 187.5) as usize, Some(1.0), |n| {
            state(Some(is));
            while let Some((_, report)) = reports.get(next).filter(|r| r.0 <= n as f32 / 187.5) {
                match report {
                    Is(phase) => is.phase = *phase,
                    Sound(bank, gain) => sound(*bank, *gain),
                    Down(speed) => down(*speed, false),
                }
                state(Some(is));
                next += 1;
            }
        })
    }

    /// Bench press with three repetitions: a double tick when the bar leaves the rack, one impact for each repetition
    /// regardless of the number of the title's sounds, and the impacts of racking the bar. Nothing in between.
    #[test]
    fn a_measured_set_has_one_impact_for_each_contact() {
        let of = set(Gear::Bar, &[
            // The hands grip the bar.
            (0.86, Sound(639, 0.046)), (1.22, Sound(639, 0.027)),
            (2.70, Is(Phase::First)), (3.07, Sound(1540, 0.008)), (3.09, Sound(1540, 0.010)),
            (5.37, Is(Phase::Released)), (5.86, Down(3.63)), (5.963, Sound(1541, 0.39)), (5.965, Sound(1540, 0.04)), (5.973, Sound(1570, 0.054)),
            (6.70, Is(Phase::Lift)), (7.05, Sound(1540, 0.03)),
            (9.74, Is(Phase::Released)), (10.22, Down(3.69)), (10.313, Sound(1541, 0.55)),
            (10.79, Is(Phase::Lift)), (11.13, Sound(1540, 0.03)),
            // The last repetition: no fast descent, three heavy sounds.
            (14.42, Is(Phase::Released)), (14.924, Sound(1570, 0.26)), (15.363, Sound(1570, 0.08)), (15.77, Sound(1541, 0.32)),
        ], 18.0);
        let starts = starts(&of);
        let expected = [3.07, 5.89, 10.25, 14.924, 15.363, 15.77];
        assert!(starts.len() == expected.len() && starts.iter().zip(expected).all(|(is, meant)| (is - meant).abs() < 0.012), "{starts:.3?}");
        let strong = |from: f32, to: f32| felt::best(&of[(from * 48_000.0) as usize..(to * 48_000.0) as usize]);
        let each = [strong(3.0, 4.0), strong(5.8, 6.6), strong(10.2, 10.7), strong(14.9, 15.3), strong(15.3, 15.7), strong(15.7, 16.5)];
        assert!(each[0] > 31.0 && each[1] > 41.0 && each[2] > 41.0 && each[3] > 38.0 && each[4] > 33.0 && each[5] > 38.0, "{each:.1?}");
    }

    /// A failed lift, and a kettlebell.
    #[test]
    fn a_failed_lift_and_a_kettlebell() {
        // The sound begins before the hand has stopped; later the bar is pushed off and lands on the floor.
        let of = set(Gear::Bar, &[
            (0.0, Is(Phase::First)), (1.05, Sound(1541, 0.13)), (1.28, Sound(1540, 0.02)),
            (2.94, Is(Phase::Released)), (3.42, Sound(1541, 0.12)), (3.45, Down(3.23)), (3.85, Sound(1540, 0.012)), (6.21, Sound(1537, 0.36)),
        ], 9.0);
        let failed = starts(&of);
        assert!(failed.len() == 3 && [1.05, 3.42, 6.21].iter().zip(&failed).all(|(meant, is)| (is - meant).abs() < 0.012), "{failed:.3?}");
        // Picked up, swung, put down with two sounds 75 ms apart.
        let of = set(Gear::Kettlebell, &[(0.0, Is(Phase::First)), (0.165, Sound(1541, 0.09)), (0.26, Sound(1541, 0.07)), (1.39, Is(Phase::Released)), (6.81, Sound(1541, 0.04)), (6.88, Sound(1541, 0.05))], 9.0);
        let bell = starts(&of);
        assert!(bell.len() == 2 && [0.165, 6.81].iter().zip(&bell).all(|(meant, is)| (is - meant).abs() < 0.012), "{bell:.3?}");
        let (up, down) = (felt::best(&of[..96_000]), felt::best(&of[96_000..]));
        assert!(up > 31.0 && down > 36.0, "{up:.1} {down:.1}");
    }

    /// The descent speed counts even where the sound comes first, both ends of a bar alternate, and a rebound follows
    /// only on the floor.
    #[test]
    fn strength_side_and_rebound() {
        // Before the mixer is reserved for the rest of the test.
        let of = set(Gear::Bar, &[(0.0, Is(Phase::Released)), (0.5, Sound(1570, 0.26)), (1.0, Sound(1570, 0.10)), (1.5, Sound(1570, 0.10))], 3.0);
        let mut pad = Pad::new();
        let [slow, fast] = [0, 64].map(|speed| pad.strong(State { speed, ..BAR }, || sound(1541, 0.05)));
        assert!(fast > slow + 4.0, "{slow:.1} {fast:.1}");
        let hand = |of: &[[f32; 2]], i: usize| of.iter().fold(0.0f32, |top, x| top.max(x[i].abs()));
        let of = |from: f32| &of[(from * 48_000.0) as usize..((from + 0.13) * 48_000.0) as usize];
        let sides = [0.49, 0.99, 1.49].map(|from| hand(of(from), 0) / hand(of(from), 1));
        assert!((0.95..1.05).contains(&sides[0]) && (sides[1] > 1.2) != (sides[2] > 1.2) && sides[1] * sides[2] > 0.7, "{sides:.2?}");
        // A kettlebell in the right hand: the left actuator has about half the level.
        let of = pad.one(State { gear: Gear::Kettlebell, ..BAR }, || sound_at(1541, [0.01, 0.09]));
        assert!(hand(&of, 1) > 0.2 && (0.45..0.6).contains(&(hand(&of, 0) / hand(&of, 1))), "{} {}", hand(&of, 0), hand(&of, 1));
        for (floor, many) in [(true, 2), (false, 1)] {
            let of = pad.one(BAR, || down(3.63, floor));
            assert_eq!(starts(&of).len(), many, "{floor}");
        }
        assert_eq!(starts(&pad.one(BAR, || down(1.3, true))).len(), 1, "too weak for a rebound");
    }

    #[test]
    fn off_is_nothing_and_the_strength_follows_the_option() {
        let mut pad = Pad::new();
        let mut felt = |share: Option<f32>| {
            pad.goes(300, share, |_| state(Some(State { phase: Phase::Ready, ..BAR })));
            peak(&pad.goes(100, share, |n| {
                state(Some(BAR));
                if n == 0 {
                    down(2.0, false);
                    sound(1541, 0.2);
                }
            }))
        };
        let [usual, half, off, older] = [Some(1.0), Some(0.5), Some(0.0), None].map(&mut felt);
        assert!(usual > 0.2 && (0.4..0.6).contains(&(half / usual)) && off == 0.0 && older == 0.0, "{usual} {half} {off} {older}");
        assert_eq!(pad.weights.told().as_deref(), Some("weights: 2 down (strongest 0.57 of 1), 0 taken up"));
        assert_eq!(pad.weights.told(), None);
    }

    /// Once the title's sound has reported the weight as racked, the empty hands that come down afterwards are no
    /// contact. The next repetition counts again.
    #[test]
    fn empty_hands_after_the_weight_is_racked_are_no_contact() {
        let of = set(Gear::Bar, &[
            (0.0, Is(Phase::Released)), (0.5, Sound(1570, 0.26)), (1.6, Down(1.1)),
            (2.5, Is(Phase::Lift)), (4.0, Is(Phase::Released)), (4.6, Down(1.1)),
        ], 6.0);
        let starts = starts(&of);
        assert!(starts.len() == 2 && (starts[0] - 0.5).abs() < 0.012 && (starts[1] - 4.63).abs() < 0.012, "{starts:.3?}");
    }
}
