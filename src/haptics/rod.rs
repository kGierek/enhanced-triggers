//! A telescopic fishing rod that is unfolded or folded in the hands, and a landed fish that is thrown back into the water.
//!
//! The left hand pulls the tip of the rod out or pushes it in, the right one holds the grip. Each section that locks is one
//! dry tick, mainly in the left hand; the stop of the unfolded rod and the snap of the folded one reach both. The times are
//! those of the knocks in the title's sound ([`UNFOLDS`], [`FOLDS`]), counted from its first click in the time of the game.
//! That click is recognized by the title's own voice for the pad ([`CLICKS`]); without it, the times are counted from the
//! beginning of the state ([`FIRST`]). Friction between the ticks has no haptics: the title's own voices of it are muted.
//!
//! A fish that is thrown back hits the water 2.3 to 2.5 s after the last state of the interaction with it has begun
//! (measured). The title's sound of it ([`WATER`]) is several times louder than that of the water around, and marks the
//! moment of the splash. A fish that is kept has no such sound, and no effect.
//!
//! src/fishing.rs reports the states. The rest of fishing is in fishing.rs.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use super::grain::{self, Grains, Shape::*};
use super::heard::{self, What};
use super::kinds::Kind;
use super::listen::{Begun, Tap};
use super::rain::{RATE, mix};
use super::{RING, ahead, measure, scenes};

/// What the player does with the rod or with a landed fish, by the title's state of the interaction.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Does {
    Nothing,
    /// Pulls out or pushes in the sections of the rod.
    Unfolds,
    Folds,
    /// Takes the rod from its stand or puts it away: the title's sounds go on, and are only listed in diagnostic builds.
    Moves,
    /// Lets go of a landed fish.
    Returns,
}
use Does::*;

/// Whether this module is active: on foot, with the option on.
static LISTENS: AtomicBool = AtomicBool::new(false);
/// Whether the rod is in the player's hand.
static HELD: AtomicBool = AtomicBool::new(false);
/// What the player does ([`Does`], bits 0 to 7), and when it began (frames of the title's mixer, from bit 8 on).
static STATE: AtomicU64 = AtomicU64::new(0);
/// Position from which on the title's voices for the pad are muted (0: they are not).
static SILENT: AtomicU64 = AtomicU64::new(0);
/// When the last fish was let go of (0: it has reached the water), and its size, 0 to 1 (`f32` bits).
static RETURNS: AtomicU64 = AtomicU64::new(0);
static SIZE: AtomicU32 = AtomicU32::new(0);
/// Speed of the game's time (`f32` bits).
static PACE: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

pub(crate) fn listens() -> bool {
    LISTENS.load(Relaxed)
}

/// Called by the script in each frame. `held`: whether the rod is in the player's hand; `clock`: time of the game (ms; 0: not
/// known).
pub(crate) fn does(what: Does, held: bool, clock: u32) {
    /// The last frame: its position and the time of the game.
    static LAST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    let at = RING.got().max(1);
    let [then, was] = LAST.each_ref().map(|x| x.load(Relaxed));
    let passed = at.saturating_sub(then) as f32 / 48.0;
    // The mixer advances in steps of 5 ms.
    if passed >= 40.0 || then == 0 {
        if passed < 500.0 && was != 0 && clock != 0 {
            PACE.store((u64::from(clock).saturating_sub(was) as f32 / passed).clamp(0.0, 1.5).to_bits(), Relaxed);
        }
        LAST.iter().zip([at, clock.into()]).for_each(|(to, x)| to.store(x, Relaxed));
    }
    HELD.store(held, Relaxed);
    if STATE.load(Relaxed) & 0xFF == what as u64 {
        return;
    }
    STATE.store(what as u64 | at << 8, Relaxed);
    SILENT.store(match what { Unfolds => at, Folds => at + frames(FIRST[1] + CLICKS_FOR), _ => 0 }, Relaxed);
    if what == Returns {
        // This state is over before the fish reaches the water.
        RETURNS.store(at, Relaxed);
    }
}

/// A fish of this size has been landed.
pub(crate) fn landed(size: f32) {
    SIZE.store(size.clamp(0.0, 1.0).to_bits(), Relaxed);
}

/// Whether a sound of the title for the pad that begins now is muted: replaced by the ticks, or friction between them.
pub(super) fn muted(kind: Kind) -> bool {
    let from = SILENT.load(Relaxed);
    from != 0 && RING.got() >= from && matches!(kind, Kind::Other | Kind::Handling)
}

/// For ahead.rs: whether this sound is analysed.
pub(super) fn wants(what: What) -> bool {
    what == What::Bank(WATER) && listens() && falls(RING.got())
}

/// Whether a fish that is thrown back can reach the water at this position.
fn falls(at: u64) -> bool {
    let since = RETURNS.load(Relaxed);
    since != 0 && (since..since + FALLS).contains(&at)
}

const fn frames(seconds: f32) -> u64 {
    (seconds * RATE) as u64
}

/// The first click after the beginning of the state, as unfolded and as folded (s, measured): usual time, and range in which the
/// title's voice of it is expected. Its minimum loudness as mixed: it has 0.06 to 0.08, the friction less than 0.01.
const FIRST: [f32; 2] = [0.315, 0.380];
const WITHIN: [[f32; 2]; 2] = [[0.15, 0.45], [0.22, 0.52]];
const CLICKS: f32 = 0.025;
/// The title's own two clicks at the beginning of a folding are not muted: their time after the first one (s).
const CLICKS_FOR: f32 = 0.20;

/// A step of the rod: the left hand takes the tip, a section locks, the rod is unfolded, it is folded.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Takes,
    Locks,
    Opens,
    Shuts,
}
use Step::*;
/// Time after the first click (s), frequency (Hz) and kind of each step. The sections become thinner towards the tip: the pitch
/// rises as the rod is unfolded and falls as it is folded.
const UNFOLDS: [(f32, f32, Step); 8] =
    [(0.0, 208.0, Takes), (0.012, 230.0, Takes), (0.367, 182.0, Locks), (0.422, 193.0, Locks), (0.472, 205.0, Locks), (0.517, 217.0, Locks), (0.557, 230.0, Locks), (0.587, 204.0, Opens)];
const FOLDS: [(f32, f32, Step); 7] =
    [(0.292, 230.0, Locks), (0.309, 224.0, Locks), (0.372, 214.0, Locks), (0.427, 203.0, Locks), (0.472, 193.0, Locks), (0.507, 183.0, Locks), (0.540, 216.0, Shuts)];

/// Per [`Step`]: level of the click at 200 Hz; relative frequency and level of the low-frequency pulse 3 ms behind it; and level
/// in the right hand relative to the left one. Above the perception threshold: 30 dB for both clicks together and for a
/// section, 34 and 36 dB for the stop and the snap.
const STEPS: [(f32, (f32, f32), f32); 4] = [(0.185, (0.55, 0.20), 0.53), (0.31, (0.55, 0.28), 0.53), (0.48, (0.48, 0.55), 1.0), (0.60, (0.50, 0.55), 1.0)];
const BELOW: f32 = 0.003;
/// Frequency (Hz) for which these levels apply. They grow with it, as the hand is less sensitive to higher ones.
const EVEN: f32 = 200.0;
/// Random variation of levels and frequencies.
const UNLIKE: f32 = 0.05;

/// Bank with the splash of a fish; time within which one that is thrown back reaches the water (frames: 4.5 s); and the minimum
/// loudness of that sound: it has 0.096 to 0.104, the water around up to 0.037.
const WATER: u32 = 50;
const FALLS: u64 = 216_000;
const SPLASHES: f32 = 0.055;
/// The splash of the smallest and of the largest fish, 35 and 38 dB: level and frequency (Hz) of the slap; relative level and
/// frequency (Hz) of the pulse of the displaced water, and its delay (s). Then drops fall back: delay (s) and relative level of
/// each, the variation of the delay (s), and the range of their frequencies (Hz).
const SLAP: [(f32, f32); 2] = [(0.47, 170.0), (0.62, 138.0)];
const BODY: ([(f32, f32); 2], f32) = ([(0.45, 90.0), (0.80, 68.0)], 0.005);
const DROPS: ([(f32, f32); 3], f32, [f32; 2]) = ([(0.034, 0.40), (0.058, 0.30), (0.085, 0.20)], 0.010, [200.0, 265.0]);

/// The rod is being unfolded or folded.
struct Course {
    folds: bool,
    /// Beginning of the state.
    began: u64,
    /// Time since the first click at the start of the next block, as mixed (s, in the time of the game). None: it has not come yet.
    time: Option<f32>,
    /// Number of steps that have been played.
    n: usize,
}

/// Generates the haptics. Used on the sound thread.
pub(super) struct Rod {
    grains: Grains,
    /// The title's voices for the pad, and those that may be the first click.
    pad: heard::Reader,
    clicks: Vec<heard::Begun>,
    /// Its sounds, for the splash.
    sounds: ahead::Reader,
    course: Option<Course>,
    /// For the log: number of times that the rod was unfolded and folded, how many of them had no click of the title, and number of
    /// splashes.
    came: [u32; 4],
    log: Log,
}

impl Rod {
    pub(super) fn new(seed: u64) -> Self {
        LISTENS.store(false, Relaxed);
        Self { grains: Grains::new(seed), pad: heard::Reader::new(), clicks: Vec::with_capacity(8), sounds: ahead::Reader::new(), course: None, came: [0; 4], log: Log::NEW }
    }

    /// Called before each block, whose first sample is frame `from` of the title's mixer and which has `block` frames.
    /// `strong`: the configured strength; 0 if the option is off, in a cutscene and in a vehicle.
    pub(super) fn hears(&mut self, from: u64, block: usize, strong: f32) {
        let on = strong > 0.0;
        if LISTENS.swap(on, Relaxed) != on || !on {
            (self.pad, self.sounds, self.course) = (heard::Reader::new(), ahead::Reader::new(), None);
            if !on {
                [&STATE, &SILENT, &RETURNS].iter().for_each(|x| x.store(0, Relaxed));
                return;
            }
        }
        self.returns(from, block, strong);
        let state = STATE.load(Relaxed);
        let (what, began) = (state & 0xFF, state >> 8);
        // A folding that is cancelled ends at once.
        self.course = self.course.take().filter(|c| c.began == began);
        if self.course.is_none() && began != 0 && (what == Unfolds as u64 || what == Folds as u64) {
            let folds = what == Folds as u64;
            self.course = Some(Course { folds, began, time: None, n: 0 });
            self.came[usize::from(folds)] += 1;
            self.clicks.clear();
        }
        self.steps(from, block, strong);
        if measure::ON {
            self.log.sounds();
        }
    }

    /// Plays the steps of the rod that are due in this block.
    fn steps(&mut self, from: u64, block: usize, strong: f32) {
        let Some(mut c) = self.course.take() else {
            self.pad = heard::Reader::new();
            return;
        };
        let pace = f32::from_bits(PACE.load(Relaxed));
        if c.time.is_none() {
            let [first, last] = WITHIN[usize::from(c.folds)].map(|t| c.began + frames(t / pace.max(0.1)));
            let near = |b: &heard::Begun| (first..last).contains(&b.at) && matches!(b.kind, Kind::Other | Kind::Handling);
            let room = self.clicks.capacity() - self.clicks.len();
            self.clicks.extend(self.pad.by_ref().filter(near).take(room));
            let click = self.clicks.iter().find(|b| b.loud().into_iter().any(|loud| loud >= CLICKS)).map(heard::Begun::grew);
            let since = |at: u64| (from as f32 - at as f32) / RATE * pace;
            c.time = if let Some(at) = click {
                if c.folds {
                    SILENT.store(at + frames(CLICKS_FOR), Relaxed);
                }
                Some(since(at))
            } else if from >= last {
                self.came[2] += 1;
                Some(since(c.began) - FIRST[usize::from(c.folds)])
            } else {
                None
            };
            if let (true, Some(time)) = (measure::ON, c.time) {
                tracing::info!("TEST rod: the first click {:.0} ms after the state, {}", 1000.0 * ((from.saturating_sub(c.began)) as f32 / RATE - time / pace.max(0.1)), if click.is_some() { "by the title's voice" } else { "not heard" });
            }
        }
        if let Some(time) = &mut c.time {
            let (steps, sooner, long) = (if c.folds { &FOLDS[..] } else { &UNFOLDS[..] }, scenes::sooner() as f32 / RATE, block as f32 / RATE);
            while let Some(&(at, hz, step)) = steps.get(c.n).filter(|_| pace > 0.05) {
                let after = (at - *time) / pace - sooner;
                if after >= long {
                    break;
                }
                // The first clicks are only known once they are heard, and are omitted if they are not.
                if step != Takes || after > -0.12 {
                    self.step(after.max(0.0), hz, step, strong);
                }
                c.n += 1;
            }
            *time += long * pace;
        }
        self.course = Some(c);
    }

    /// Schedules a step in `after` seconds.
    fn step(&mut self, after: f32, hz: f32, step: Step, strong: f32) {
        let (level, (lower, part), right) = STEPS[step as usize];
        let (level, hz) = (level * hz / EVEN * self.grains.unlike(UNLIKE) * strong, hz * self.grains.unlike(UNLIKE));
        self.grains.strike(after, (hz, Crisp, level), (lower * hz, Round, part * level), BELOW, -grain::side(right));
    }

    /// The splash of a fish that is thrown back.
    fn returns(&mut self, from: u64, block: usize, strong: f32) {
        let sooner = scenes::sooner();
        for told in self.sounds.by_ref().filter(|t| t.what == What::Bank(WATER)) {
            let Some(gains) = ahead::gains(told.id, told.run, told.at) else { continue };
            let mut looks = told.looks[..told.n.min(told.looks.len())].iter().enumerate().map(|(i, look)| (told.at + (i as f32 * told.step) as u64, gains[0].max(gains[1]) * look.top));
            let Some((at, _)) = looks.find(|(at, loud)| *loud >= SPLASHES && falls(*at)) else { continue };
            let since = RETURNS.swap(0, Relaxed);
            let size = f32::from_bits(SIZE.load(Relaxed));
            let of = |ends: [(f32, f32); 2]| (mix([ends[0].0, ends[1].0], size), mix([ends[0].1, ends[1].1], size));
            let ((level, slap), (part, body)) = (of(SLAP), of(BODY.0));
            let g = &mut self.grains;
            let (after, level, hz) = (at.saturating_sub(from + sooner) as f32 / RATE, level * g.unlike(UNLIKE) * strong, g.unlike(UNLIKE));
            g.strike(after, (slap * hz, Crisp, level), (body * hz, Round, part * level), BODY.1, 0.0);
            let (drops, apart, pitch) = DROPS;
            for (delay, part) in drops {
                let [when, hz, side] = [0; 3].map(|_| g.dice.roll());
                g.hit(after + delay + apart * (2.0 * when - 1.0), mix(pitch, hz), Crisp, part * level, side - 0.5);
            }
            self.came[3] += 1;
            if measure::ON {
                tracing::info!("TEST rod: a fish of size {size:.2} hits the water {:.2} s after it was let go, felt {:.0} ms later", at.saturating_sub(since) as f32 / RATE, after * 1000.0 + block as f32 / 48.0);
            }
        }
    }

    /// Adds the haptics to a part of the block and returns the highest level that is due soon (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.grains.blend(to);
        self.grains.soon(super::order::AHEAD) / super::LOUDER
    }

    /// Statistics since the last call. None: nothing was generated.
    pub(super) fn told(&mut self) -> Option<String> {
        let came = std::mem::take(&mut self.came);
        (came != [0; 4]).then(|| format!("rod: unfolded {}x, folded {}x, {} of them without a click of the title; {} fish thrown back", came[0], came[1], came[2], came[3]))
    }
}

/// Diagnostic builds: lists the title's sounds while the rod is unfolded, folded, taken from its stand or put away.
struct Log {
    /// The sounds, the beginning of the observation and its end (frames of the ring).
    all: Option<(Tap, u64, u64)>,
    begun: Vec<Begun>,
    /// Lines that are written at the end, if the rod is involved: other objects are picked up in the same state.
    lines: Vec<String>,
    is_rod: bool,
    held: bool,
    /// Last state that was observed.
    state: u64,
    times: u32,
}
/// Number of times that are listed; duration without a change of the weapon, and after one (frames: 4 s and 0.6 s); time after
/// which a sound is reported, as its loudness is known by then; and its minimum loudness.
const TIMES: u32 = 12;
const LONGEST: u64 = 192_000;
const STILL: u64 = 28_800;
const KNOWN: u64 = 9600;
const AUDIBLE: f32 = 0.004;

impl Log {
    const NEW: Self = Self { all: None, begun: Vec::new(), lines: Vec::new(), is_rod: false, held: false, state: 0, times: 0 };

    fn sounds(&mut self) {
        let (now, state, held) = (RING.got(), STATE.load(Relaxed), HELD.load(Relaxed));
        let changes = std::mem::replace(&mut self.held, held) != held;
        let what = state & 0xFF;
        let begins = std::mem::replace(&mut self.state, state) != state && [Unfolds, Folds, Moves].iter().any(|d| *d as u64 == what);
        if self.all.is_none() && self.times < TIMES && (begins || changes) {
            (self.all, self.is_rod) = (Some((Tap::all(), if begins { state >> 8 } else { now }, now + LONGEST)), begins && what != Moves as u64);
            self.lines = vec![if !begins { "a change of the weapon" } else if what == Moves as u64 { "it is taken or put away" } else if what == Folds as u64 { "it is folded" } else { "it is unfolded" }.into()];
        }
        let Some((tap, since, until)) = &mut self.all else { return };
        let after = |at: u64| (at as f32 - *since as f32) / 48.0;
        if changes {
            self.lines.push(format!("{:+.0} ms: {} the hand", after(now), if held { "in" } else { "out of" }));
            (self.is_rod, *until) = (true, now + STILL);
        }
        self.begun.extend(tap.by_ref().filter(|b| !b.already));
        let over = now > *until;
        for i in (0..self.begun.len()).rev() {
            if over || now.saturating_sub(self.begun[i].at) >= KNOWN {
                let b = self.begun.swap_remove(i);
                if b.loud() >= AUDIBLE {
                    self.lines.push(format!("{:+.0} ms: {b}", after(b.at)));
                }
            }
        }
        if over {
            self.all = None;
            let lines = std::mem::take(&mut self.lines);
            if self.is_rod {
                self.times += 1;
                lines.iter().for_each(|line| tracing::info!("TEST rod, time {} of {TIMES}: {line}", self.times));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::tests::{Player, title};
    use super::super::things::tests::{THINGS, sound};
    use super::super::{FRAME, LOUDER, felt, latency};
    use super::*;

    /// First number of the title's sources in these tests; no other test uses it.
    const ID: u16 = 3380;
    /// Bank of the rod's voices for the pad.
    const RODS: u32 = 792;

    /// The generated signal for so many seconds. `pad`: voices of the title for the pad: when each begins (s), its loudness and its
    /// kind; `sounds`: sounds that are analysed: when each begins (s), its wave and its gain. `script` is called before each frame of
    /// the mixer with the time (s) and returns what the player does and the time of the game (s).
    fn plays(pad: &[(f32, f32, Kind)], sounds: Vec<(f32, Vec<f32>, f32)>, seconds: f32, strong: f32, mut script: impl FnMut(f32) -> (Does, f32)) -> (Vec<[f32; 2]>, [u32; 4]) {
        let _title = title();
        latency::reset(60.0);
        does(Nothing, false, 0);
        [&STATE, &SILENT, &RETURNS].iter().for_each(|x| x.store(0, Relaxed));
        let mut rod = Rod::new(7);
        for _ in 0..40 {
            ahead::frame([0, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
        }
        let mut sounds: Vec<_> = sounds.into_iter().enumerate().map(|(i, (at, wave, gain))| (at, Player::one(60 + i as u16, What::Bank(WATER), wave), gain)).collect();
        let (from, mut fed, mut all) = (RING.got(), RING.got(), Vec::new());
        rod.hears(from, 0, strong);
        while RING.got() < from + frames(seconds) {
            let at = RING.got();
            let t = (at - from) as f32 / RATE;
            let (what, clock) = script(t);
            does(what, true, 5000 + (1000.0 * clock) as u32);
            for (i, (begins, loud, kind)) in (0..).zip(pad) {
                if (*begins..*begins + FRAME as f32 / RATE).contains(&t) {
                    heard::plays(ID + i, What::Bank(RODS), (1000.0 * t) as u32, [*loud; 2], at, || (*kind, 3000.0));
                }
            }
            for (begins, player, gain) in &mut sounds {
                if t >= *begins {
                    player.frame([*gain; 2]);
                }
            }
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            // The sound's thread is 9 ms behind the mixer.
            while fed + 480 + 432 <= at + FRAME as u64 {
                let mut block = [[0.0; 2]; 480];
                rod.hears(fed, 480, strong);
                rod.add(&mut block);
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
                fed += 480;
            }
        }
        ahead::frame([0, 0, 0], true);
        let came = rod.came;
        rod.hears(fed, 480, 0.0);
        assert!(!listens() && !wants(What::Bank(WATER)) && !muted(Kind::Other));
        (all, came)
    }

    fn hand(of: &[[f32; 2]], i: usize) -> Vec<f32> {
        of.iter().map(|x| x[i]).collect()
    }

    /// The steps in the left hand: when each begins (s after the beginning of the output), and its strength in both hands (dB above
    /// the perception threshold).
    fn steps(of: &[[f32; 2]]) -> Vec<(f32, [f32; 2])> {
        let mut all: Vec<(f32, [f32; 2])> = Vec::new();
        let (left, right) = (hand(of, 0), hand(of, 1));
        let mut quiet = 0;
        for i in 0..of.len() {
            // The grains of a step follow each other without a pause.
            if left[i].abs() > 0.004 {
                if quiet > 150 || all.is_empty() {
                    all.push((i as f32 / RATE, [0.0; 2]));
                }
                quiet = 0;
            } else {
                quiet += 1;
            }
        }
        for n in 0..all.len() {
            let from = (all[n].0 * RATE) as usize;
            let to = all.get(n + 1).map_or(of.len(), |next| (next.0 * RATE) as usize);
            all[n].1 = [&left, &right].map(|x| felt::over(&x[from..to]));
        }
        all
    }

    /// Time by which an effect precedes the frame of the mixer in which its sound is (s): the output takes longer than the title's
    /// sound.
    const SOONER: f32 = 0.040;

    /// Each section is one tick in the left hand, 5 to 6 dB weaker in the right one, at the moment of its knock. The stop of the rod
    /// reaches both hands and is the strongest.
    #[test]
    fn each_section_of_the_rod_is_a_tick() {
        for (folds, first, last) in [(false, 0.29, 34.0), (true, 0.41, 36.0)] {
            let what = if folds { Folds } else { Unfolds };
            // The first click, the friction, and a click that the title has for the end.
            let pad = [(0.1 + first, 0.07, Kind::Other), (0.1 + first + 0.13, 0.008, Kind::Other), (0.1 + first + 0.56, 0.06, Kind::Handling)];
            let (all, came) = plays(&pad, vec![], 1.5, 1.0, |t| (if t < 0.1 { Nothing } else { what }, t));
            let is = steps(&all);
            println!("{what:?}: {is:.3?}");
            // Two that are less than 20 ms apart are perceived as one.
            let list: Vec<_> = if folds { &FOLDS[..] } else { &UNFOLDS[..] }.iter().enumerate().filter(|(i, _)| *i != 1).map(|(_, step)| *step).collect();
            assert_eq!((is.len(), came), (list.len(), [u32::from(!folds), u32::from(folds), 0, 0]), "{is:.3?}");
            for ((at, [left, right]), (meant, _, step)) in is.iter().zip(&list) {
                // The first click of the title is only known once it is heard.
                let meant = 0.1 + first + if *step == Takes { 0.0 } else { meant - SOONER };
                assert!((at - meant).abs() < 0.016, "{step:?} at {at} s, not {meant}");
                let (over, apart) = match step { Takes => (29.0..32.0, 4.5..6.5), Locks => (28.5..33.0, 4.5..6.5), _ => (last - 1.0..last + 1.0, -0.1..0.1) };
                assert!(over.contains(left) && apart.contains(&(left - right)), "{step:?}: {left} and {right} dB");
            }
        }
    }

    /// Without a click of the title the state gives the time; in slow motion all of it takes longer; a rod that is no longer folded
    /// has no further ticks.
    #[test]
    fn it_follows_the_time_of_the_game() {
        let begins = |pad: &[(f32, f32, Kind)], pace: f32, until: f32| {
            let (all, came) = plays(pad, vec![], 3.0, 1.0, |t| (if (0.1..until).contains(&t) { Folds } else { Nothing }, pace * t));
            (steps(&all).iter().map(|s| s.0).collect::<Vec<_>>(), came[2])
        };
        let (at, without) = begins(&[], 1.0, 2.0);
        assert!(at.len() == 6 && without == 1 && (at[0] - (0.1 + FIRST[1] + FOLDS[0].0 - SOONER)).abs() < 0.016, "{at:.3?}");
        // A step of the player and a faint sound are no clicks.
        assert_eq!(begins(&[(0.45, 0.2, Kind::Steps), (0.47, 0.01, Kind::Other)], 1.0, 2.0).0, at);
        let (slow, _) = begins(&[(0.9, 0.07, Kind::Other)], 0.5, 3.0);
        assert!(slow.len() == 7 && (slow[6] - slow[2] - 2.0 * (FOLDS[6].0 - FOLDS[2].0)).abs() < 0.02 && (slow[0] - (0.9 + 2.0 * FOLDS[0].0 - SOONER)).abs() < 0.03, "{slow:.3?}");
        assert_eq!(begins(&[], 1.0, 0.83).0.len(), 2);
        assert_eq!(begins(&[], 1.0, 0.4).0, []);
    }

    /// As the rod is unfolded, the title's voices for the pad are muted; as it is folded, not its two clicks at the beginning. Steps
    /// of the player go on.
    #[test]
    fn the_friction_of_the_rod_is_muted() {
        for (what, from) in [(Unfolds, 0.1), (Folds, 0.4 + CLICKS_FOR)] {
            let mut heard = Vec::new();
            plays(&[(0.4, 0.07, Kind::Other)], vec![], 1.2, 1.0, |t| {
                heard.push((t, [Kind::Other, Kind::Handling, Kind::Steps].map(muted)));
                (if (0.1..1.0).contains(&t) { what } else { Nothing }, t)
            });
            for (t, is) in heard.into_iter().filter(|(t, _)| (t - from).abs() > 0.02 && (t - 1.0).abs() > 0.02) {
                assert_eq!(is, [(from..1.0).contains(&t), (from..1.0).contains(&t), false], "{what:?}: {t}");
            }
        }
        assert_eq!(plays(&[], vec![], 1.2, 0.0, |t| (Folds, t)).1, [0; 4], "off");
    }

    /// A fish that is thrown back: one splash with the title's sound of it, 35 dB for the smallest and 38 dB for the largest one,
    /// over within 110 ms. The water around has no effect, nor does a fish that is kept.
    #[test]
    fn a_fish_splashes_as_it_hits_the_water() {
        let splash = || sound(0.5, |t, d| THINGS[3].1(t, d));
        let lets_go = |t: f32| (if (0.1..1.8).contains(&t) { Returns } else { Nothing }, t);
        let mut felt = vec![];
        for size in [0.0, 1.0] {
            landed(size);
            let (all, came) = plays(&[], vec![(0.4, splash(), 0.03), (2.5, splash(), 0.1), (2.9, splash(), 0.1)], 3.4, 1.0, lets_go);
            let [from, to] = [all.iter().position(|x| *x != [0.0; 2]), all.iter().rposition(|x| *x != [0.0; 2])].map(|i| i.unwrap() as f32 / RATE);
            // The beginning of a sound is only known as it is mixed, 9 ms ahead of this output.
            assert!(came == [0, 0, 0, 1] && (from - 2.49).abs() < 0.008 && (0.05..0.11).contains(&(to - from)), "{came:?}, {from} to {to} s");
            felt.push([0, 1].map(|i| felt::over(&hand(&all, i))));
        }
        println!("{felt:.1?}");
        assert!(felt[0].iter().all(|x| (34.0..36.0).contains(x)) && felt[1].iter().all(|x| (37.0..39.0).contains(x)), "{felt:.1?}");
        // Kept; without a fish; and too late.
        assert_eq!(plays(&[], vec![], 3.0, 1.0, lets_go).1, [0; 4]);
        assert_eq!(plays(&[], vec![(0.5, splash(), 0.1)], 1.5, 1.0, |t| (Nothing, t)).1, [0; 4]);
        assert_eq!(plays(&[], vec![(4.8, splash(), 0.1)], 5.6, 1.0, lets_go).1, [0; 4]);
    }
}
