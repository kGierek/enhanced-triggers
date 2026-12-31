//! Heartbeats in the actuators, the first two of them in both hands and synchronized with the light bar (light.rs):
//!
//! - On the player's death: four pairs of decreasing level, slower and slower. All other effects are attenuated meanwhile.
//! - When adrenaline takes effect (a shot, cocaine or a joint): one strong heartbeat, together with the first beat of the
//!   light bar, whose fast pulse goes on without the actuators; and one weak heartbeat as it wears off. Neither of them in
//!   a vehicle. They are attenuated by gunshots and impacts.
//! - While the player aims with low health: beats in the left grip only (frail.rs).
//! - While the player aims in Focus, the title's slow motion (src/focus.rs): soft beats at the rate of a calm heart, 51
//!   per minute of real time. They have no part on the light bar, and give way to every other effect.
//!
//! Only one of them is felt at a time, in this order. Each heartbeat consists of two short pulses close to the
//! actuators' resonance (57 Hz), the second one weaker, with silence in between. The strong one of the adrenaline consists
//! of pushes of the shell instead (push.rs), which leave no vibration behind. The light bar reacts at once, the
//! actuators only after the latency of the output (latency.rs), mostly due to the Windows audio queue and the controller.
//! The light bar is delayed by that latency ([`late`], [`adrenaline_latency`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use super::LOUDER;
use super::grain::{Grains, Shape, Shape::*, hands};
use super::rain::RATE;
use super::push::{Push, Pushes};
use crate::light::LAST_BEATS;

/// The two beats of a pair: frequency (Hz) and shape.
const BEATS: [(f32, Shape); 2] = [(58.0, Long), (66.0, Round)];
/// Level of the two beats in each of the four pairs, as a share of the actuators' range at 100%. Those of the light bar
/// differ more ([`LAST_BEATS`]), as touch distinguishes fewer levels than the eye.
const PAIRS: [[f32; 2]; LAST_BEATS.len()] = [[0.26, 0.19], [0.175, 0.128], [0.118, 0.086], [0.080, 0.057]];
/// Position: both hands, slightly stronger in the left one, the side of the heart.
const SIDE: f32 = -0.25;
/// Random variation of the frequency and of the level from beat to beat, as shares.
pub(super) const UNLIKE: [f32; 2] = [0.03, 0.06];
/// Attenuation of all other effects during the heartbeats: the gain that remains, the time for a full gain change down
/// and up (s), and how long the attenuation lasts after the last beat (s).
const LEFT: f32 = 0.25;
const MOVES: [f32; 2] = [0.015, 0.300];
const AFTER: f32 = 0.150;

/// Delay from the script event to the strong heartbeat, without the output latency (ms). The title's haptics for using the
/// item start 0.25 s before the script reports the effect. With this delay the heartbeat follows 0.45 s after their start,
/// once they have ended.
const ADRENALINE_DELAY: u64 = 150;
/// The same for a joint. Its effect begins as the butt is thrown away, and the snap of the finger (src/smoke.rs) follows up
/// to 0.28 s later. The light bar shows no beat for it.
const JOINT_DELAY: u64 = 600;
/// The strong heartbeat: the pushes of its two pulses, the time of their peak after the first one (s), and their level as a
/// share of the actuators' range at 100%. The first pulse, a push with a short body, has 34 dB above the perception
/// threshold and lasts for 28 ms, the second one has 30 dB.
const STRONG: [(Push, f32, f32); 3] = [(Push::Open, 0.0, 0.22), (Push::Short, 0.0, 0.10), (Push::First, 0.170, 0.135)];
/// Attenuation of the adrenaline heartbeat by other effects: the level at 100% where it starts and where it is
/// complete, the gain that remains, the release time constant (s), and the time for a full gain change down and up (s).
const DUCK_RANGE: [f32; 2] = [0.30, 0.60];
const DUCK_GAIN: f32 = 0.12;
const DUCK_RELEASE: f32 = 0.300;
const DUCK_SLEW: [f32; 2] = [0.004, 0.200];
/// Heartbeat in Focus: interval between two beats (s), and its random variation; and the two pulses: offset (s),
/// frequency (Hz), shape, level as a share of the actuators' range at 100%.
const FOCUS_EVERY: f32 = 1.176;
const FOCUS_VARIES: f32 = 0.025;
pub(super) const FOCUS_PULSES: [(f32, f32, Shape, f32); 2] = [(0.0, 58.0, Long, 0.088), (0.320, 64.0, Round, 0.069)];
/// It gives way to all other effects: a pulse begins only while their level at 100% is below the first value. After an
/// effect ends, its level falls with the second one as its time constant (s), so the pause after a gunshot is about
/// 0.6 s, and shorter after a weaker effect.
const FOCUS_BESIDE: f32 = 0.05;
const FOCUS_RELEASE: f32 = 0.200;
/// Time after the script's last report from which on the player no longer counts as aiming (ms).
pub(super) const FOCUS_STALE: u64 = 250;
/// Frames processed at once.
pub(super) const CHUNK: usize = 128;

/// State counter, incremented on each change. Odd: the player is dying.
static TURN: AtomicU32 = AtomicU32::new(0);
/// The latest report about the adrenaline, one of the values below, plus [`REPORTS`] times the number of reports.
static ADRENALINE: AtomicU32 = AtomicU32::new(0);
const REPORTS: u32 = 4;
/// What has not begun yet is cancelled; a shot or cocaine takes effect; a joint does; the effect wears off.
const CANCELLED: u32 = 0;
const SETS_IN: u32 = 1;
const JOINT: u32 = 2;
const WEARS_OFF: u32 = 3;
/// The script's last report that the player aims in Focus: its time (ms) and, as the lowest bit, whether beats may begin.
/// 0: not aiming in Focus.
static FOCUS: AtomicU64 = AtomicU64::new(0);

fn set(counter: &AtomicU32, active: bool) {
    let count = counter.load(Relaxed);
    if active != (count % 2 == 1) {
        counter.store(count.wrapping_add(1), Relaxed);
    }
}

/// Called by the script only: the player has died, or has respawned.
pub(crate) fn dies(now: bool) {
    set(&TURN, now);
}

fn report(what: u32) {
    ADRENALINE.store((ADRENALINE.load(Relaxed) / REPORTS + 1) % (u32::MAX / REPORTS) * REPORTS + what, Relaxed);
}

/// Called by the script only: an adrenaline shot or cocaine takes effect, which starts the strong heartbeat. Otherwise a
/// heartbeat that has not begun yet is cancelled: the player has died, or a save is loaded.
pub(crate) fn adrenaline(active: bool) {
    report(if active && !crate::title::driving() { SETS_IN } else { CANCELLED });
}

/// The effect of adrenaline as seen by the script.
struct Boost {
    /// Whether it was active at the last check; None: not known.
    was: Option<bool>,
    /// It has ended since the check before that.
    ended: bool,
}

impl Boost {
    const NEW: Self = Self { was: None, ended: false };

    /// `by`: whether a shot or cocaine, and whether a joint is in effect; None: the player is dead, a save is loaded, or the
    /// character has changed. Returns what to report. The end counts one check later: after a change of the character the
    /// title can report the values of the other one a check before the change itself.
    fn step(&mut self, by: Option<[bool; 2]>) -> Option<u32> {
        let now = by.map(|by| by != [false; 2]);
        let (was, ended) = (std::mem::replace(&mut self.was, now), std::mem::take(&mut self.ended));
        match (was, now) {
            (Some(_), None) => Some(CANCELLED),
            (Some(false), Some(true)) if by == Some([false, true]) => Some(JOINT),
            (Some(false), Some(false)) if ended => Some(WEARS_OFF),
            (Some(true), Some(false)) => {
                self.ended = true;
                None
            }
            _ => None,
        }
    }
}

/// Called by the script only, with each of its checks, about every 100 ms: whether an adrenaline shot or cocaine, and
/// whether a joint is in effect; None: the player is dead, a save is loaded, or the character has just changed. Starts the
/// heartbeat for a joint and the weak one at the end of the effect, neither of them in a vehicle or in a cutscene. The onset
/// of a shot and of cocaine is reported with [`adrenaline`].
pub(crate) fn boosted(by: Option<[bool; 2]>) {
    static BOOST: Mutex<Boost> = Mutex::new(Boost::NEW);
    if let Some(what) = BOOST.lock().unwrap_or_else(|e| e.into_inner()).step(by) {
        report(if crate::title::driving() || super::scenes::plays() { CANCELLED } else { what });
    }
}

/// Called by the script only, once per frame: whether the player aims in Focus, and then whether beats may begin (not
/// during a reload, nor just after a round).
pub(crate) fn focus(aims: Option<bool>) {
    // SAFETY: only reads the clock.
    FOCUS.store(aims.map_or(0, |may| unsafe { GetTickCount64() } << 1 | u64::from(may)), Relaxed);
}

/// The state last reported, if it is still valid.
fn focused() -> Option<bool> {
    let is = FOCUS.load(Relaxed);
    // SAFETY: only reads the clock.
    (is != 0 && unsafe { GetTickCount64() }.saturating_sub(is >> 1) < FOCUS_STALE).then_some(is & 1 != 0)
}

/// Whether the heartbeat in Focus is enabled and has an output.
pub(crate) fn focus_enabled() -> bool {
    enabled(if crate::settings::haptics_focus() > 0 { 1.0 } else { 0.0 })
}

/// Whether the heart currently beats in the grips because the player aims in Focus, or with low health.
pub(crate) fn focus_beats() -> bool {
    focus_enabled() && focused().is_some() || super::frail::heart_beats()
}

/// Average time from the script event to the audio thread's next block (ms).
const NEXT: f32 = 5.0;

/// Time from the script event to the movement of the shell (ms).
pub(super) fn latency() -> u64 {
    (NEXT + super::latency::output_ms()).round() as u64
}

/// Delay of the light bar for the heartbeat on death (ms); 0 if that heartbeat has no output. A light bar report is up
/// to 23 ms late itself, about the rise time of a beat.
pub(crate) fn late() -> u64 {
    if is_felt() { latency() } else { 0 }
}

/// Time from the script event to the strong adrenaline heartbeat in the actuators (ms).
pub(crate) fn adrenaline_latency() -> u64 {
    ADRENALINE_DELAY + if adrenaline_enabled() { latency() } else { 0 }
}

/// Whether the heartbeat on death is enabled and has an output.
pub(crate) fn is_felt() -> bool {
    enabled(crate::settings::haptics_heart())
}

/// Whether the adrenaline heartbeat is enabled and has an output.
pub(crate) fn adrenaline_enabled() -> bool {
    enabled(crate::settings::haptics_heart())
}

pub(super) fn enabled(strength: f32) -> bool {
    super::plays() && super::is_new() && crate::settings::haptics_strength() > 0.0 && strength > 0.0
}

/// Heartbeat on death. Audio thread only.
pub(super) struct Heart {
    grains: Grains,
    /// The last value of [`TURN`] that was processed, the remaining time of the attenuation (frames), and the current
    /// gain of all other effects.
    turn: u32,
    goes_on: usize,
    left: f32,
}

impl Heart {
    pub(super) fn new(seed: u64) -> Self {
        // A death before the output was opened has no effect afterwards.
        Self { grains: Grains::new(seed), turn: TURN.load(Relaxed), goes_on: 0, left: 1.0 }
    }

    /// Whether the player is dying, with beats that have not ended.
    pub(super) fn beats(&self) -> bool {
        self.goes_on > 0 || TURN.load(Relaxed) != self.turn
    }

    /// Adds the heartbeats to a block that already contains all other effects, and attenuates those. `strong`: as
    /// configured, 0 = off.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], strong: f32) {
        let turn = TURN.load(Relaxed);
        if turn != std::mem::replace(&mut self.turn, turn) {
            self.grains.call_off();
            self.goes_on = 0;
            if turn % 2 == 1 && strong > 0.0 {
                self.begins();
            }
        }
        if self.goes_on == 0 && self.left == 1.0 {
            return self.grains.add(block, strong / LOUDER);
        }
        for x in block.iter_mut() {
            let [goes, comes] = MOVES.map(|s| (1.0 - LEFT) / (s * RATE));
            self.left = if self.goes_on > 0 { (self.left - goes).max(LEFT) } else { (self.left + comes).min(1.0) };
            self.goes_on = self.goes_on.saturating_sub(1);
            *x = x.map(|x| x * self.left);
        }
        self.grains.add(block, strong / LOUDER);
    }

    fn begins(&mut self) {
        let mut last = 0.0;
        for ((begins, dub, _), pair) in LAST_BEATS.into_iter().zip(PAIRS) {
            for ((after, (hz, shape)), loud) in [0, dub].into_iter().zip(BEATS).zip(pair) {
                last = (begins + after) as f32 / 1000.0;
                let (hz, loud) = (hz * self.grains.unlike(UNLIKE[0]), loud * self.grains.unlike(UNLIKE[1]));
                self.grains.hit(last, hz, shape, loud, SIDE);
            }
        }
        self.goes_on = ((last + AFTER) * RATE) as usize;
    }
}

/// Heartbeats when adrenaline takes effect and when it wears off. Audio thread only.
pub(super) struct Adrenaline {
    /// The strong heartbeat, and the weak one.
    pushes: Pushes,
    grains: Grains,
    turn: u32,
    /// Level of all other effects (peak with release, at 100%), and the resulting gain of the heartbeat.
    others: f32,
    gain: f32,
}

impl Adrenaline {
    pub(super) fn new(seed: u64) -> Self {
        Self { pushes: Pushes::new(), grains: Grains::new(seed), turn: ADRENALINE.load(Relaxed), others: 0.0, gain: 1.0 }
    }

    /// Whether a heartbeat has not ended.
    pub(super) fn beats(&self) -> bool {
        !self.grains.rests() || !self.pushes.rests()
    }

    /// Removes the pulses that have not begun; the others are completed.
    fn call_off(&mut self) {
        self.pushes.call_off();
        self.grains.call_off();
    }

    /// Adds the heartbeat to a block that already contains all effects that may attenuate it. `strength`: as
    /// configured, 0 = off.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], strength: f32) {
        let turn = ADRENALINE.load(Relaxed);
        if turn != std::mem::replace(&mut self.turn, turn) {
            self.call_off();
            match turn % REPORTS {
                SETS_IN => self.strong(ADRENALINE_DELAY, strength),
                JOINT => self.strong(JOINT_DELAY, strength),
                WEARS_OFF => self.weak(strength),
                _ => {}
            }
        }
        if !self.beats() {
            return;
        }
        if crate::paused() || crate::title::driving() || !(strength > 0.0) {
            self.call_off();
        }
        for chunk in block.chunks_mut(CHUNK) {
            let seconds = chunk.len() as f32 / RATE;
            let peak = chunk.as_flattened().iter().fold(0.0f32, |peak, x| peak.max(x.abs()));
            self.others = (peak * LOUDER).max(self.others * (-seconds / DUCK_RELEASE).exp());
            let amount = ((self.others - DUCK_RANGE[0]) / (DUCK_RANGE[1] - DUCK_RANGE[0])).clamp(0.0, 1.0);
            let target = 1.0 - (1.0 - DUCK_GAIN) * amount;
            let mut own = [[0.0f32; 2]; CHUNK];
            self.grains.add(&mut own[..chunk.len()], 1.0 / LOUDER);
            self.pushes.add(&mut own[..chunk.len()], 1.0 / LOUDER);
            let [down, up] = DUCK_SLEW.map(|s| 1.0 / (s * RATE));
            for (x, own) in chunk.iter_mut().zip(own) {
                self.gain = if target < self.gain { (self.gain - down).max(target) } else { (self.gain + up).min(target) };
                *x = [0, 1].map(|i| x[i] + own[i] * self.gain);
            }
        }
    }

    /// The strong heartbeat, whose first pulse peaks after `delay` ms.
    fn strong(&mut self, delay: u64, strength: f32) {
        for (push, after, level) in STRONG.into_iter().filter(|_| strength > 0.0) {
            let at = (delay as f32 / 1000.0 + after) * RATE;
            self.pushes.put(push, at as i32, hands(SIDE).map(|hand| hand * level * strength));
        }
    }

    /// The weak heartbeat, one as in Focus.
    fn weak(&mut self, strength: f32) {
        for (after, hz, shape, level) in FOCUS_PULSES {
            self.grains.hit(after, hz, shape, level * strength, SIDE);
        }
    }
}

/// Level of all other effects, for a heart that gives way to them (peak with release, at 100%).
pub(super) struct Others(f32);

impl Others {
    pub(super) const fn new() -> Self {
        Self(0.0)
    }

    /// Whether nothing else is felt in this part of a block, nor has been until just before it.
    pub(super) fn quiet(&mut self, chunk: &[[f32; 2]]) -> bool {
        let peak = chunk.as_flattened().iter().fold(0.0f32, |peak, x| peak.max(x.abs()));
        self.0 = (peak * LOUDER).max(self.0 * (-(chunk.len() as f32) / (FOCUS_RELEASE * RATE)).exp());
        self.0 < FOCUS_BESIDE
    }
}

/// Heartbeat while the player aims in Focus. Audio thread only.
pub(super) struct Focus {
    grains: Grains,
    /// Time until the next beat is due (frames); it is kept while the player stops aiming for a moment.
    next: i32,
    others: Others,
    /// For the log: number of beats, and their highest level.
    told: u32,
    top: f32,
}

impl Focus {
    pub(super) fn new(seed: u64) -> Self {
        Self { grains: Grains::new(seed), next: 0, others: Others::new(), told: 0, top: 0.0 }
    }

    /// Adds the beats to a block that already contains all effects to which they give way. `on`: the option is on, and no
    /// other heart beats. A beat that is due waits until nothing else is felt; the interval to the next one starts with
    /// it. When the player stops aiming, a pulse that has begun is completed and the others are omitted.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], on: bool) {
        let aims = focused().filter(|_| on);
        if aims != Some(true) {
            self.grains.call_off();
        }
        if !on {
            // The first beat follows the last one of the other heart after a whole interval.
            self.next = (FOCUS_EVERY * RATE) as i32;
        }
        for chunk in block.chunks_mut(CHUNK) {
            let quiet = self.others.quiet(chunk);
            if !quiet {
                self.grains.call_off();
            }
            if self.next <= 0 && quiet && aims == Some(true) {
                self.next = (FOCUS_EVERY * self.grains.unlike(FOCUS_VARIES) * RATE) as i32;
                self.begins();
            }
            self.next = (self.next - chunk.len() as i32).max(0);
            self.grains.add(chunk, 1.0 / LOUDER);
        }
    }

    fn begins(&mut self) {
        for (after, hz, shape, level) in FOCUS_PULSES {
            let (hz, level) = (hz * self.grains.unlike(UNLIKE[0]), level * self.grains.unlike(UNLIKE[1]));
            self.grains.hit(after, hz, shape, level, SIDE);
            self.top = self.top.max(level);
        }
        self.told += 1;
    }

    /// Log line for the period since the last call. None: no beats.
    pub(super) fn told(&mut self) -> Option<String> {
        let (beats, top) = (std::mem::take(&mut self.told), std::mem::take(&mut self.top));
        (beats > 0).then(|| format!("focus: {beats} heartbeats, up to {top:.2}"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt;
    use super::*;

    /// Actuator signal at 100% over 7 s in blocks of 10 ms. The player dies at block 10. `hum`: level of a tone of
    /// 150 Hz that stands for all other effects; `strong`: strength as configured; `back`: block of the respawn.
    fn felt_on_death(hum: f32, strong: f32, back: Option<usize>) -> Vec<[f32; 2]> {
        dies(false);
        let (mut heart, mut all) = (Heart::new(3), vec![]);
        for n in 0..700 {
            if n == 10 || Some(n) == back {
                dies(n == 10);
            }
            let mut block: Vec<[f32; 2]> = (0..480).map(|i| [hum / LOUDER * (std::f32::consts::TAU * 150.0 * (n * 480 + i) as f32 / RATE).sin(); 2]).collect();
            heart.add(&mut block, strong);
            all.extend(block.iter().map(|x| x.map(|x| x * LOUDER)));
        }
        dies(false);
        all
    }

    fn top(of: &[[f32; 2]], hand: usize) -> f32 {
        of.iter().fold(0.0, |t, x| t.max(x[hand].abs()))
    }

    /// Start and peak of each beat in the left hand (ms after block 10).
    fn beats(of: &[[f32; 2]]) -> Vec<[f32; 2]> {
        let (mut all, mut quiet): (Vec<[usize; 2]>, usize) = (vec![], 9999);
        for (i, x) in of.iter().enumerate() {
            if x[0].abs() > 0.002 {
                if quiet > 2400 {
                    all.push([i, i]);
                }
                let last = all.last_mut().unwrap();
                if x[0].abs() > of[last[1]][0].abs() {
                    last[1] = i;
                }
                quiet = 0;
            } else {
                quiet += 1;
            }
        }
        all.into_iter().map(|b| b.map(|i| i as f32 / 48.0 - 100.0)).collect()
    }

    #[test]
    fn four_pairs_each_weaker_just_when_the_light_has_them() {
        let _one = super::super::tests::one();
        let of = felt_on_death(0.0, 1.0, None);
        let is = beats(&of);
        // Times at which the light bar rises from dark (ms).
        let light = |ms: u64| crate::light::heartbeat([200, 0, 0], std::time::Duration::from_millis(ms))[0];
        let rises: Vec<u64> = (0..10_000).filter(|&ms| light(ms) > 0 && (ms == 0 || light(ms - 1) == 0)).collect();
        assert_eq!((is.len(), rises.len()), (8, 8), "{is:?} {rises:?}");
        for (beat, ms) in is.iter().zip(&rises) {
            assert!((0.0..8.0).contains(&(beat[0] - *ms as f32)) && (3.0..26.0).contains(&(beat[1] - *ms as f32)), "{beat:?} beside {ms}");
        }
        // The level decreases from pair to pair and within each pair. The last beat is still more than 18 dB above the
        // perception threshold.
        let part = |ms: u64| &of[(ms as usize + 100) * 48..][..48 * 200];
        let strong: Vec<f32> = rises.iter().map(|&ms| felt::best(part(ms))).collect();
        println!("dB over the least that is felt: {strong:.1?}");
        assert!(strong.chunks(2).all(|p| p[0] > p[1] + 0.5) && strong.windows(3).all(|w| w[0] > w[2] + 2.5) && strong[7] > 18.0 && strong[0] < 37.0, "{strong:?}");
        assert!(rises.iter().all(|&ms| { let [l, r] = [0, 1].map(|hand| top(part(ms), hand)); (0.7..0.9).contains(&(r / l)) }), "a little more in the left one");
        // Silence between the beats and after them.
        assert!((0..8).all(|n| top(&of[(rises[n] as usize + 100 + 60) * 48..][..48 * 200], 0) < 0.001));
    }

    #[test]
    fn all_else_gives_way_and_comes_back() {
        let _one = super::super::tests::one();
        let of = felt_on_death(0.4, 1.0, None);
        let at = |ms: usize| top(&of[ms * 48..][..480], 0);
        assert!((at(50) - 0.4).abs() < 0.001 && (at(700) - 0.1).abs() < 0.002 && (at(5800) - 0.4).abs() < 0.001, "{} {} {}", at(50), at(700), at(5800));
        // Off: the signal is not changed. A respawn before the end: the remaining beats are omitted.
        assert_eq!(felt_on_death(0.4, 0.0, None), felt_on_death(0.4, 0.0, Some(5)));
        assert_eq!(beats(&felt_on_death(0.0, 1.0, Some(110))).len(), 2);
        let half = beats(&felt_on_death(0.0, 0.5, None)).len();
        assert_eq!(half, 8);
    }

    /// Actuator signal at 100% over 3 s in blocks of 10 ms. The adrenaline is reported before block 10, time 0. `others`: the
    /// signal of all other effects by time (s); `strength` by the number of the block; `event`: called before each block.
    fn adrenaline_signal(what: u32, others: impl Fn(f32) -> f32, strength: impl Fn(usize) -> f32, event: impl Fn(usize)) -> Vec<[f32; 2]> {
        let (mut heart, mut all) = (Adrenaline::new(5), vec![]);
        for n in 0..300 {
            if n == 10 {
                report(what);
            }
            event(n);
            let mut block: Vec<[f32; 2]> = (0..480).map(|i| [others((n * 480 + i) as f32 / RATE - 0.1) / LOUDER; 2]).collect();
            heart.add(&mut block, strength(n));
            all.extend(block.iter().map(|x| x.map(|x| x * LOUDER)));
        }
        assert!(!heart.beats());
        report(CANCELLED);
        all
    }

    /// The pulses in the left hand: the time of their highest strength (ms after block 10), and that strength (dB). A pulse is at
    /// least 80 ms from a stronger one.
    fn pulses(of: &[[f32; 2]]) -> Vec<(i32, f32)> {
        let mut left = felt::levels(&of.iter().map(|x| x[0]).collect::<Vec<_>>(), 3);
        let mut all = vec![];
        while let Some((at, top)) = left.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1)).filter(|top| top.1 > 15.0) {
            all.push((at as i32 - 100, top));
            left.iter_mut().enumerate().filter(|(i, _)| i.abs_diff(at) < 80).for_each(|(_, x)| *x = -99.0);
        }
        all.sort_by_key(|p| p.0);
        all
    }

    /// One heartbeat of two pulses as the light bar shows its first beat, 33 to 35 dB, and 3 to 5 dB less 0.17 s later. In both
    /// hands, a little stronger in the left one.
    #[test]
    fn adrenaline_sets_in_with_one_strong_heartbeat() {
        let _one = super::super::tests::one();
        for (what, delay) in [(SETS_IN, adrenaline_latency()), (JOINT, JOINT_DELAY)] {
            let signal = adrenaline_signal(what, |_| 0.0, |_| 1.0, |_| ());
            let is = pulses(&signal);
            println!("ms and dB above the perception threshold: {is:.1?}");
            let [(lub, first), (dub, second)] = is[..] else { panic!("{is:?}") };
            assert!((lub - delay as i32).abs() < 8 && (160..180).contains(&(dub - lub)));
            assert!((33.0..35.0).contains(&first) && (3.0..5.0).contains(&(first - second)));
            // One push each, with a short body in the first one: the shell is still again before the second one.
            let levels = felt::levels(&signal.iter().map(|x| x[0]).collect::<Vec<_>>(), 3);
            let long = |at: i32, top: f32| levels[(at + 70) as usize..(at + 190) as usize].iter().filter(|x| **x > top - 10.0).count();
            assert!((15..36).contains(&long(lub, first)) && long(dub, second) < 25 && levels[(dub + 70) as usize] < 12.0, "{} {}", long(lub, first), long(dub, second));
            assert!(levels[..(lub + 75) as usize].iter().chain(&levels[(dub + 200) as usize..]).all(|x| *x < 3.0));
            let part = &signal[(lub as usize + 80) * 48..][..48 * 40];
            assert!((0.79..0.81).contains(&(top(part, 1) / top(part, 0))), "a little stronger on the left");
        }
        // The light bar shows the first of its beats at that time, and all others without the actuators.
        let light = |ms: u64| crate::light::adrenaline_pulse([200, 100, 0], std::time::Duration::from_millis(ms))[0];
        assert!(light(0) == 200 && light(200) < 200 && adrenaline_latency() == ADRENALINE_DELAY, "no output: the light bar follows its own clock");
    }

    /// One heartbeat as in Focus, 24 to 26 dB, at once.
    #[test]
    fn adrenaline_wears_off_with_one_weak_heartbeat() {
        let _one = super::super::tests::one();
        let signal = adrenaline_signal(WEARS_OFF, |_| 0.0, |_| 1.0, |_| ());
        let is = pulses(&signal);
        println!("ms and dB above the perception threshold: {is:.1?}");
        let [(lub, first), (dub, second)] = is[..] else { panic!("{is:?}") };
        assert!((0..40).contains(&lub) && (300..335).contains(&(dub - lub)) && (24.0..26.0).contains(&first) && (2.0..4.5).contains(&(first - second)));
        assert!(signal[48 * 480..].iter().all(|x| *x == [0.0; 2]));
        let part = &signal[4800..][..2400];
        assert!((0.79..0.81).contains(&(top(part, 1) / top(part, 0))), "a little stronger on the left");
    }

    #[test]
    fn the_end_of_the_adrenaline_counts_only_for_the_same_living_player() {
        let felt = |checks: &[Option<[bool; 2]>]| {
            let mut boost = Boost::NEW;
            checks.iter().filter_map(|by| boost.step(*by)).collect::<Vec<_>>()
        };
        let [none, shot, both, joint] = [[false; 2], [true, false], [true; 2], [false, true]].map(Some);
        // The onset of a shot is reported with `adrenaline`.
        assert_eq!(felt(&[none, none, shot, shot, none, none, none]), [WEARS_OFF]);
        assert_eq!(felt(&[none, joint, joint, none, none, none]), [JOINT, WEARS_OFF]);
        // One after the other without a gap: one end.
        assert_eq!(felt(&[none, joint, both, shot, none, none]), [JOINT, WEARS_OFF]);
        assert_eq!(felt(&[none, shot, both, joint, none, none]), [WEARS_OFF]);
        assert_eq!(felt(&[none, shot, none, shot, shot, none, none]), [WEARS_OFF]);
        // The player dies, a save is loaded, or the character changes, also if the title reports the values of the other
        // character one check before the change.
        assert_eq!(felt(&[none, shot, None, None, none, none]), [CANCELLED]);
        assert_eq!(felt(&[none, shot, none, None, None, none, none]), [CANCELLED]);
        assert_eq!(felt(&[none, joint, none, None, None, none, none]), [JOINT, CANCELLED]);
        // In effect already for that character: no onset.
        assert_eq!(felt(&[none, shot, None, None, joint, joint, none, none]), [CANCELLED, WEARS_OFF]);
    }

    /// Neither of the two heartbeats in a vehicle, and no weak one in a cutscene.
    #[test]
    fn no_adrenaline_heartbeat_in_a_vehicle_or_a_cutscene() {
        let _one = super::super::tests::one();
        let last = || ADRENALINE.load(Relaxed) % REPORTS;
        let wears_off = || [None, Some([true, false]), Some([false; 2]), Some([false; 2])].into_iter().for_each(boosted);
        let was = crate::title::driving();
        for (drives, scene) in [(false, false), (true, false), (false, true)] {
            crate::title::drives(drives);
            crate::stage::as_if(scene);
            adrenaline(true);
            assert_eq!(last(), if drives { CANCELLED } else { SETS_IN });
            wears_off();
            assert_eq!(last(), if drives || scene { CANCELLED } else { WEARS_OFF });
        }
        // The player gets into a vehicle before the heartbeat for a joint begins, and leaves it again.
        crate::stage::as_if(false);
        let signal = adrenaline_signal(JOINT, |_| 0.0, |_| 1.0, |n| crate::title::drives((30..50).contains(&n)));
        assert!(signal.iter().all(|x| *x == [0.0; 2]));
        crate::title::drives(was);
        boosted(None);
    }

    #[test]
    fn gunshots_attenuate_the_adrenaline_heartbeat() {
        let _one = super::super::tests::one();
        let alone = adrenaline_signal(SETS_IN, |_| 0.0, |_| 1.0, |_| ());
        // Remaining share of the heartbeat between two times (s), mixed with other effects.
        let remains = |others: &dyn Fn(f32) -> f32, from: f32, to: f32| {
            let [with, without] = [1.0, 0.0].map(|strength| adrenaline_signal(SETS_IN, others, |_| strength, |_| ()));
            let at = |s: f32| ((s + 0.1) * RATE) as usize;
            let own: Vec<[f32; 2]> = with.iter().zip(&without).map(|(a, b)| [a[0] - b[0], a[1] - b[1]]).collect();
            top(&own[at(from)..at(to)], 0) / top(&alone[at(from)..at(to)], 0)
        };
        let tone = |hz: f32, level: f32, s: f32| level * (std::f32::consts::TAU * hz * s).sin();
        // One shot, 70 ms before the first pulse.
        let shot = |s: f32| if s > 0.06 { tone(57.0, 0.9 * (-(s - 0.06) / 0.03).exp(), s - 0.06) } else { 0.0 };
        let [during, after] = [(0.13, 0.25), (0.31, 0.4)].map(|(from, to)| remains(&shot, from, to));
        println!("one shot: {during:.2} during, {after:.2} after");
        assert!(during < 0.2 && (0.5..1.0).contains(&after), "{during} {after}");
        // Automatic fire, ten rounds per second.
        let burst = |s: f32| if s > 0.0 { tone(57.0, 0.8 * (-(s % 0.1) / 0.03).exp(), s % 0.1) } else { 0.0 };
        assert!(remains(&burst, 0.13, 0.4) < 0.35);
        // Footsteps, rain and engines stay below the threshold.
        assert!(remains(&|s| tone(90.0, 0.25, s), 0.0, 1.0) > 0.99);
    }

    #[test]
    fn the_adrenaline_heartbeat_can_be_cancelled_and_restarted() {
        let _one = super::super::tests::one();
        let count = |strength: &dyn Fn(usize) -> f32, event: &dyn Fn(usize)| pulses(&adrenaline_signal(SETS_IN, |_| 0.0, strength, event)).len();
        assert_eq!(count(&|_| 0.0, &|_| ()), 0, "off");
        assert_eq!(count(&|_| 1.0, &|n| if n == 20 { adrenaline(false) }), 0, "cancelled before it begins");
        assert_eq!(count(&|_| 1.0, &|n| if n == 38 { adrenaline(false) }), 1, "cancelled between the two pulses");
        assert_eq!(count(&|n| if n < 38 { 1.0 } else { 0.0 }, &|_| ()), 1, "switched off between them");
        // A pulse that has begun is completed.
        let whole = adrenaline_signal(SETS_IN, |_| 0.0, |_| 1.0, |_| ());
        let cut = adrenaline_signal(SETS_IN, |_| 0.0, |n| if n < 26 { 1.0 } else { 0.0 }, |_| ());
        assert!(whole[..19_000].iter().zip(&cut).all(|(a, b)| (0..2).all(|i| (a[i] - b[i]).abs() < 1e-5)));
        assert_eq!(count(&|_| 1.0, &|n| if n == 100 { adrenaline(true) }), 4, "a second time after 0.9 s");
        // Twice the strength: 6 dB more, and the highest strength stays within the range.
        let [one, two, three] = [1.0, 2.0, 3.0].map(|strength| adrenaline_signal(SETS_IN, |_| 0.0, |_| strength, |_| ()));
        assert!((5.9..6.1).contains(&(felt::best(&two) - felt::best(&one))) && top(&three, 0) < 0.88);
    }

    /// Actuator signal at 100% in blocks of 10 ms over `seconds`. `state`: the script's report by the number of the block;
    /// `others`: the signal of all other effects by time (s).
    fn focus_signal(seconds: f32, state: impl Fn(usize) -> Option<bool>, others: impl Fn(f32) -> f32, on: bool) -> Vec<[f32; 2]> {
        let (mut heart, mut all) = (Focus::new(9), vec![]);
        for n in 0..(seconds * 100.0) as usize {
            focus(state(n));
            let mut block: Vec<[f32; 2]> = (0..480).map(|i| [others((n * 480 + i) as f32 / RATE) / LOUDER; 2]).collect();
            heart.add(&mut block, on);
            all.extend(block.iter().map(|x| x.map(|x| x * LOUDER)));
        }
        focus(None);
        all
    }

    /// Start of each pulse (s), and the heart's own part of a signal that contains other effects.
    fn starts(of: &[[f32; 2]]) -> Vec<f32> {
        beats(of).iter().map(|b| (b[0] + 100.0) / 1000.0).collect()
    }

    fn own(seconds: f32, state: impl Fn(usize) -> Option<bool> + Copy, others: impl Fn(f32) -> f32 + Copy) -> Vec<[f32; 2]> {
        let mixed = focus_signal(seconds, state, others, true);
        mixed.iter().enumerate().map(|(i, x)| x.map(|x| x - others(i as f32 / RATE))).collect()
    }

    /// 48 to 54 beats per minute, the first one at once; a first pulse of 24 to 26 dB, a second one 3 dB weaker, both in
    /// both hands, and silence between them.
    #[test]
    fn in_focus_the_heart_beats_softly_and_slowly() {
        let _one = super::super::tests::one();
        let of = focus_signal(24.0, |n| (n >= 100).then_some(true), |_| 0.0, true);
        let at = starts(&of);
        assert!((1.0..1.02).contains(&at[0]), "{at:?}");
        let first: Vec<f32> = at.iter().step_by(2).copied().collect();
        let apart: Vec<f32> = first.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(first.len() >= 19 && apart.iter().all(|s| (60.0 / 54.0..60.0 / 48.0).contains(s)), "{apart:?}");
        let part = |s: f32| &of[(s * RATE) as usize..][..4800.min(of.len() - (s * RATE) as usize)];
        let levels: Vec<f32> = at.iter().map(|&s| felt::best(part(s))).collect();
        println!("dB above the perception threshold: {levels:.1?}");
        for (n, pair) in at.chunks_exact(2).enumerate() {
            let [one, two] = [levels[2 * n], levels[2 * n + 1]];
            assert!((0.31..0.33).contains(&(pair[1] - pair[0])) && (23.5..26.5).contains(&one) && (2.0..4.0).contains(&(one - two)), "{pair:?}: {one}, {two}");
        }
        let mean = |from: usize| levels.iter().skip(from).step_by(2).sum::<f32>() / levels.iter().skip(from).step_by(2).count() as f32;
        assert!((24.0..26.0).contains(&mean(0)) && (2.5..3.5).contains(&(mean(0) - mean(1))), "{} {}", mean(0), mean(1));
        assert!(at.iter().all(|&s| { let [l, r] = [0, 1].map(|hand| top(part(s), hand)); (0.7..0.9).contains(&(r / l)) }), "slightly stronger on the left");
        let active = of.iter().filter(|x| x[0].abs() > 0.002).count() as f32 / of.len() as f32;
        assert!(active < 0.06, "{active}");
    }

    /// The end of aiming or of Focus omits what has not begun, and completes a pulse that has. A pause of the script
    /// ends the beats as well. Aiming again soon does not make the heart faster.
    #[test]
    fn in_focus_the_heart_stops_at_once_but_not_within_a_pulse() {
        let _one = super::super::tests::one();
        let whole = focus_signal(1.0, |_| Some(true), |_| 0.0, true);
        // Block 1: within the first pulse. Block 10: between the two pulses. Block 33: within the second one.
        for (end, pulses) in [(1, 1), (10, 1), (33, 2)] {
            let of = focus_signal(3.0, |n| (n < end).then_some(true), |_| 0.0, true);
            assert_eq!(starts(&of).len(), pulses, "{end}");
            assert!(of[..if pulses == 1 { 14_400 } else { 48_000 }].iter().zip(&whole).all(|(a, b)| a == b), "{end}: completed");
        }
        assert_eq!((focus_signal(2.0, |_| Some(true), |_| 0.0, false), focus_signal(2.0, |_| None, |_| 0.0, true)), (vec![[0.0; 2]; 96_000], vec![[0.0; 2]; 96_000]));
        let again = starts(&focus_signal(4.0, |n| (n < 50 || n >= 60).then_some(true), |_| 0.0, true));
        assert!((1.14..1.21).contains(&(again[2] - again[0])), "{again:?}");
        // The script's last report becomes invalid.
        focus(Some(true));
        assert_eq!(focused(), Some(true));
        // SAFETY: only reads the clock.
        FOCUS.store(unsafe { GetTickCount64() }.saturating_sub(FOCUS_STALE + 20).max(1) << 1 | 1, Relaxed);
        assert_eq!(focused(), None);
        focus(None);
    }

    /// A round, a reload and any other effect: no beat meanwhile, and the next one after a pause.
    #[test]
    fn in_focus_the_heart_gives_way_to_every_other_effect() {
        let _one = super::super::tests::one();
        let tone = |hz: f32, level: f32, s: f32| level * (std::f32::consts::TAU * hz * s).sin();
        let blow = |s: f32, at: f32, level: f32| if s > at { tone(57.0, level * (-(s - at) / 0.03).exp(), s - at) } else { 0.0 };
        // Between the two pulses of a beat, and just before a beat is due.
        for at in [0.1, 1.1] {
            let shot = move |s: f32| blow(s, at, 0.95);
            let of = own(5.0, |_| Some(true), shot);
            let is: Vec<f32> = beats(&of).iter().map(|b| (b[0] + 100.0) / 1000.0).collect();
            let next = is.iter().find(|s| **s > at).unwrap();
            println!("a shot at {at} s: the next beat {:.2} s later", next - at);
            assert!((0.5..1.2).contains(&(next - at)) && is.len() >= 6, "{at}: {is:?}");
        }
        // Automatic fire, ten rounds per second: none until it is over.
        let burst = |s: f32| if (0.5..3.0).contains(&s) { blow(s % 0.1, 0.0, 0.8) } else { 0.0 };
        let is: Vec<f32> = beats(&own(6.0, |_| Some(true), burst)).iter().map(|b| (b[0] + 100.0) / 1000.0).collect();
        assert!(is.iter().all(|s| !(0.5..3.3).contains(s)) && is.iter().any(|s| (3.3..3.7).contains(s)), "{is:?}");
        // A weak effect, such as a footstep, makes a shorter pause; one that is not perceptible makes none.
        for (level, pause) in [(0.15, 0.15..0.35), (0.02, 0.0..0.12)] {
            let of = own(3.0, |_| Some(true), move |s| blow(s, 1.1, level));
            let next = beats(&of).iter().map(|b| (b[0] + 100.0) / 1000.0).find(|s| *s > 1.1).unwrap();
            assert!(pause.contains(&(next - 1.1)), "{level}: {}", next - 1.1);
        }
        // A reload from 0.9 s to 2.5 s without any haptics of its own.
        let is = starts(&focus_signal(4.0, |n| Some(!(90..250).contains(&n)), |_| 0.0, true));
        assert!(is.len() >= 4 && is.iter().all(|s| !(0.9..2.5).contains(s)) && is.iter().any(|s| (2.5..2.52).contains(s)), "{is:?}");
    }

    /// While another heart beats, the one in Focus is off, and while the player aims with low health, only that heart beats
    /// (haptics.rs).
    #[test]
    fn only_one_heart_beats_at_a_time() {
        let _one = super::super::tests::one();
        let (mut calm, mut low, mut adrenaline_heart, mut heart) = (Focus::new(3), super::super::frail::Frail::new(6), Adrenaline::new(4), Heart::new(5));
        let mut made: Vec<[bool; 4]> = vec![];
        for n in 0..1800usize {
            focus(Some(true));
            super::super::frail::aims((800..1300).contains(&n).then_some(0.5), true);
            match n {
                200 | 1000 => report(SETS_IN),
                1500 => dies(true),
                n if n % 95 == 0 => super::super::frail::beat(),
                _ => {}
            }
            let (mut block, mut is) = (vec![[0.0; 2]; 480], [false; 4]);
            let felt = |block: &[[f32; 2]], before: &[[f32; 2]]| block.iter().zip(before).any(|(a, b)| a != b);
            adrenaline_heart.add(&mut block, 1.0);
            is[0] = felt(&block, &[[0.0; 2]; 480]);
            let (on, before) = (!adrenaline_heart.beats() && !heart.beats(), block.clone());
            low.add(&mut block, 1.0, on);
            is[1] = felt(&block, &before);
            let before = block.clone();
            calm.add(&mut block, on && !low.beats());
            is[2] = felt(&block, &before);
            let before = block.clone();
            heart.add(&mut block, 1.0);
            is[3] = block.iter().zip(&before).any(|(a, b)| (0..2).any(|i| (a[i] - LEFT * b[i]).abs() > 0.002 && (a[i] - b[i]).abs() > 0.002));
            made.push(is);
        }
        (report(CANCELLED), dies(false), focus(None), super::super::frail::aims(None, false));
        let any = |of: usize, from: usize, to: usize| made[from..to].iter().any(|b| b[of]);
        assert!(made.iter().all(|is| is.iter().filter(|is| **is).count() < 2));
        // In Focus, with one heartbeat of the adrenaline, whose tail ends within 0.6 s.
        assert!(any(2, 0, 200) && any(0, 200, 260) && !any(2, 206, 230) && any(2, 330, 800));
        // With low health, and the same in between; then in Focus again, and on death.
        assert!(any(1, 800, 1000) && !any(2, 806, 1300) && any(0, 1000, 1060) && !any(1, 1006, 1030) && any(1, 1090, 1300));
        assert!(any(2, 1300, 1500) && any(3, 1500, 1780) && !any(2, 1506, 1780) && !any(1, 1306, 1800));
    }

    #[test]
    fn light_bar_is_not_delayed_without_haptics_output() {
        let _one = super::super::tests::one();
        assert_eq!(late(), 0);
    }
}
