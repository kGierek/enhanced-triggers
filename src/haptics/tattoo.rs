//! Getting a tattoo: the tattoo machine touches the skin in short strokes.
//!
//! A real machine pricks about 100 times a second, which would be felt as a continuous hum. A stroke is therefore a series of single
//! grains at irregular intervals, 140 to 210 ms long, followed by a longer pause in which the machine is lifted. The first grain is the
//! strongest one.
//!
//! src/tattoo.rs reports when the title's scripts start and stop the sound of the machine, and which arm is worked on. The sound itself
//! is followed in the mixer: the first stroke starts with it, no stroke starts while it is silent, and a stroke ends when it becomes
//! silent. If its voice is not found, the strokes follow each other until the script's sound is over.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use super::grain::{Grains, Shape::Crisp};
use super::heard::What;
use super::listen::{Begun, Part, Tap, number};
use super::rain::{Dice, RATE, mix};
use super::{FRAME, LOUDER, RING};

/// Names of the script sounds: one that plays during the whole visit, and the machine (1.56 s).
pub(crate) const VISIT: u32 = number("tattoo", None);
pub(crate) const MACHINE: u32 = number("Tattooing_Oneshot", None);
/// The bank of the title's interface sounds, which are none of the machine's.
const INTERFACE: What = What::Bank(451);

// Levels are shares of the actuators' full scale at 100 %, and in dB above the perception threshold (felt.rs).
/// The grains of a stroke: range of frequency (Hz) and interval (s), level (28 dB) and its random variation.
const PRICK: [f32; 2] = [212.0, 252.0];
const INTERVAL: [f32; 2] = [0.021, 0.036];
const LEVEL: f32 = 0.26;
const VARIATION: f32 = 0.15;
/// The first one: frequency of the edge and of the lower pulse behind it (Hz), level (33 dB), relative level and delay (s) of the pulse,
/// and the time until the next grain (s).
const FIRST: ([f32; 2], f32, f32, f32, f32) = ([196.0, 112.0], 0.44, 0.50, 0.0035, 0.042);
/// Length of a stroke, and of the pause after it (s).
const STROKE: [f32; 2] = [0.14, 0.21];
const PAUSE: [f32; 2] = [0.32, 0.44];
/// Position of the grains if an arm is worked on: the other hand gets 6 dB less.
const SIDE: f32 = 0.62;

// Times in frames of the title's mixer (48 kHz).
/// The voice of the machine starts at most this long before and after the script event is seen. Without a voice, the first stroke
/// starts after the usual delay.
const BEFORE: u64 = 2880;
const AFTER: u64 = 7200;
const USUAL: u64 = 2304;
/// The machine's voice is selected after this time: the loudest one that started then and is still playing.
const SELECTED: u64 = 9600;
/// Lowest level of such a voice.
const FAINT: f32 = 0.01;
/// The machine is audible at this share of its highest level, looking back over this many frames of the mixer.
const AUDIBLE: f32 = 0.2;
const LOOKS: u64 = 6;
/// A pause of at least this length ends early when the machine becomes audible again.
const SHORTEST: u64 = 9600;
/// After the end of its voice, the machine is silent until the next voice of the same bank starts. If none does within this time, it is
/// not known any more whether it is audible.
const BETWEEN: u64 = 19_200;
/// No strokes later than this, in case the end of the sound is not reported.
const LONGEST: u64 = 288_000;

/// The arm that is worked on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Arm {
    /// Another part of the body: both hands alike.
    Neither,
    Left,
    Right,
}
use Arm::*;
const ARMS: [(Arm, f32); 3] = [(Neither, 0.0), (Left, -SIDE), (Right, SIDE)];

/// A visit is in progress.
static VISITS: AtomicBool = AtomicBool::new(false);
/// The arm (two bits), and above it the mixer time (`Ring::got`) at which the sound of the machine was started, plus 1. 0: it is not
/// playing.
static RUNS: AtomicU64 = AtomicU64::new(0);

/// Called by the script every frame.
pub(crate) fn visits(is: bool) {
    VISITS.store(is, Relaxed);
}

/// Called by the script: the sound of the machine has started.
pub(crate) fn starts(arm: Arm) {
    RUNS.store((RING.got() + 1) << 2 | arm as u64, Relaxed);
}

/// Called by the script: the sound is over or was stopped.
pub(crate) fn stops() {
    RUNS.store(0, Relaxed);
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    /// The first stroke starts at this time at the latest.
    Before(u64),
    /// Time of the next grain, and end of the stroke.
    Stroke { next: u64, end: u64 },
    /// Start of the pause, and of the next stroke.
    Pause { since: u64, until: u64 },
}
use State::*;

/// The machine is running.
struct Run {
    /// Mixer time of the script event.
    since: u64,
    arm: (Arm, f32),
    state: State,
    strokes: u32,
    /// The voice of the machine, once it has been selected, and whether it was silent before this block.
    selected: bool,
    machine: Option<Begun>,
    silent: bool,
    /// Mixer time at which that voice was over.
    ended: Option<u64>,
    log: log::Course,
}

/// A random time in this range (s), in frames.
fn time(dice: &mut Dice, range: [f32; 2]) -> u64 {
    (mix(range, dice.roll()) * RATE) as u64
}

impl Run {
    fn new(since: u64, arm: (Arm, f32)) -> Self {
        Self { since, arm, state: Before(since + USUAL), strokes: 0, selected: false, machine: None, silent: false, ended: None, log: log::Course::default() }
    }

    /// Selects the voice of the machine, and follows the one after it of the same bank. Returns whether the machine is audible (also if
    /// that is not known), and whether it was silent until now. `voices`: the latest ones first.
    fn listens(&mut self, voices: &[Option<Begun>], until: u64) -> (bool, bool) {
        let mut again = false;
        if !self.selected && until >= self.since + SELECTED {
            self.selected = true;
            self.machine = voices.iter().flatten().filter(|v| self.is_its(v) && !v.over()).max_by(|a, b| a.loud().total_cmp(&b.loud())).copied();
        } else if let Some(last) = self.machine.filter(Begun::over)
            && let Some(next) = voices.iter().flatten().find(|v| v.what == last.what && v.at > last.at && !v.over())
        {
            (self.machine, self.ended, again) = (Some(*next), None, true);
        }
        let Some(machine) = self.machine.filter(|m| !m.over()) else {
            self.log.level(until.saturating_sub(self.since), 0.0);
            let ended = self.machine.map(|_| *self.ended.get_or_insert(until));
            return (ended.is_none_or(|ended| until > ended + BETWEEN), false);
        };
        let got = RING.got();
        let now = (0..LOOKS).map(|i| machine.loud_at(got.saturating_sub(1 + i * FRAME as u64))).fold(0.0, f32::max);
        self.log.level(until.saturating_sub(self.since), now);
        let audible = now >= AUDIBLE * machine.loud();
        let silent = std::mem::replace(&mut self.silent, !audible);
        (audible, audible && silent || again)
    }

    /// Whether a voice started at the time of the script event.
    fn is_its(&self, voice: &Begun) -> bool {
        (self.since.saturating_sub(BEFORE)..self.since + AFTER).contains(&voice.at) && voice.loud() >= FAINT
    }

    /// A stroke starts at `at`, in the block from `from` on. Returns the new state.
    fn begins(&mut self, g: &mut Grains, at: u64, from: u64, strength: f32) -> State {
        self.strokes += 1;
        self.log.stroke(at.saturating_sub(self.since));
        let mut next = at;
        if self.strokes == 1 {
            let (hz, level, pulse, delay, then) = FIRST;
            let (after, level) = ((at - from) as f32 / RATE, level * strength);
            g.strike(after, (hz[0], Crisp, level), (hz[1], Crisp, level * pulse), delay, self.arm.1);
            next += (then * RATE) as u64;
        }
        Stroke { next, end: at + time(&mut g.dice, STROKE) }
    }
}

/// Audio thread only.
pub(super) struct Tattoo {
    grains: Grains,
    /// During a visit: the voices of the title's effects as they start, the latest ones first.
    tap: Option<Tap>,
    voices: [Option<Begun>; 24],
    run: Option<Run>,
    /// Number of strokes for the log.
    strokes: u32,
}

impl Tattoo {
    pub(super) fn new(seed: u64) -> Self {
        Self { grains: Grains::new(seed), tap: None, voices: [None; 24], run: None, strokes: 0 }
    }

    /// Called before each block of `frames` frames, which contains the title's mix from `from` on. `strength`: 0 if disabled.
    pub(super) fn hears(&mut self, from: u64, frames: usize, strength: f32) {
        let runs = RUNS.load(Relaxed);
        let since = (runs >> 2).checked_sub(1).filter(|since| strength > 0.0 && from <= since + LONGEST);
        if since.is_some() || strength > 0.0 && VISITS.load(Relaxed) {
            for voice in self.tap.get_or_insert_with(Tap::all) {
                if !voice.already && voice.group.part() == Part::Effects && voice.what != INTERFACE {
                    self.voices.rotate_right(1);
                    self.voices[0] = Some(voice);
                    self.run.iter_mut().for_each(|run| run.log.voice(voice));
                }
            }
        } else if self.tap.is_some() {
            (self.tap, self.voices) = (None, [None; 24]);
        }
        if let Some(mut run) = self.run.take_if(|run| since != Some(run.since)) {
            self.grains.call_off();
            self.strokes += run.strokes;
            run.log.tells(run.since, run.arm.0, run.machine);
        }
        let Some(since) = since else { return };
        let run = self.run.get_or_insert_with(|| Run::new(since, ARMS[(runs as usize & 3).min(2)]));
        let until = from + frames as u64;
        let (audible, again) = run.listens(&self.voices, until);
        if let Before(at) = run.state {
            // The first voice that starts now is taken for the machine's.
            let voice = self.voices.iter().flatten().filter(|v| run.is_its(v)).map(|v| v.at).min();
            run.state = Before(voice.map_or(at, |voice| voice.min(at)));
        }
        let g = &mut self.grains;
        loop {
            run.state = match run.state {
                Before(at) if at < until => run.begins(g, at.max(from), from, strength),
                Stroke { next, end } if next < end && audible => {
                    if next >= until {
                        break;
                    }
                    let (hz, level) = (mix(PRICK, g.dice.roll()), LEVEL * strength * g.unlike(VARIATION));
                    g.hit(next.saturating_sub(from) as f32 / RATE, hz, Crisp, level, run.arm.1);
                    Stroke { next: next + time(&mut g.dice, INTERVAL), end }
                }
                Stroke { next, .. } => {
                    let since = next.clamp(from, until);
                    Pause { since, until: since + time(&mut g.dice, PAUSE) }
                }
                Pause { since, until: due } => {
                    let at = if again && from >= since + SHORTEST { from } else { due };
                    if at >= until || !audible {
                        break;
                    }
                    run.begins(g, at.max(from), from, strength)
                }
                Before(_) => break,
            };
        }
    }

    /// Adds the grains to a piece of the block and returns their level in the near future (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.grains.add(to, 1.0 / LOUDER);
        self.grains.soon(super::order::AHEAD) / LOUDER
    }

    /// For the log: the strokes since the last call. None: none.
    pub(super) fn told(&mut self) -> Option<String> {
        let strokes = std::mem::take(&mut self.strokes);
        (strokes > 0).then(|| format!("tattoo: {strokes} strokes"))
    }
}

/// Diagnostic builds: one line per run with the voices that started during it and the level of the one that was followed.
mod log {
    use std::fmt::Write;

    use super::super::measure::ON;
    use super::*;

    /// Lowest level of a listed voice, number of listed voices, and the interval between two levels (frames).
    const LISTED: f32 = 0.02;
    const MOST: usize = 16;
    const EVERY: u64 = 1536;

    #[derive(Default)]
    pub(super) struct Course {
        voices: Vec<Begun>,
        strokes: String,
        levels: String,
        next: u64,
    }

    impl Course {
        pub(super) fn voice(&mut self, voice: Begun) {
            if ON && self.voices.len() < 400 {
                self.voices.push(voice);
            }
        }

        /// A stroke starts this long after the script event (frames).
        pub(super) fn stroke(&mut self, after: u64) {
            if ON {
                let _ = write!(self.strokes, " {}", after / 48);
            }
        }

        pub(super) fn level(&mut self, after: u64, level: f32) {
            if ON && after >= self.next {
                self.next = after + EVERY;
                let _ = write!(self.levels, " {:.0}", 1000.0 * level);
            }
        }

        pub(super) fn tells(&mut self, since: u64, arm: Arm, machine: Option<Begun>) {
            if !ON {
                return;
            }
            let ms = |at: u64| (at as i64 - since as i64) / 48;
            let voices: Vec<_> = self.voices.iter().filter(|v| v.loud() >= LISTED).take(MOST).map(|v| format!("{:+} ms {v}", ms(v.at))).collect();
            tracing::info!(
                "tattoo: machine stopped after {} ms, arm {arm:?}, strokes at{} ms; followed {}, its level every 32 ms (1/1000):{}; voices: {}",
                ms(RING.got()), self.strokes, machine.map_or("no voice".into(), |m| format!("{:+} ms {m}", ms(m.at))), self.levels, voices.join("; ")
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{felt, listen, tests::one};
    use super::*;

    /// Source numbers that no other test uses.
    const ID: u16 = 3470;
    const BUZZ: What = What::Bank(9001);
    const CLOTH: What = What::Bank(9002);
    /// Delay of the output after the mixer in these tests (s).
    const LAG: f32 = 2.0 * FRAME as f32 / RATE;

    /// Voices of the title: bank, start (s after the script event), and level at this time after its start (s; None: it is over).
    type Voice<'a> = (What, f32, &'a dyn Fn(f32) -> Option<f32>);

    /// The output from the script event on, for a machine that runs for `lasts` seconds.
    fn output(arm: Arm, lasts: f32, voices: &[Voice], strength: f32) -> Vec<[f32; 2]> {
        let _one = one();
        stops();
        visits(true);
        (0..8).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
        let (mut tattoo, mut all) = (Tattoo::new(77), vec![]);
        const LEAD: usize = 40;
        for n in 0..LEAD + ((lasts + 0.6) * RATE) as usize / FRAME {
            let now = (n as f32 - LEAD as f32) * FRAME as f32 / RATE;
            if n == LEAD {
                starts(arm);
            }
            if now >= lasts {
                stops();
            }
            // The mix always contains other voices.
            listen::heard_in_tests(ID + 20, What::Bank(1), 0, 0.03, RING.got());
            for (id, (what, start, level)) in (ID..).zip(voices) {
                if now >= *start && let Some(level) = level(now - start) {
                    listen::heard_in_tests(id, *what, 1, level, RING.got());
                }
            }
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            listen::frame();
            let mut block = [[0.0; 2]; FRAME];
            tattoo.hears(RING.got() - 3 * FRAME as u64, FRAME, strength);
            block.chunks_mut(128).for_each(|piece| _ = tattoo.add(piece));
            if n >= LEAD {
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
            }
        }
        visits(false);
        all
    }

    fn hand(of: &[[f32; 2]], i: usize) -> Vec<f32> {
        of.iter().map(|x| x[i]).collect()
    }

    /// Start and end of each stroke, and the starts of its grains (s after the script event). A new grain starts after 4 ms of silence,
    /// a new stroke after 100 ms.
    fn strokes(of: &[[f32; 2]]) -> Vec<(f32, f32, Vec<f32>)> {
        let (mut all, mut last): (Vec<(f32, f32, Vec<f32>)>, i64) = (vec![], -99_999);
        for i in (0..of.len()).filter(|&i| of[i][0].abs().max(of[i][1].abs()) > 0.004) {
            let (gap, at) = (i as i64 - last, i as f32 / RATE - LAG);
            if gap > 4800 {
                all.push((at, at, vec![]));
            }
            let stroke = all.last_mut().unwrap();
            if gap > 192 {
                stroke.2.push(at);
            }
            (stroke.1, last) = (at, i as i64);
        }
        all
    }

    /// A machine that is audible without interruption.
    fn steady(t: f32) -> Option<f32> {
        (t < 1.5).then_some(0.2 + 0.05 * (40.0 * t).sin())
    }

    #[test]
    fn short_strokes_of_single_grains_while_the_machine_runs() {
        assert_eq!((VISIT, MACHINE), (0x43D7_60CB, 0x5994_C97F));
        for (arm, voices) in [(Left, &[(BUZZ, 0.050, &steady as &dyn Fn(f32) -> Option<f32>)][..]), (Right, &[])] {
            let of = output(arm, 1.56, voices, 1.0);
            let is = strokes(&of);
            println!("{arm:?}: {:.2?}", is.iter().map(|s| (s.0, s.1 - s.0, s.2.len())).collect::<Vec<_>>());
            assert!((2..=4).contains(&is.len()) && (0.040..0.060).contains(&is[0].0) && is[is.len() - 1].1 < 1.60, "{is:.3?}");
            for (from, to, grains) in &is[..is.len() - 1] {
                assert!((0.10..0.22).contains(&(to - from)) && (4..=11).contains(&grains.len()), "{is:.3?}");
                // Uneven, at no more than 50 per second: no tone.
                let gaps: Vec<f32> = grains.windows(2).skip(1).map(|g| g[1] - g[0]).collect();
                assert!(gaps.iter().all(|gap| (0.018..0.045).contains(gap)), "{gaps:.4?}");
            }
            assert!(is.windows(2).all(|two| (0.28..0.50).contains(&(two[1].0 - two[0].1))), "{is:.3?}");
            let level = |i: usize, from: f32, to: f32| felt::over(&hand(&of[((from + LAG) * RATE) as usize..((to + LAG) * RATE) as usize], i));
            let (near, far) = if arm == Left { (0, 1) } else { (1, 0) };
            // The first grain is the strongest; the others are even.
            let [first, others] = [level(near, is[0].0 - 0.002, is[0].0 + 0.030), level(near, is[1].0 - 0.002, is[1].1 + 0.010)];
            println!("{first:.1} and {others:.1} dB, in the other hand {:.1}", level(far, is[1].0 - 0.002, is[1].1 + 0.010));
            assert!((31.5..34.5).contains(&first) && (26.5..30.0).contains(&others) && (4.5..7.5).contains(&(others - level(far, is[1].0 - 0.002, is[1].1 + 0.010))));
        }
    }

    /// The machine is lifted twice, once in the same voice and once with a new one; and a louder short voice starts with it.
    #[test]
    fn strokes_follow_the_sound_of_the_machine() {
        let bursts = |t: f32| match t {
            t if t < 0.30 => Some(0.2),
            t if t < 0.72 => Some(0.004),
            t if t < 1.10 => Some(0.2),
            _ => None,
        };
        let voices: [Voice; 3] = [(BUZZ, 0.040, &bursts), (BUZZ, 1.340, &|t| (t < 0.5).then_some(0.2)), (CLOTH, 0.045, &|t| (t < 0.08).then_some(0.3))];
        let is = strokes(&output(Neither, 2.0, &voices, 1.0));
        println!("{:.2?}", is.iter().map(|s| (s.0, s.1)).collect::<Vec<_>>());
        let audible = |from: f32, to: f32| [(0.03, 0.36), (0.74, 1.16), (1.32, 1.86)].iter().any(|a| from >= a.0 && to <= a.1);
        assert!(is.iter().all(|s| audible(s.0, s.1)), "{is:.2?}");
        // The second burst starts a stroke at once.
        assert!((0.75..0.79).contains(&is[1].0) && is.iter().any(|s| (1.33..1.40).contains(&s.0)), "{is:.2?}");
    }

    /// The visit is left while the machine runs.
    #[test]
    fn it_stops_at_once() {
        for lasts in [0.10, 0.15, 0.60] {
            let is = strokes(&output(Left, lasts, &[(BUZZ, 0.050, &steady)], 1.0));
            assert!(is.last().unwrap().1 < lasts + 0.035, "{lasts}: {is:.2?}");
        }
        // The end is not reported: no strokes after six seconds.
        assert!(strokes(&output(Left, 8.0, &[], 1.0)).last().unwrap().1 < 6.3);
    }

    #[test]
    fn the_strength_applies() {
        let top = |of: &[[f32; 2]]| of.iter().flatten().fold(0.0f32, |top, x| top.max(x.abs()));
        let [whole, half, none] = [1.0, 0.5, 0.0].map(|strength| top(&output(Neither, 1.56, &[(BUZZ, 0.050, &steady)], strength)));
        assert!((half / whole - 0.5).abs() < 0.02 && none == 0.0, "{whole} {half} {none}");
        // Both hands alike if no arm is worked on.
        let of = output(Neither, 1.56, &[], 1.0);
        assert_eq!(hand(&of, 0), hand(&of, 1));
    }
}
