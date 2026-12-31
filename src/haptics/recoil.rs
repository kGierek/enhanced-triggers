//! Recoil of the player's gun in the grips. Each shot is one hard and short event in both hands, not a vibration:
//!
//! - It consists of blows of the drive (hammer.rs), in one of three styles ([`Shot::STYLES`]): two dry ones, or one that swings the shell of the
//!   controller and stops it, shorter or longer. The size of the gun determines how hard or how long they are ([`Size`]).
//! - After them the metal of the gun rings for less than a tenth of a second (metal.rs), with the sound that the previous rounds of the same gun
//!   had (bang.rs). In the first style the slide or the bolt that locks is a dry knock in the right hand.
//! - The rounds of a burst stay apart: between two of them there is silence.
//! - The other effects that come after the gunshots in the order of priority (order.rs) are silent around a shot ([`Recoil::hushes`]).
//! - The push of R2 with each round also moves the whole controller, and further than the actuators can, because the finger blocks the
//!   trigger. The title's own shot reaches the hands 120 ms after that push, as a separate event. Here both are synchronized ([`kick`]).
//!
//! "Backwards" means towards the person holding the controller, "forwards" away from them (push.rs).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::{AcqRel, Acquire, Relaxed, Release}};
use std::time::{Duration, Instant};

use super::echo::Echo;
use super::guns;
use super::hammer::{self, Blow, Hammers};
use super::metal::{Made, Metals, Ring};
use super::rain::{Dice, RATE};
use crate::feel::Bytes;
use crate::trigger::{Trigger, encode, group};

// ---- Timing ----------------------------------------------------------------

/// Microseconds since the first call.
pub(crate) fn micros() -> u64 {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    BEGAN.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1
}

/// Determines the output time of each audio frame. The blocks are rendered at irregular intervals, but the controller
/// plays them at a constant rate.
#[derive(Default)]
pub(super) struct Clock {
    /// Output time of the first frame (µs), estimated from all blocks so far; and the number of frames output since
    /// then.
    began: Option<f64>,
    frames: u64,
}

impl Clock {
    /// A larger deviation than this (µs) means that the stream was interrupted: the estimate starts again.
    const GAP: f64 = 30_000.0;

    /// Registers that a block of `frames` frames is output at `now`.
    pub(super) fn turn(&mut self, now: u64, frames: usize) {
        let is = now as f64 - Self::long(self.frames);
        self.began = Some(self.began.filter(|was| (is - was).abs() < Self::GAP).map_or(is, |was| was + 0.05 * (is - was)));
        self.frames += frames as u64;
    }

    /// Output time of the frame that comes `after` frames after the start of the last block; `block`: length of that
    /// block.
    pub(super) fn at(&self, after: i32, block: usize) -> u64 {
        (self.began.unwrap_or(0.0) + Self::long(self.frames - block as u64) + f64::from(after) * 1e6 / f64::from(RATE)).max(0.0) as u64
    }

    fn long(frames: u64) -> f64 {
        frames as f64 * 1e6 / f64::from(RATE)
    }
}

// ---- Synchronization of R2 and the shell -----------------------------------

/// Time from the start of the shell's movement (latency.rs) to the peak of a push (ms).
const HARDEST: f32 = 2.0;

/// Time from the output of the peak frame of a push to its peak in the hands (µs).
pub(crate) fn palm() -> u64 {
    ((super::latency::output_ms() + HARDEST) * 1000.0) as u64
}

/// The same for R2: time from the command to the movement (µs), used until it has been measured ([`Looks`]). The
/// sending thread runs every 5 ms, and the controller takes a few milliseconds more.
const FINGER: u64 = 14_000;
static R2: AtomicU64 = AtomicU64::new(FINGER);

pub(crate) fn finger() -> u64 {
    R2.load(Relaxed)
}

/// Times at which the triggers push for the next rounds (µs, see [`micros`]; 0: none), and the next slot to write.
static KICKS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static NEXT: AtomicU32 = AtomicU32::new(0);

/// Schedules the push of the triggers for a round whose peak frame is output at `given`, so that the triggers and the
/// shell move at the same moment. Returns the time of the command.
fn kick(given: u64) -> u64 {
    let at = (given + palm()).saturating_sub(R2.load(Relaxed));
    KICKS[NEXT.fetch_add(1, Relaxed) as usize % KICKS.len()].store(at, Relaxed);
    at
}

/// The position of R2 in the latest input reports, up to 1000 per second (lower 8 bits), and their time (µs).
static SAID: [AtomicU64; 512] = [const { AtomicU64::new(0) }; 512];
static SAYS: AtomicU64 = AtomicU64::new(0);
/// Input reports are stored until this time (µs).
static LISTENS: AtomicU64 = AtomicU64::new(0);

/// Called for each full input report of the controller in use, on the thread that reads it. `at`: offset of the button
/// bytes.
pub(crate) fn says(report: &[u8], at: usize) {
    let now = micros();
    if now < LISTENS.load(Relaxed) && let Some(&r2) = report.get(at - 2) {
        said(now, r2);
    }
}

fn said(now: u64, r2: u8) {
    let n = SAYS.load(Relaxed);
    SAID[n as usize % SAID.len()].store(now << 8 | u64::from(r2), Relaxed);
    SAYS.store(n + 1, Release);
}

/// Finds each push of R2 in the input reports, to measure its latency. That of the shell is measured with all effects (latency.rs): the
/// movements of several blows and of the rounds of a burst cannot be told apart.
#[derive(Default)]
struct Looks {
    /// Times of the commands of the pushes that are still to be evaluated (µs).
    waits: Vec<u64>,
    /// The latest measured latencies (µs), newest last.
    found: Vec<u64>,
}

impl Looks {
    /// Time after a command (µs) at which its push is evaluated. By then all of its reports have arrived, and it is known whether R2 was
    /// released in the meantime.
    const THERE: u64 = 210_000;
    /// Search window after the command (µs).
    const SPAN: [u64; 2] = [2_000, 48_000];
    /// R2 has to be pulled further than `PULLED` and to move out by at least `OUT` within 14 ms.
    const PULLED: u8 = 110;
    const OUT: u8 = 10;
    /// If R2 comes out to `HELD` or further within `HOLDS` (µs), the finger has released it, and its movement is not
    /// evaluated.
    const HELD: u8 = 60;
    const HOLDS: u64 = 150_000;
    /// Number of latest measurements that are kept for the median, and the minimum number required for a result.
    const KEPT: usize = 9;
    const ENOUGH: usize = 3;

    /// Registers a push with the command at `told`.
    fn add(&mut self, told: u64) {
        LISTENS.fetch_max(told + 2 * Self::THERE, Relaxed);
        if self.waits.len() < 16 {
            self.waits.push(told);
        }
    }

    fn step(&mut self, now: u64) {
        let Some(&told) = self.waits.first() else { return };
        if now < told + Self::THERE {
            return;
        }
        self.waits.remove(0);
        let all = SAYS.load(Acquire);
        let from = all.saturating_sub(SAID.len() as u64 - 16);
        let said: Vec<(u64, u8)> = (from..all).map(|n| SAID[n as usize % SAID.len()].load(Relaxed)).map(|x| (x >> 8, x as u8)).collect();
        let within = |[a, b]: [u64; 2]| said.iter().filter(move |s| (told + a..told + b).contains(&s.0));
        if !within([0, Self::HOLDS]).all(|s| s.1 > Self::HELD) {
            return;
        }
        // The last sample before the trigger moves out, with the finger still on it.
        let falls = |s: &&(u64, u8)| {
            let least = said.iter().filter(|t| (s.0..s.0 + 14_000).contains(&t.0)).map(|t| t.1).min().unwrap_or(s.1);
            s.1 > Self::PULLED && s.1 - least >= Self::OUT
        };
        if let Some(first) = within(Self::SPAN).find(falls) {
            let last = said.iter().filter(|t| (first.0..first.0 + 14_000).contains(&t.0) && first.1.saturating_sub(t.1) <= 3).map(|t| t.0).max().unwrap_or(first.0);
            self.found(last - told);
        }
    }

    fn found(&mut self, late: u64) {
        if self.found.len() == Self::KEPT {
            self.found.remove(0);
        }
        self.found.push(late);
        if self.found.len() >= Self::ENOUGH {
            let mut sorted = self.found.clone();
            sorted.sort_unstable();
            R2.store(sorted[sorted.len() / 2], Relaxed);
        }
    }

    /// Text for the log. None: nothing has been measured yet.
    fn told(&self) -> Option<String> {
        (self.found.len() >= Self::ENOUGH).then(|| format!("by the controller's reports R2 moves {:.0} ms after the request", R2.load(Relaxed) as f32 / 1000.0))
    }
}

// ---- The gun in hand -------------------------------------------------------

/// Classes of guns by their recoil.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum Gun {
    /// Automatic weapons: fast and light ones (submachine guns and automatic pistols), rifles, and heavy ones.
    Light,
    Rifle,
    Heavy,
    /// One round per pull: pistols and similar weapons, and the heavier classes.
    Single,
    Revolver,
    Shotgun,
    Sniper,
    Launcher,
    /// The sniper rifle with the largest calibre.
    Fifty,
}

/// Weapon hash of the Fairview FF-50.
const FF_50: u32 = 0xF6F0_83A9;

impl Gun {
    fn of(hash: u32, group: u32, fires_on: bool) -> Self {
        match (group, fires_on) {
            (group::PISTOL | group::SMG, true) => Self::Light,
            (group::RIFLE | group::REPEATER, true) => Self::Rifle,
            (_, true) => Self::Heavy,
            (group::REVOLVER, false) => Self::Revolver,
            (group::SHOTGUN, false) => Self::Shotgun,
            (group::SNIPER, false) if hash == FF_50 => Self::Fifty,
            (group::SNIPER, false) => Self::Sniper,
            // The speargun: a band that snaps, without a propellant.
            (group::LAUNCHER, false) if hash == crate::trigger::BULLHEAD => Self::Single,
            (group::LAUNCHER, false) => Self::Launcher,
            (_, false) => Self::Single,
        }
    }

    fn fires_on(self) -> bool {
        matches!(self, Self::Light | Self::Rifle | Self::Heavy)
    }

    fn at(n: u8) -> Self {
        [Self::Light, Self::Rifle, Self::Heavy, Self::Single, Self::Revolver, Self::Shotgun, Self::Sniper, Self::Launcher, Self::Fifty][usize::from(n).min(8)]
    }
}

/// A round, as detected by the script.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Round {
    /// Its number, as counted by [`WENT`].
    n: u64,
    /// Time of the round (µs, see [`micros`]).
    at: f64,
    hash: u32,
    gun: Gun,
    /// Kind of the gun, for its strength (guns.rs).
    kind: u8,
    /// Rounds per second while the trigger is held (0: one round per pull); and whether the gun is fired with R2.
    rate: u8,
    by_r2: bool,
}

/// The latest rounds, passed from the script to the audio thread, and the total number of rounds.
static ROUNDS: [[AtomicU64; 2]; 16] = [const { [const { AtomicU64::new(0) }; 2] }; 16];
static WENT: AtomicU64 = AtomicU64::new(0);

/// Called by the script in the frame in which the gun in hand fires a round.
pub(crate) fn round(hash: u32, group: u32, rate: Option<u8>, by_r2: bool) {
    let n = WENT.load(Relaxed);
    let about = u64::from(hash) | u64::from(Gun::of(hash, group, rate.is_some()) as u8) << 32 | u64::from(rate.unwrap_or(0)) << 40 | u64::from(by_r2) << 48 | u64::from(guns::kind(group)) << 56;
    ROUNDS[n as usize % ROUNDS.len()].iter().zip([micros(), about]).for_each(|(to, x)| to.store(x, Relaxed));
    super::bang::fires(n, guns::strength(guns::kind(group)) > 0.0);
    WENT.store(n + 1, Release);
}

/// The gun in the player's hand that is ready to fire and is fired with R2, as last reported: its hash, class and kind, and the time of
/// the report (µs; 0: none).
static HAND: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// A report older than this (µs) has expired.
const HELD_LONG: u64 = 250_000;

/// Called by the script in each frame with a gun that is loaded and ready in the player's hand, on foot. `fires_on`: it is automatic.
pub(crate) fn in_hand(hash: u32, group: u32, fires_on: bool) {
    let about = u64::from(hash) | u64::from(Gun::of(hash, group, fires_on) as u8) << 32 | u64::from(guns::kind(group)) << 56;
    HAND.iter().zip([about, micros()]).for_each(|(to, x)| to.store(x, Release));
}

/// Whether the recoil is enabled, with the feel "clear" selected, and has an output.
fn works() -> bool {
    super::plays() && super::is_new() && crate::settings::haptics_shots() * crate::settings::haptics_recoil() > 0.0
}

/// The same for the gun in hand, whose kind can be off.
pub(crate) fn on() -> bool {
    works() && guns::in_hand() > 0.0
}

/// For this long after one of the player's rounds (µs), the title's shot sounds are attributed to it. Measured: the
/// first of them begins 70 to 160 ms after the round, others 100 ms after that.
const ITS_OWN: u64 = 350_000;

/// Called from the title's mixer when a shot sound begins: whether a push replaces it. The title's sound would be
/// perceived as a second push after the first one.
pub(super) fn takes() -> bool {
    let n = WENT.load(Acquire);
    n > 0 && works() && micros().saturating_sub(ROUNDS[(n - 1) as usize % ROUNDS.len()][0].load(Relaxed)) < ITS_OWN
}

/// Duration of the push of R2 for a round.
pub(crate) const THROWS: Duration = Duration::from_millis(38);

/// Effect on R2 for a round of an automatic weapon. `want`: the effect without the recoil; `push`: the push of the gun
/// for one round. If `want` is that push, it is raised to the maximum strength, which moves the whole hand further than
/// the actuators do.
pub(crate) fn throws(want: Option<Bytes>, push: Trigger) -> Option<Bytes> {
    match push {
        Trigger::Feedback { position, .. } if want == Some(encode(push)) => Some(encode(Trigger::Feedback { position, strength: 8 })),
        _ => want,
    }
}

/// Number of rounds so far for which R2 was to push, and the time since the last of them. The times are those of the
/// synchronized pushes, not of the title's frames.
pub(crate) fn kicked() -> Option<(u32, Duration)> {
    let (now, all) = (micros(), NEXT.load(Relaxed));
    let at = KICKS.each_ref().map(|k| k.load(Relaxed));
    let last = at.into_iter().filter(|at| (1..=now).contains(at)).max()?;
    Some((all.wrapping_sub(at.into_iter().filter(|at| *at > now).count() as u32), Duration::from_micros(now - last)))
}

/// The `n`th of all rounds.
fn went(n: u64) -> Round {
    let [at, about] = ROUNDS[n as usize % ROUNDS.len()].each_ref().map(|r| r.load(Relaxed));
    Round { n, at: at as f64, hash: about as u32, gun: Gun::at((about >> 32) as u8), kind: (about >> 56) as u8, rate: (about >> 40) as u8, by_r2: about >> 48 & 1 != 0 }
}

// ---- The parts of a shot ---------------------------------------------------

/// The recoil as configured.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct How {
    /// Strength: 1 is 100%, 0 is off.
    pub strong: f32,
    /// Strength of what follows the first blow, which are the second one and the metal: 1 is 100%, 0 is off.
    pub punch: f32,
}

impl How {
    /// The recoil of this kind of gun, which has a strength of its own.
    fn of(self, kind: u8) -> Self {
        Self { strong: self.strong * guns::strength(kind), ..self }
    }

    /// How far the strengths exceed 100% (0 to 2). At 100% the blows of most guns have the whole range of the actuators. Above it, the metal
    /// of a gun that fires one round per pull rings for longer instead, and the blows of an automatic weapon become heavier.
    fn more(self) -> f32 {
        (self.strong.max(1.0) * self.punch.max(1.0) - 1.0).min(2.0)
    }
}

/// Size of a gun, which determines how hard its blows are and how its metal rings.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Debug)]
enum Size {
    Small,
    Medium,
    Large,
    Huge,
}

/// Sizes of guns that fire one round per pull, by the free recoil of real guns of their calibre: weapon hash and size.
const SIZES: [(u32, Size); 25] = [
    // Pistols: the Duke 1922, one that is as heavy, the Fairview Kalinga .50, and the Scorpio Nipper .38.
    (0x6370_1876, Size::Medium),
    (0x9FCA_D864, Size::Large),
    (0x29EB_8AE0, Size::Huge),
    (0xA0F6_D6A7, Size::Small),
    // Rifles: the Hillinger M306 and M306 TMR, the Hawk & Little Mediator, and the Wortham W-14 and W-22.
    (0xACBF_3E81, Size::Large),
    (0xCF33_9C0D, Size::Large),
    (0xE685_E32F, Size::Large),
    (0x7708_0F3E, Size::Medium),
    (0x5694_B416, Size::Small),
    // Revolvers.
    (0x40C2_BFB8, Size::Medium),
    (0xB094_2FB7, Size::Medium),
    (0x796A_1F2A, Size::Huge),
    (0xA96D_4140, Size::Huge),
    // Shotguns.
    (0x218C_BD7D, Size::Huge),
    (0x2E40_179C, Size::Huge),
    (0xF238_661C, Size::Huge),
    (0x73C0_E6BD, Size::Huge),
    (0xA4C5_1AAE, Size::Huge),
    (0x3A7F_4DE1, Size::Huge),
    (0xF6A4_9C8C, Size::Huge),
    (0xDD26_FA33, Size::Huge),
    (0x6EE1_85AC, Size::Huge),
    // Sniper rifles, and the speargun.
    (0x2F82_4957, Size::Huge),
    (0xC4E9_D4ED, Size::Huge),
    (crate::trigger::BULLHEAD, Size::Small),
];

impl Size {
    /// The size of this gun, if it is known; otherwise that of its class.
    fn of(gun: Gun, kind: u8, hash: u32) -> Self {
        let rifle = [group::RIFLE, group::MG].iter().any(|group| guns::kind(*group) == kind);
        let class = match gun {
            Gun::Light => return Self::Small,
            Gun::Rifle => return Self::Medium,
            Gun::Heavy => return Self::Large,
            Gun::Single if !rifle => Self::Medium,
            Gun::Single | Gun::Revolver => Self::Large,
            Gun::Shotgun | Gun::Sniper | Gun::Launcher | Gun::Fifty => Self::Huge,
        };
        SIZES.iter().find(|of| of.0 == hash).map_or(class, |of| of.1)
    }

    /// Level of the blows of a gun that fires one round per pull.
    fn level(self) -> f32 {
        [0.75, 0.90, 0.95, 1.0][self as usize]
    }
}

/// A blow of a shot: its kind, its level, and its delay after the first one (s).
type Part = (Blow, f32, f32);

/// Delay of the second blow (s): as soon as the first one is over.
const SECOND: f32 = 0.03125;

/// The blows of an automatic weapon become heavy as soon as the strengths exceed 100% by this much ([`How::more`]).
const HEAVIER: f32 = 0.5;

/// What the blows of a shot are, and what follows them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Way {
    /// Two dry blows. Then the metal rings evenly.
    Rings,
    /// One blow that swings the shell and stops it. The sound of the gun begins with it and has its own course.
    Swings,
}

/// What a shot consists of: its blows; by how many half waves a swinging blow is longer than usual; the shares of the gun's own sound, the echo and
/// the slide; and how much later than the strongest moment of a swinging blow, or than the beginning of a dry one, R2 pushes (µs).
#[derive(Clone, Copy, PartialEq, Debug)]
struct Shot {
    way: Way,
    longer: i32,
    metal: f32,
    echo: f32,
    slide: f32,
    kick: f64,
}

impl Shot {
    /// The styles in the menu (settings.rs), from the driest to the deepest.
    const STYLES: [Self; 3] = [
        Self { way: Way::Rings, longer: 0, metal: 1.0, echo: 0.0, slide: 1.0, kick: 30_000.0 },
        Self { way: Way::Swings, longer: 0, metal: 0.5, echo: 1.0, slide: 0.0, kick: 0.0 },
        Self { way: Way::Swings, longer: 1, metal: 0.5, echo: 1.0, slide: 0.0, kick: 0.0 },
    ];

    fn used() -> Self {
        #[cfg(test)]
        return tests::SHOT.get();
        #[cfg(not(test))]
        Self::STYLES[crate::settings::haptics_recoil_style()]
    }
}

/// Called from the menu: fires one round of the gun that was in the hand last, so that a style is felt as it is chosen.
pub(crate) fn sample() {
    if works() {
        SAMPLE.store(true, Release);
    }
}
static SAMPLE: AtomicBool = AtomicBool::new(false);
/// The number of such a round. R2 does not push. It is fired once the drive has been held for its blow for this long (µs).
const TRIAL: u64 = u64::MAX;
const COCKED: f64 = 45_000.0;
/// A gun that fires on has a burst of this many rounds.
const BURST: u32 = 4;

/// The swinging blow of a gun. `apart`: the time to the next round of a burst (s); 0: the gun fires one round per pull. The rounds of a burst stay
/// apart: a blow stops, and takes this share of that time at most.
fn swing(shot: Shot, gun: Gun, size: Size, apart: f32, more: i32) -> Blow {
    const SHARE: f32 = 0.60;
    let usual = match gun {
        Gun::Light => 0,
        _ if gun.fires_on() => 1,
        _ => [0, 0, 1, 2][size as usize],
    };
    let of = hammer::SWINGS;
    let mut i = (usual + shot.longer + more).clamp(0, of.len() as i32 - 1) as usize;
    while i > 0 && apart > 0.0 && of[i].long() as f32 / RATE > SHARE * apart {
        i -= 1;
    }
    of[i]
}

/// The blows of a shot. An automatic weapon has a light one, so that the rounds of a burst stay apart.
fn blows(shot: Shot, gun: Gun, size: Size, how: How, apart: f32) -> [Option<Part>; 2] {
    if shot.way == Way::Swings {
        let level = if size == Size::Small && !gun.fires_on() { 0.85 } else { 1.0 };
        return [Some((swing(shot, gun, size, apart, (2.0 * how.more()) as i32), level, 0.0)), None];
    }
    let of = if gun.fires_on() && how.more() >= HEAVIER { Blow::Heavy } else { Blow::Light };
    match gun {
        Gun::Light => [Some((of, 0.90, 0.0)), None],
        Gun::Rifle | Gun::Heavy => [Some((of, 1.0, 0.0)), None],
        _ if how.punch <= 0.0 => [Some((of, size.level(), 0.0)), None],
        _ => [Some((of, 0.85 * size.level(), 0.0)), Some((Blow::Heavy, (size.level() * how.punch).min(1.0), SECOND))],
    }
}

/// The metal after the `last` blow of a shot: how it rings, and its delay after the first blow (s). `apart`: the time to the next round of a
/// burst (s); 0: the gun fires one round per pull.
fn ring(size: Size, last: Part, how: How, apart: f32) -> (Ring, f32) {
    // A light blow is over by then, and a heavy one nearly.
    let after = last.2
        + match last.0 {
            Blow::Light => 0.006,
            Blow::Heavy => 0.021,
            swings => (swings.long() - hammer::PEAK) as f32 / RATE,
        };
    let [long, dies] = if apart > 0.0 {
        // The rounds of a burst stay apart.
        let room = (0.62 * apart - after - 0.006).max(0.014);
        [0.45 * room, 0.22 * room]
    } else {
        let [long, dies] = if size == Size::Huge { [0.050, 0.046] } else { [0.036, 0.034] };
        [long, dies].map(|s: f32| s * (1.0 + 0.5 * how.more()))
    };
    let made = match size {
        Size::Small | Size::Medium => Made::Small,
        Size::Large => Made::Medium,
        Size::Huge => Made::Large,
    };
    (Ring { made, long, dies }, after)
}

/// Time from the end of the last blow to the click of the slide or the bolt that locks, in the right hand, and to the echo (s): the one is over before
/// the other begins, which would cover it.
const LOCKS: f32 = 0.023;
const ECHOES: f32 = 0.038;
/// For how long that sound has its full level after the blow of a single round, and the time constant with which it dies away then (s): of a gun of
/// the highest size, and of another one.
const LASTS: [[f32; 2]; 2] = [[0.050, 0.030], [0.035, 0.025]];
/// As a burst ends, the drive is still held for another round. The click waits for this long (s), until the drive has left the end of its range
/// far enough: otherwise the limiter would weaken it.
const LEAVES: f32 = 0.036;

/// Whether a gun has one.
fn locks(gun: Gun) -> bool {
    matches!(gun, Gun::Single | Gun::Light | Gun::Rifle | Gun::Heavy)
}

// ---- The recoil ------------------------------------------------------------

/// Regression line through the times of a burst's rounds. The title fires only on its frames, so the intervals
/// alternate between one and two frames (43 and 88 ms for a submachine gun at 24 FPS); the line gives an even interval.
struct Line {
    /// Time of the last round, offset of the line from it, and interval between two rounds on the line (µs).
    last: f64,
    off: f64,
    apart: f64,
    /// Interval assumed before the first of these rounds (µs).
    before: f64,
    /// Sums over all rounds, with decreasing weight for older ones: the weights, the indices (0 for the last round, -1
    /// for the one before it), the squared indices, the times relative to the last round, and the products of index and
    /// time.
    sums: [f64; 5],
}

impl Line {
    /// Weight of a round relative to the next one; weight of the first round of a burst, which is fired as soon as R2
    /// is pulled, whereas the others wait for a frame; and weight of the interval known before.
    const LEFT: f64 = 0.92;
    const FIRST: f64 = 3.0;
    const KNOWN: f64 = 12.0;

    fn new(at: f64, apart: f64) -> Self {
        Self { last: at, off: 0.0, apart, before: apart, sums: [Self::FIRST, 0.0, 0.0, 0.0, 0.0] }
    }

    fn add(&mut self, at: f64) {
        let gone = at - self.last;
        let [n, i, ii, y, iy] = self.sums;
        // With the new round, all earlier ones move back by one index and by `gone`.
        let [n, i, ii, y, iy] = [n, i - n, ii - 2.0 * i + n, y - gone * n, iy - y - gone * (i - n)].map(|sum| sum * Self::LEFT);
        self.sums = [n + 1.0, i, ii, y, iy];
        let ([n, ..], ii, iy) = (self.sums, ii + Self::KNOWN, iy + Self::KNOWN * self.before);
        let of = n * ii - i * i;
        (self.off, self.apart, self.last) = ((y * ii - i * iy) / of, (n * iy - i * y) / of, at);
    }

    /// Time of the round that comes `after` rounds after the last one (µs).
    fn at(&self, after: f64) -> f64 {
        self.last + self.off + after * self.apart
    }
}

/// One pull of R2, or one burst: the number of rounds fired (`went`), and of pushes scheduled for them (`given`).
struct Fire {
    of: Round,
    line: Line,
    went: u32,
    given: u32,
    /// Delay of the pushes after the line, and output time of the last push (µs).
    lag: f64,
    last: f64,
    /// Whether there is no other round to come.
    ended: bool,
    /// For the log: the times of the last four rounds, and the output times of their pushes (µs).
    times: [[f64; 2]; 4],
}

impl Fire {
    /// Stores the time of round `n` (`which` = 0), or the output time of its push (`which` = 1). Once both are known,
    /// returns the delay from the round to its push in the hands (ms).
    fn note(&mut self, n: u32, which: usize, at: f64) -> Option<f64> {
        let times = &mut self.times[n as usize % 4];
        times[which] = at;
        let [went, given] = *times;
        (if which == 0 { self.given > n } else { self.went > n }).then(|| (given + palm() as f64 - went) / 1000.0)
    }
}

/// For the log: number of rounds, of pushes, and of surplus pushes without a round; the delay from a round to its push
/// in the hands (ms: sum, minimum, maximum), and the number of delays in the sum.
#[derive(Clone, Copy, Default)]
struct Told {
    rounds: u32,
    pushes: u32,
    more: u32,
    late: [f64; 3],
    of: u32,
}

impl Told {
    fn late(&mut self, by: Option<f64>) {
        let Some(by) = by else { return };
        let [sum, least, most] = self.late;
        self.late = [sum + by, if self.of == 0 { by } else { least.min(by) }, most.max(by)];
        self.of += 1;
    }
}

/// Known properties of a gun: the interval between its rounds (µs), and the number of rounds after which it stopped
/// while R2 was still held (0: unknown), because its magazine was empty or because another mod limits its bursts.
struct Known {
    hash: u32,
    apart: f64,
    stops: u32,
}

/// The recoil. Used on the audio thread. A "push" is what is felt of one round, whatever its parts are.
///
/// The push of the first round is output as soon as the script has detected the round. In the exclusive mode it reaches the hands about
/// 50 ms after that frame of the game, shortly before the sound of the shot. The following pushes keep the same delay after the regression
/// line of the rounds. A push usually has to be output before its round has been fired. It is output anyway as long as R2 is held and the
/// gun keeps firing, but never more than one push ahead of the rounds. This can result in one surplus push at the end of a burst, never
/// within it.
pub(super) struct Recoil {
    hammers: Hammers,
    metals: Metals,
    /// The slide and the bolt.
    slides: Hammers,
    /// Of the last round: time from the beginning of its blow (at [`hammer::PEAK`]) to the end of what it consists of (s), and to its strongest moment
    /// (frames).
    ends: f32,
    swells: i32,
    /// Since when R2 is released (µs).
    freed: Option<f64>,
    /// Whether R2 has been pulled since it was released, and until when the other effects are silent (µs).
    pulled: bool,
    quiet: f64,
    /// How far R2 has been pulled since it was released, and until when the drive is held for a blow (µs).
    pull: u8,
    ready: f64,
    clock: Clock,
    dice: Dice,
    /// Number of rounds that have been read, and time of the last one (µs).
    read: u64,
    before: f64,
    fire: Option<Fire>,
    known: Vec<Known>,
    looks: Looks,
    told: Told,
    how: How,
    echo: Echo,
    /// The time at which a round is fired for the menu (µs), and the number of those that follow it.
    trial: Option<(f64, u32)>,
    /// Whether the sounds of the shots are kept, and the rounds whose sound can still come: number, weapon hash, and time (µs).
    sounds: bool,
    due: Vec<(u64, u32, f64)>,
}

impl Recoil {
    /// A round that comes this much later than the previous one (as a multiple of the interval) starts a new burst.
    const ANOTHER: f64 = 2.2;
    /// Tolerance for a round that is overdue (µs): one frame of the game at a low frame rate.
    const LATE: f64 = 70_000.0;
    /// Longest time for which the title still fires rounds after R2 has been released (µs).
    const STOPS: f64 = 110_000.0;
    /// R2 counts as released below this position (of 255).
    const LET_GO: u8 = 60;
    /// From this position on (of 255) a pull of R2 may fire a round: the title fires 65 to 105 ms after it has received the pull. For how
    /// long the drive is held after the last movement of R2 in this direction (µs).
    const PULLS: u8 = 90;
    const READY: f64 = 250_000.0;
    /// Minimum interval between two pushes (µs). Closer ones cannot be distinguished and merge into a continuous
    /// vibration. For faster guns only every second or third round has a push.
    const CLOSEST: f64 = 52_000.0;
    /// The first blow begins this long after the start of the block in which its round is seen (s).
    const SINCE: f32 = 0.005;
    /// The sound of a round begins within this time after it (µs).
    const KEPT: f64 = 250_000.0;

    pub(super) fn new(seed: u64) -> Self {
        Self {
            hammers: Hammers::new(),
            metals: Metals::new(seed.rotate_left(37)),
            slides: Hammers::new(),
            ends: 0.0,
            swells: 0,
            freed: None,
            pulled: false,
            quiet: 0.0,
            pull: 0,
            ready: 0.0,
            clock: Clock::default(),
            dice: Dice(seed | 1),
            read: WENT.load(Acquire),
            before: 0.0,
            fire: None,
            known: Vec::new(),
            looks: Looks::default(),
            told: Told::default(),
            echo: Echo::new(seed.rotate_left(17)),
            trial: None,
            how: How { strong: 1.0, punch: 1.0 },
            sounds: false,
            due: Vec::with_capacity(16),
        }
    }

    /// Whether a part of the recoil is being played, or follows shortly.
    pub(super) fn plays(&self) -> bool {
        self.hammers.plays() || self.metals.plays() || self.echo.plays() || self.slides.plays()
    }

    /// Processes the next block of `frames` frames. `sounds`: whether the sounds of the shots can be kept now (bang.rs).
    pub(super) fn turn(&mut self, frames: usize, how: How, sounds: bool) {
        (self.how, self.sounds) = (how, sounds && how.punch > 0.0 && how.strong > 0.0);
        let all = WENT.load(Acquire);
        let from = self.read.max(all.saturating_sub(ROUNDS.len() as u64 / 2));
        self.read = all;
        let now = micros();
        if SAMPLE.swap(false, AcqRel) {
            // The drive goes to the end of its range for the new shot.
            (self.fire, self.trial) = (None, Some((now as f64 + COCKED, if Self::hand().1.fires_on() { BURST - 1 } else { 0 })));
        }
        let trial = self.trial.filter(|of| now as f64 >= of.0).map(|(at, more)| {
            let (hash, gun, kind) = Self::hand();
            let rate = match gun {
                Gun::Light => 14,
                Gun::Rifle => 12,
                Gun::Heavy => 10,
                _ => 0,
            };
            self.trial = (more > 0).then(|| (at + 1e6 / f64::from(rate), more - 1));
            Round { n: TRIAL, at, hash, gun, kind, rate, by_r2: false }
        });
        self.step(frames, now, crate::pad::for_triggers().1[1], (from..all).map(went).filter(|round| how.of(round.kind).strong > 0.0).chain(trial));
    }

    fn step(&mut self, frames: usize, now: u64, r2: u8, rounds: impl Iterator<Item = Round>) {
        self.clock.turn(now, frames);
        let first = self.clock.at(0, frames) as f64;
        for round in rounds {
            self.goes(round);
        }
        self.due.retain(|due| now as f64 - due.2 < Self::KEPT);
        while self.gives(first, frames, now as f64, r2) {}
        self.ends(first, now as f64, r2);
        self.cocks(now as f64, r2);
        self.hushes(now as f64, r2);
        self.looks.step(now);
        if self.fire.as_ref().is_some_and(|f| f.given >= f.went && (f.of.rate == 0 || now as f64 - f.line.last >= f.line.apart + Self::LATE)) {
            self.over(r2);
        }
    }

    /// The gun that was in the hand last: its hash, class and kind. Without one so far, that is a pistol.
    fn hand() -> (u32, Gun, u8) {
        let about = HAND[0].load(Acquire);
        (about as u32, if about == 0 { Gun::Single } else { Gun::at((about >> 32) as u8) }, (about >> 56) as u8)
    }

    /// Whether a gun that has the recoil is ready in the player's hand.
    fn there(now: f64) -> bool {
        let at = HAND[1].load(Acquire);
        at != 0 && (now as u64).saturating_sub(at) < HELD_LONG
    }

    /// The other effects are silent around a shot, so that it stands alone: from the pull of R2 with a gun in the hand on, and for a while
    /// after the last round ([`Recoil::gives`]). Without a shot they come back sooner.
    fn hushes(&mut self, now: f64, r2: u8) {
        const PULLED: f64 = 300_000.0;
        if r2 < Self::LET_GO {
            self.pulled = false;
        } else if r2 >= Self::PULLS && !std::mem::replace(&mut self.pulled, true) && self.how.strong > 0.0 && Self::there(now) {
            self.quiet = self.quiet.max(now + PULLED);
        }
        super::order::hushes(now < self.quiet);
    }

    /// The drive is held for a blow while R2 is being pulled with a gun in the hand, and between the rounds of a burst.
    fn cocks(&mut self, now: f64, r2: u8) {
        if r2 < Self::PULLS {
            self.pull = Self::PULLS;
        } else if r2 > self.pull.saturating_add(4) {
            (self.pull, self.ready) = (r2, now + Self::READY);
        }
        let fires = self.fire.as_ref().is_some_and(|f| f.of.rate > 0 && !f.ended);
        let blow = if self.trial.is_some() || Self::there(now) && (now < self.ready || fires) {
            let (hash, gun, kind) = Self::hand();
            let how = self.how.of(kind);
            let shot = Shot::used();
            blows(shot, gun, Size::of(gun, kind, hash), how, 0.0)[0].map(|(of, level, _)| (of, [level * how.strong; 2]))
        } else {
            None
        };
        self.hammers.holds(blow);
    }

    /// Registers a round: it continues the current burst or starts a new one.
    fn goes(&mut self, round: Round) {
        const QUIET: f64 = 145_000.0;
        self.told.rounds += 1;
        self.quiet = self.quiet.max(round.at + QUIET);
        if self.sounds && round.n != TRIAL && self.due.len() < self.due.capacity() {
            self.due.push((round.n, round.hash, round.at));
        }
        let since = round.at - std::mem::replace(&mut self.before, round.at);
        if let Some(f) = self.fire.as_mut().filter(|f| f.of.hash == round.hash && round.rate > 0 && round.at - f.line.last < Self::ANOTHER * f.line.apart) {
            f.line.add(round.at);
            (f.went, f.of, f.ended) = (f.went + 1, round, false);
            let nth = f.went - 1;
            self.told.late(f.note(nth, 0, round.at));
            return;
        }
        let apart = if round.rate == 0 { since.min(1e6) } else { self.known.iter().find(|k| k.hash == round.hash).map_or(1e6 / f64::from(round.rate), |k| k.apart) };
        self.fire = Some(Fire { of: round, line: Line::new(round.at, apart), went: 1, given: 0, lag: 0.0, last: 0.0, ended: false, times: [[round.at; 2]; 4] });
    }

    /// Schedules the next push if it has to start within the block of `frames` frames whose first one is output at
    /// `first`. Returns whether there was one.
    fn gives(&mut self, first: f64, frames: usize, now: f64, r2: u8) -> bool {
        const FRAME: f64 = 1e6 / RATE as f64;
        const QUIET: f64 = 150_000.0;
        let Some(f) = &mut self.fire else { return false };
        let (Round { gun, kind, hash, .. }, how, fires_on) = (f.of, self.how.of(f.of.kind), f.of.rate > 0);
        let stops = self.known.iter().find(|k| k.hash == hash).map_or(0, |k| k.stops);
        let holds = fires_on && (!f.of.by_r2 || r2 >= Self::LET_GO) && now - f.line.last < f.line.apart + Self::LATE;
        if f.given >= f.went && !(f.given == f.went && holds && f.given != stops) {
            return false;
        }
        let run_up = hammer::PEAK + if f.given == 0 { (Self::SINCE * RATE) as i32 } else { 0 };
        let at = if f.given == 0 { first } else { (f.line.at(f64::from(f.given + 1) - f64::from(f.went)) + f.lag).max(f.last + 0.7 * f.line.apart) };
        let after = (((at - first) / FRAME) as i32).max(run_up);
        if after - run_up >= frames as i32 {
            return false;
        }
        let each = if fires_on { (Self::CLOSEST / f.line.apart).ceil().max(1.0) } else { 1.0 };
        let pushed = f.given % each as u32 == 0;
        if pushed {
            let loud = how.strong * (0.92 + 0.16 * self.dice.roll());
            let (size, shot) = (Size::of(gun, kind, hash), Shot::used());
            let apart = if fires_on { (each * f.line.apart / 1e6) as f32 } else { 0.0 };
            let blows = blows(shot, gun, size, how, apart);
            for &(of, level, later) in blows.iter().flatten() {
                self.hammers.put(of, after + (later * RATE) as i32, [loud * level; 2]);
            }
            if how.punch * shot.metal > 0.0 && let Some(last) = blows.into_iter().flatten().last() {
                let (ring, later) = ring(size, last, how, apart);
                let loud = (loud * how.punch.min(1.0) * shot.metal).min(1.0);
                if shot.way == Way::Rings {
                    self.metals.rings(hash, ring, after + (later * RATE) as i32, [loud; 2]);
                } else {
                    // It begins with the blow, whose strongest moment is at `after`.
                    let from = later + hammer::PEAK as f32 / RATE;
                    let [long, dies] = LASTS[usize::from(size != Size::Huge)].map(|s| s * (1.0 + 0.5 * how.more()));
                    let [long, dies] = if fires_on { [from + ring.long, ring.dies] } else { [from + long, dies] };
                    self.metals.sounds(hash, Ring { long, dies, ..ring }, after - hammer::PEAK, from, [loud; 2]);
                }
            }
            // The rest follows the end of the last blow.
            self.ends = blows.iter().flatten().last().map_or(0.0, |&(of, _, later)| later + (of.long() - hammer::PEAK) as f32 / RATE);
            self.swells = blows[0].map_or(0, |(of, ..)| of.swells());
        }
        let at = first + f64::from(after) * FRAME;
        if f.given == 0 {
            f.lag = at - f.line.last;
        }
        (f.last, f.given) = (at, f.given + 1);
        self.told.late(f.note(f.given - 1, 1, at));
        self.told.pushes += 1;
        if f.of.n != TRIAL {
            let told = kick((at + f64::from(self.swells) * FRAME + Shot::used().kick) as u64);
            if pushed && fires_on {
                self.looks.add(told);
            }
        }
        if pushed && !fires_on {
            // Without another pull there is no other round.
            self.ready = 0.0;
            self.follows(after as f32 / RATE, gun, how, Shot::used());
        }
        self.quiet = at + QUIET;
        true
    }

    /// Finds the last round of a burst: the title does not fire any more some time after R2 has been released; otherwise the next one is overdue.
    fn ends(&mut self, first: f64, now: f64, r2: u8) {
        self.freed = if r2 >= Self::LET_GO { None } else { self.freed.or(Some(now)) };
        let Some(f) = self.fire.as_mut().filter(|f| f.of.rate > 0 && !f.ended && f.given >= f.went) else { return };
        let next = f.line.last + f.line.apart;
        let stops = if f.of.n == TRIAL { self.trial.is_none() } else { f.of.by_r2 && self.freed.is_some_and(|at| next > at + Self::STOPS) };
        if stops || now >= next + Self::LATE {
            f.ended = true;
            let (after, gun, kind) = ((f.last - first) as f32 / 1e6, f.of.gun, f.of.kind);
            self.ready = 0.0;
            self.follows(after, gun, self.how.of(kind), Shot::used());
        }
    }

    /// Schedules what follows a single shot, or the last round of a burst, whose blow is at its beginning `after` seconds after the start of the
    /// next block: the slide or the bolt that locks, and the echo.
    fn follows(&mut self, after: f32, gun: Gun, how: How, shot: Shot) {
        let ends = after + self.ends;
        let mut echoes = (ends + ECHOES).max(0.0);
        if locks(gun) && shot.slide > 0.0 {
            // The end of a burst can be known late.
            let at = (ends + LOCKS).max(LEAVES);
            self.slides.put(Blow::Click, (at * RATE) as i32 + hammer::PEAK, [0.0, how.strong * shot.slide]);
            echoes = echoes.max(at + ECHOES - LOCKS);
        }
        if shot.echo > 0.0 {
            self.echo.begins((echoes * RATE) as i32, [how.strong.min(1.0) * how.punch.min(1.0) * shot.echo; 2]);
        }
    }

    /// Ends the burst.
    fn over(&mut self, r2: u8) {
        let Some(f) = self.fire.take() else { return };
        self.told.more += f.given.saturating_sub(f.went);
        if super::measure::ON {
            let first = (f.lag + palm() as f64) / 1000.0;
            tracing::info!("TEST recoil: {:?} {:#010x}, {} rounds {:.0} ms apart, {} pushes, in the hands {first:.0} ms after the game's frame; {:?}; {:?}", f.of.gun, f.of.hash, f.went, if f.went > 1 { f.line.apart / 1000.0 } else { 0.0 }, f.given, self.how, Shot::used());
        }
        if f.of.rate == 0 || f.of.n == TRIAL {
            return;
        }
        let at = self.known.iter().position(|k| k.hash == f.of.hash).unwrap_or(self.known.len());
        if at == self.known.len() {
            self.known.push(Known { hash: f.of.hash, apart: f.line.apart, stops: 0 });
        }
        let known = &mut self.known[at];
        if f.went >= 6 {
            known.apart = f.line.apart;
        }
        // A surplus push while R2 was held: the gun stops after this many rounds.
        if f.given > f.went && r2 >= Self::LET_GO {
            known.stops = f.went;
        } else if f.went > known.stops {
            known.stops = 0;
        }
    }

    /// Text for the log about the time since the last call. None: there were no pushes.
    pub(super) fn told(&mut self) -> Option<String> {
        let Told { rounds, pushes, more, late: [sum, least, most], of } = std::mem::take(&mut self.told);
        let looks = self.looks.told().map_or(String::new(), |looks| format!("; {looks}"));
        (pushes > 0).then(|| format!("recoil: {rounds} rounds, {pushes} pushes, {more} of them too many; in the hands {:.0} ms after the game's frame ({least:.0} to {most:.0}){looks}", sum / f64::from(of.max(1))))
    }

    /// Adds the recoil to a part of the current block, multiplied by `by` (a level of 1 is the full range of the
    /// actuators). Returns the level that it has now or soon after (for order.rs).
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], by: f32) -> f32 {
        use super::order::AHEAD;
        let loud = self.hammers.loudest().max(self.slides.loudest()).max(self.metals.soon(AHEAD)).max(self.echo.soon(AHEAD)) * by;
        self.hammers.add(block, by);
        // The slide has the range that the drive leaves free as a burst ends.
        for part in block.chunks_mut(64) {
            let mut own = [[0.0; 2]; 64];
            self.slides.add(&mut own[..part.len()], by);
            for (to, x) in part.iter_mut().zip(own) {
                *to = [0, 1].map(|hand| (to[hand] + x[hand]).clamp(-to[hand].abs().max(by), to[hand].abs().max(by)));
            }
        }
        self.metals.add(block, by);
        self.echo.add(block, by);
        loud
    }

    /// Whether the sounds of the shots are needed (bang.rs).
    pub(super) fn listens(&self) -> bool {
        self.sounds
    }

    /// The sound of the round `n` begins in the present block (bang.rs): it is kept for the next rounds of the same gun. Returns whether the
    /// round is known.
    pub(super) fn comes(&mut self, n: u64) -> bool {
        let Some(i) = self.due.iter().position(|due| due.0 == n) else { return false };
        self.metals.starts(self.due.remove(i).1);
        true
    }

    /// The next frames of that sound, which `sound` gives.
    pub(super) fn learns(&mut self, frames: usize, mut sound: impl FnMut(&mut [[f32; 2]])) {
        let mut part = [[0.0; 2]; 256];
        for from in (0..frames).step_by(part.len()) {
            let part = &mut part[..(frames - from).min(256)];
            sound(part);
            self.metals.learns(part);
        }
    }
}

impl Drop for Recoil {
    /// When playback ends shortly after a shot, the title's own effects are not silent any longer.
    fn drop(&mut self) {
        super::order::hushes(false);
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt::{crisp, levels};
    use super::super::push::tests::{shell, side};
    use super::*;

    thread_local! {
        /// What a shot consists of in the tests of this thread.
        pub(super) static SHOT: std::cell::Cell<Shot> = const { std::cell::Cell::new(DRY) };
    }

    /// Measured latency of the shell for a push (µs).
    const SHELL: u64 = 54_000;

    fn top(of: &[f32]) -> f32 {
        of.iter().copied().fold(f32::MIN, f32::max)
    }

    #[test]
    fn the_blocks_come_unevenly_and_the_time_goes_on_evenly() {
        let mut clock = Clock::default();
        for i in 0..400u64 {
            clock.turn(2_000_000 + 10_000 * i + [0, 4000, 1000, 6000, 2000][i as usize % 5], 480);
            let off = clock.at(240, 480) as f64 - (2_005_000 + 10_000 * i) as f64;
            assert!(i < 100 || (1000.0..4500.0).contains(&off), "{i}: {off}");
        }
        // An interruption: the time continues from the new block.
        clock.turn(9_000_000, 480);
        assert!(clock.at(0, 480).abs_diff(9_000_000) < 5);
    }

    /// Measured intervals between the rounds (ms) of two guns at 24 FPS, two bursts each.
    const SMG: [&[u16]; 2] = [
        &[88, 43, 89, 41, 86, 43, 85, 41, 87, 46, 88, 43, 86, 89, 46, 83, 44, 84, 43, 85, 43, 82, 85, 45, 91, 46],
        &[42, 89, 45, 92, 43, 91, 59, 54, 104, 49, 46, 89, 43, 86, 45, 87, 86, 43, 87, 43, 86, 41, 85, 54, 88, 44, 86, 40, 83],
    ];
    const MG: [&[u16]; 2] = [
        &[93, 102, 97, 95, 90, 132, 89, 85, 80, 129, 87, 133, 87, 86, 86, 124, 83, 121, 79, 122, 83, 80, 133, 84, 93, 124],
        &[98, 106, 101, 100, 97, 91, 91, 89, 90],
    ];

    /// One pull of R2: the intervals between the rounds (ms), and the time from the last round to the release of R2
    /// (ms).
    struct Pull<'a> {
        apart: &'a [u16],
        lets_go: f64,
    }

    /// Simulates several pulls that are one second apart. Returns the complete output, and for each pull the times of
    /// its rounds and the times at which their pushes reach the hands (ms from the first round of the pull).
    fn hand(recoil: &mut Recoil, gun: Gun, rate: u8, pulls: &[Pull]) -> (Vec<[f32; 2]>, Vec<[Vec<f64>; 2]>) {
        fires(recoil, (gun, 0), rate, pulls)
    }

    /// The same for a gun of this kind (guns.rs).
    fn fires(recoil: &mut Recoil, (gun, kind): (Gun, u8), rate: u8, pulls: &[Pull]) -> (Vec<[f32; 2]>, Vec<[Vec<f64>; 2]>) {
        fires_of(recoil, Round { n: 0, at: 0.0, hash: 7, gun, kind, rate, by_r2: true }, 20_000.0, pulls)
    }

    /// The same for this gun, which fires this long after R2 has been pulled (µs).
    fn fires_of(recoil: &mut Recoil, of: Round, later: f64, pulls: &[Pull]) -> (Vec<[f32; 2]>, Vec<[Vec<f64>; 2]>) {
        // A controller without input reports.
        silent();
        let (mut rounds, mut held, mut at) = (Vec::new(), Vec::new(), 1_000_000.0);
        for pull in pulls {
            let from = at;
            let mut went = vec![0.0];
            for apart in pull.apart {
                went.push(went[went.len() - 1] + f64::from(*apart));
            }
            rounds.extend(went.iter().map(|ms| Round { at: from + ms * 1000.0, ..of }));
            at += (went[went.len() - 1] + pull.lets_go) * 1000.0;
            held.push((from - later, at, went));
            at += 1_000_000.0;
        }
        let (mut all, mut had, mut next, mut kicks) = (Vec::new(), Vec::new(), 0, NEXT.load(Relaxed));
        for i in 0.. {
            let now = 500_000 + 10_000 * i + [0, 2500, 700, 1900][i as usize % 4];
            if now as f64 > at {
                break;
            }
            let r2 = if held.iter().any(|(from, to, _)| (*from..*to).contains(&(now as f64))) { 255 } else { 0 };
            let new: Vec<Round> = rounds[next..].iter().take_while(|r| r.at <= now as f64).copied().collect();
            HAND.iter().zip([u64::from(of.hash) | u64::from(of.gun as u8) << 32 | u64::from(of.kind) << 56, now]).for_each(|(to, x)| to.store(x, Relaxed));
            next += new.len();
            recoil.step(480, now, r2, new.into_iter());
            for n in std::mem::replace(&mut kicks, NEXT.load(Relaxed))..kicks {
                had.push((KICKS[n as usize % KICKS.len()].load(Relaxed) + FINGER) as f64 / 1000.0);
            }
            let mut block = [[0.0; 2]; 480];
            block.chunks_mut(128).for_each(|piece| _ = recoil.add(piece, 1.0));
            all.extend(block);
        }
        let each = held.into_iter().map(|(from, _, went)| {
            let from = (from + later) / 1000.0;
            let own = had.iter().map(|had| had - from).filter(|had| (0.0..went[went.len() - 1] + 900.0).contains(had)).collect();
            [went, own]
        });
        (all, each.collect())
    }

    /// Resets everything known about the controller and the gun in hand: the reports, the measured latencies and the scheduled pushes of
    /// the triggers.
    fn silent() {
        HAND[1].store(0, Relaxed);
        SAYS.store(0, Relaxed);
        super::super::latency::reset(SHELL as f32 / 1000.0 - HARDEST);
        R2.store(FINGER, Relaxed);
        KICKS.iter().for_each(|k| k.store(0, Relaxed));
    }

    fn apart(had: &[f64]) -> Vec<f64> {
        had.windows(2).map(|w| w[1] - w[0]).collect()
    }

    /// Standard deviation of the values, relative to their mean.
    fn uneven(of: &[f64]) -> f64 {
        let mean = of.iter().sum::<f64>() / of.len() as f64;
        (of.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / of.len() as f64).sqrt() / mean
    }

    #[test]
    fn the_rounds_of_the_titles_frames_become_even_and_none_is_lost() {
        for (gun, rate, bursts, title) in [(Gun::Light, 15, SMG, 0.30), (Gun::Heavy, 10, MG, 0.04)] {
            let mut recoil = Recoil::new(3);
            let pulls: Vec<Pull> = bursts.iter().chain(&bursts).map(|apart| Pull { apart, lets_go: 40.0 }).collect();
            let (all, each) = hand(&mut recoil, gun, rate, &pulls);
            let top = all.as_flattened().iter().fold(0.0f32, |top, x| top.max(x.abs()));
            assert!(top <= 1.0, "{gun:?}: {top}");
            for [went, had] in &each {
                // One push per round, and at most one more at the end.
                assert!((went.len()..=went.len() + 1).contains(&had.len()), "{} for {}", had.len(), went.len());
                let (own, theirs) = (uneven(&apart(had)), uneven(&apart(went)));
                assert!(own < 0.085 && theirs > title, "{own} for {theirs}");
                // A push reaches the hands about 70 ms after the game's frame of its round: the first one is output at
                // once, the others are within about one frame of that delay.
                assert!((64.0..80.0).contains(&had[0]) && had.iter().zip(went).all(|(h, w)| (28.0..108.0).contains(&(h - w))), "{had:?} {went:?}");
            }
        }
    }

    /// The pushes follow the gun at any frame rate, whether or not the gun compensates for the time lost to the frames.
    #[test]
    fn it_keeps_to_the_gun_at_any_frame_rate() {
        let mut dice = Dice(77);
        for fps in [20.0, 24.0, 30.0, 40.0, 60.0, 120.0] {
            for gap in [63.2, 75.0, 100.0] {
                for makes_up in [false, true] {
                    // Three bursts with 20 intervals each. A round is fired in the first frame in which the gun is
                    // ready.
                    let bursts: Vec<Vec<u16>> = (0..3).map(|_| {
                        let (mut now, mut ready, mut last, mut apart) = (0.0f64, gap, 0.0f64, Vec::new());
                        while apart.len() < 20 {
                            now += 1000.0 / fps * f64::from(0.9 + 0.2 * dice.roll());
                            if now >= ready {
                                ready = if makes_up { ready + gap } else { now + gap };
                                apart.push((now.round() - last.round()) as u16);
                                last = now;
                            }
                        }
                        apart
                    }).collect();
                    let mut recoil = Recoil::new(3);
                    let pulls: Vec<Pull> = bursts.iter().map(|apart| Pull { apart, lets_go: 25.0 }).collect();
                    let (_, each) = hand(&mut recoil, Gun::Light, (1000.0 / gap) as u8, &pulls);
                    for [went, had] in &each[1..] {
                        let (own, off) = (uneven(&apart(had)), went[20] + 71.5 - had[20]);
                        assert!((21..=22).contains(&had.len()) && own < 0.12 && off.abs() < 55.0, "{fps} fps, {gap} ms, {makes_up}: {} pushes, {own}, off by {off}", had.len());
                    }
                }
            }
        }
    }

    #[test]
    fn at_an_empty_magazine_there_is_one_too_many_the_first_time_only() {
        let mut recoil = Recoil::new(3);
        // R2 is held for another second after the last round.
        let empty = || Pull { apart: &SMG[0][..14], lets_go: 1000.0 };
        let (_, each) = hand(&mut recoil, Gun::Light, 15, &[empty(), empty(), empty()]);
        assert_eq!(each.iter().map(|[went, had]| (went.len(), had.len())).collect::<Vec<_>>(), [(15, 16), (15, 15), (15, 15)]);
        // A longer burst is not cut short by that.
        let (_, each) = hand(&mut recoil, Gun::Light, 15, &[Pull { apart: SMG[1], lets_go: 40.0 }, Pull { apart: &SMG[1][..14], lets_go: 1000.0 }]);
        assert!(each[0][1].len() >= 30 && each[1][1].len() == 16, "{:?}", each.iter().map(|e| e[1].len()).collect::<Vec<_>>());
    }

    #[test]
    fn a_short_tap_is_one_round_and_so_is_each_of_a_pistol() {
        let (all, each) = hand(&mut Recoil::new(3), Gun::Light, 15, &[Pull { apart: &[], lets_go: 30.0 }]);
        assert_eq!(each[0][1].len(), 1);
        // A blow, the metal, and the bolt that locks.
        assert!(all[(0.80 * RATE) as usize..].iter().all(|x| *x == [0.0; 2]));
        for gun in [Gun::Single, Gun::Revolver, Gun::Shotgun, Gun::Sniper, Gun::Launcher, Gun::Fifty] {
            // Regardless of how long R2 is held.
            let mut recoil = Recoil::new(3);
            let (_, each) = hand(&mut recoil, gun, 0, &[Pull { apart: &[], lets_go: 700.0 }, Pull { apart: &[], lets_go: 100.0 }]);
            assert_eq!(each.iter().map(|e| e[1].len()).collect::<Vec<_>>(), [1, 1], "{gun:?}");
            assert!(recoil.fire.is_none() && !recoil.plays(), "{gun:?}");
        }
        silent();
    }

    /// The weapon groups and the rate of fire of the guns in the tests below.
    const GUNS: [(Gun, u32, u32, u8); 7] = [
        (Gun::Single, 1, group::PISTOL, 0),
        (Gun::Revolver, 0x796A_1F2A, group::REVOLVER, 0),
        (Gun::Shotgun, 0x73C0_E6BD, group::SHOTGUN, 0),
        (Gun::Sniper, 0x2F82_4957, group::SNIPER, 0),
        (Gun::Light, 2, group::SMG, 13),
        (Gun::Rifle, 3, group::RIFLE, 11),
        (Gun::Heavy, 4, group::MG, 10),
    ];

    /// The output for two pulls of this gun: one round each, or bursts of eight rounds; and the time from the first to the last round (ms).
    fn two_pulls(recoil: &mut Recoil, gun: (Gun, u32, u32, u8)) -> (Vec<[f32; 2]>, f64) {
        two_pulls_until(recoil, gun, 60.0)
    }

    /// The same with this time from the last round to the release of R2 (ms).
    fn two_pulls_until(recoil: &mut Recoil, (gun, hash, group, rate): (Gun, u32, u32, u8), lets_go: f64) -> (Vec<[f32; 2]>, f64) {
        let apart = [1000 / u16::from(rate.max(1)); 7];
        let rounds: &[u16] = if rate > 0 { &apart } else { &[] };
        let round = Round { n: 0, at: 0.0, hash, gun, kind: guns::kind(group), rate, by_r2: true };
        let (all, each) = fires_of(recoil, round, 65_000.0, &[Pull { apart: rounds, lets_go }, Pull { apart: rounds, lets_go }]);
        assert!(each.iter().all(|pull| pull[1].len() == pull[0].len()), "{gun:?}: {each:?}");
        let range = if recoil.how.strong > 1.0 { 1.05 } else { 1.0 };
        assert!(all.iter().flatten().all(|x| x.abs() <= range), "{gun:?}: within the range of the actuators");
        (all, each[0][0].last().copied().unwrap())
    }

    /// The first round is half a second after the start.
    const FIRST: usize = 500;

    /// The blows have the whole range of the actuators for each shot, as the drive is at one end of it by then, and nothing is felt before
    /// them. Then the metal rings: dense above 110 Hz, equally in both hands, and over before the next round.
    #[test]
    fn a_shot_is_a_blow_and_metal_after_it() {
        for (gun, blow) in GUNS.into_iter().zip([48.4, 49.4, 49.4, 49.4, 48.2, 49.1, 49.1]) {
            let (all, long) = two_pulls(&mut Recoil::new(3), gun);
            let (gun, rate, right) = (gun.0, gun.3, side(&all, 1));
            // The bolt that locks later is in the right hand only.
            assert!(rate > 0 || right[..48 * (FIRST + 60)] == side(&all, 0)[..48 * (FIRST + 60)], "{gun:?}: both hands");
            let [fine, edges, dense] = [levels(&right, 3), crisp(&right, 3), crisp(&right, 25)];
            let (before, on) = (top(&fine[..FIRST - 5]), fine[FIRST..2 * FIRST].iter().filter(|x| **x > 25.0).count());
            println!("{gun:?}: {:.1} dB, above 110 Hz {:.1} and {:.1} over 25 ms, {before:.1} before it, above 25 dB for {on} ms of {long:.0}", top(&fine), top(&edges), top(&dense));
            assert!((top(&fine) - blow).abs() < 1.2 && before < 8.0 && top(&edges) > 42.0 && top(&dense) > 38.5, "{gun:?}");
            assert!((on as f64) < if rate > 0 { 0.75 * long } else { 190.0 }, "{gun:?}: {on} ms");
        }
        silent();
    }

    /// Two dry blows and the metal; and one strong blow.
    const DRY: Shot = Shot { kick: 0.0, ..Shot::STYLES[0] };
    const STRONG: Shot = Shot { echo: 0.0, slide: 1.0, ..Shot::STYLES[1] };

    /// All styles: nothing is felt before a shot, it is the same in both hands apart from the click of the bolt, its blow is the strongest part, the
    /// rounds of a burst stay apart, and the end is silent.
    #[test]
    fn the_styles_of_a_shot() {
        for gun in GUNS {
            for shot in Shot::STYLES.into_iter().chain([STRONG, Shot { longer: 3, metal: 2.0, ..STRONG }, Shot { longer: -2, metal: 0.0, ..STRONG }]) {
                SHOT.set(shot);
                let (all, long) = two_pulls(&mut Recoil::new(3), gun);
                let (right, left) = (side(&all, 1), side(&all, 0));
                let fine = levels(&right, 3);
                let (most, before) = (top(&fine), top(&fine[..FIRST - 5]));
                let blow = top(&fine[FIRST..FIRST + 70]);
                let quiet = fine[FIRST..FIRST + long as usize].iter().filter(|x| **x < 30.0).count();
                let end = FIRST + long as usize + if shot.echo > 0.0 { 700 } else { 400 };
                println!("{:?} {:+} {:?}: {most:.1} dB, blow {blow:.1}, before {before:.1}, quiet for {quiet} of {long:.0} ms", shot.way, shot.longer, gun.0);
                assert!(most - blow < 1.5 && before < 9.0 && most > 42.5 && top(&fine[end..end + 100]) < 10.0, "{shot:?} {:?}", gun.0);
                assert!(gun.3 == 0 || quiet as f64 > 0.25 * long, "{shot:?} {:?}: {quiet} of {long}", gun.0);
                assert!(gun.3 > 0 || right[..48 * (FIRST + 40)] == left[..48 * (FIRST + 40)], "{shot:?} {:?}: both hands", gun.0);
            }
        }
        silent();
    }

    /// A strong blow moves the shell with more force than the two dry ones, and it is felt more strongly over 25 and 100 ms, with every gun. It
    /// begins at once, and stops at once.
    #[test]
    fn a_strong_blow_has_the_most_force() {
        for gun in GUNS {
            let felt = |shot: Shot| {
                SHOT.set(shot);
                let right = side(&two_pulls(&mut Recoil::new(3), gun).0, 1);
                let part = &right[48 * (FIRST - 60)..48 * (FIRST + 90)];
                let force = shell(part).iter().fold(0.0f64, |top, x| top.max(x.abs()));
                let fine = levels(&right, 3);
                let on = (FIRST - 20..FIRST + 90).filter(|&ms| fine[ms] > 30.0).count();
                (force, top(&levels(part, 25)), top(&levels(part, 100)), on)
            };
            let (dry, strong) = (felt(DRY), felt(Shot { metal: 0.0, slide: 0.0, ..STRONG }));
            println!("{:?}: {:.1} m/s2, {:.1} dB over 25 ms, {:.1} over 100; strong: {:.1} m/s2, {:.1}, {:.1}, on for {} ms", gun.0, dry.0, dry.1, dry.2, strong.0, strong.1, strong.2, strong.3);
            assert!(strong.0 > 12.5 && strong.0 > 1.2 * dry.0 && strong.1 > dry.1 + 0.7, "{:?}", gun.0);
            assert!(gun.3 > 0 || strong.3 < 52, "{:?}", gun.0);
        }
        silent();
    }

    /// The versions with one blow: the strongest movement of each round leads backwards, into the hands. Where the slide or the bolt locks, that is a click
    /// in the right hand, after the blow and before the echo, and it stands out from both.
    #[test]
    fn the_slide_clicks_between_the_blow_and_the_echo() {
        use super::super::push::tests::{played, ways};
        for gun in GUNS {
            // The player usually releases R2 before the last round, as the title is late.
            for (longer, slide, lets_go) in [(0, 0.0, -50.0), (0, 1.0, -50.0), (1, 1.0, -50.0), (0, 1.0, 60.0)] {
                SHOT.set(Shot { echo: 1.0, longer, slide, ..STRONG });
                let (all, long) = two_pulls_until(&mut Recoil::new(3), gun, if gun.3 > 0 { lets_go } else { 60.0 });
                let (right, left) = (side(&all, 1), side(&all, 0));
                let [back, forth] = ways(&played(&left[48 * (FIRST - 60)..48 * (FIRST + long as usize + 120)]));
                let (fine, other) = (levels(&right, 3), levels(&left, 3));
                // From the end of the last blow on, the click is what only the right hand feels.
                let from = FIRST + long as usize + 30;
                let click = (from..from + 220).filter(|&ms| fine[ms] > other[ms] + 12.0).max_by(|&a, &b| fine[a].total_cmp(&fine[b]));
                let begin = (FIRST - 20 + long as usize..).find(|&ms| fine[ms] > 35.0).unwrap();
                println!("{:?} {longer:+} {slide} {lets_go:+}: {back:.1} m/s2 backwards, {forth:.1} forwards; {:.1} dB over 3 ms; the click {:?}", gun.0, top(&fine), click.map(|ms| (ms - begin, fine[ms])));
                assert!(back > 1.05 * forth && click.is_some() == (slide > 0.0 && locks(gun.0)), "{:?} {longer}", gun.0);
                if let Some(click) = click {
                    assert!(fine[click] > 37.0 && (if gun.3 == 0 || lets_go < 0.0 { 42..80 } else { 42..220 }).contains(&(click - begin)), "{:?} {longer}", gun.0);
                }
            }
        }
        silent();
    }

    /// The echo follows a single shot and the last round of a burst, and is weaker than either.
    #[test]
    fn the_echo_comes_after_the_last_round() {
        for gun in [GUNS[0], GUNS[4]] {
            let [without, with] = [0.0, 1.0].map(|echo| {
                SHOT.set(Shot { echo, slide: 0.0, ..STRONG });
                let (all, long) = two_pulls(&mut Recoil::new(3), gun);
                let felt = levels(&side(&all, 1), 25);
                let end = FIRST + long as usize;
                [top(&felt[FIRST..end + 40]), top(&felt[end + 150..end + 250]), top(&felt[end + 620..end + 700])]
            });
            println!("{:?}: {without:.1?}, with the echo {with:.1?}", gun.0);
            assert!((with[0] - without[0]).abs() < 2.0 && with[1] > without[1] + 6.0 && with[1] > 18.0 && with[1] < with[0] - 8.0 && with[2] < 10.0, "{:?}", gun.0);
        }
        silent();
    }

    /// Without the punch a shot is one dry blow, harder for a larger gun, and the click of the bolt. With more of it the metal rings for longer,
    /// and the blows of a burst are heavier.
    #[test]
    fn the_punch_is_what_follows_the_first_blow() {
        let felt = |gun: (Gun, u32, u32, u8), punch: f32| {
            let mut recoil = Recoil::new(3);
            recoil.how.punch = punch;
            let right = side(&two_pulls(&mut recoil, gun).0, 1);
            let fine = levels(&right, 3);
            (top(&fine[..FIRST + 60]), fine[FIRST - 5..FIRST + 250].iter().filter(|x| **x > 25.0).count(), top(&levels(&right, 200)))
        };
        for gun in GUNS {
            let [(dry, short, least), (all, usual, force), (_, long, most)] = [0.0, 1.0, 3.0].map(|punch| felt(gun, punch));
            println!("{:?}: {dry:.1} dB for {short} ms, {all:.1} for {usual} ms, for {long} ms; over 200 ms {least:.1}, {force:.1}, {most:.1} dB", gun.0);
            assert!(short < usual && usual < long && force > least + 0.7 && most > force + 0.4, "{:?}", gun.0);
            assert!((all - dry) < 3.0 && dry > 45.5, "{:?}", gun.0);
        }
        let [small, large] = [(Gun::Single, 0xA0F6_D6A7, group::PISTOL, 0), GUNS[2]].map(|gun| felt(gun, 0.0).0);
        assert!(large > small + 2.0, "{small} {large}");
        silent();
    }

    /// All rounds of a burst are alike, and the same in both hands.
    #[test]
    fn a_burst_is_steady() {
        let mut recoil = Recoil::new(3);
        let (all, each) = hand(&mut recoil, Gun::Light, 13, &[Pull { apart: &[77; 20], lets_go: 40.0 }]);
        // The first 14 ms from the start of a blow. The output starts 0.5 s before the first round, and the shell moves later than
        // the drive.
        let force = |hand: usize, n: usize| {
            let from = ((500.0 + each[0][1][n] - SHELL as f64 / 1000.0) * 48.0) as usize - hammer::PEAK as usize;
            all[from..from + 672].iter().map(|x| x[hand] * x[hand]).sum::<f32>().sqrt()
        };
        let forces: Vec<f32> = (1..20).map(|n| force(1, n)).collect();
        let [least, most] = [f32::min, f32::max].map(|of| forces.iter().copied().reduce(of).unwrap());
        assert!(most < 1.2 * least && (0..20).all(|n| force(0, n) == force(1, n)), "{least} {most}");
        silent();
    }

    /// The range of the actuators is limited: a higher strength does not exceed it, but is felt more up to 200%.
    #[test]
    fn turned_up_it_stays_within_the_range() {
        for gun in GUNS {
            let all = [0.25, 0.5, 1.0, 1.5, 2.0, 3.0].map(|strong| {
                let mut recoil = Recoil::new(3);
                recoil.how.strong = strong;
                top(&levels(&side(&two_pulls(&mut recoil, gun).0, 1), 100))
            });
            println!("{:?}: {all:.1?}", gun.0);
            assert!(all[..3].windows(2).all(|w| w[1] > w[0] + 4.0) && all[3] > all[2] + 0.4 && all[3..].windows(2).all(|w| w[1] > w[0] - 0.3), "{:?}: {all:?}", gun.0);
        }
        silent();
    }

    /// The weight of a gun follows its calibre; an unknown one has that of its class.
    #[test]
    fn each_gun_has_a_weight_of_its_own() {
        let felt = |hash: u32| top(&levels(&side(&two_pulls(&mut Recoil::new(3), (Gun::Single, hash, group::PISTOL, 0)).0, 1), 100));
        const UNKNOWN: u32 = 1;
        let own = [0xA0F6_D6A7, UNKNOWN, 0x9FCA_D864, 0x29EB_8AE0].map(felt);
        println!("{own:?}");
        assert!(own.windows(2).all(|w| w[1] > w[0] + 0.2) && own[3] > own[0] + 2.0);
        let of = |gun: Gun, group: u32| Size::of(gun, guns::kind(group), UNKNOWN);
        assert_eq!([of(Gun::Single, group::PISTOL), of(Gun::Single, group::RIFLE), of(Gun::Revolver, group::REVOLVER), of(Gun::Launcher, group::LAUNCHER)], [Size::Medium, Size::Large, Size::Large, Size::Huge]);
        silent();
    }

    /// The sound of a round is asked for once, while it can still come, and the next round of the same gun has it.
    #[test]
    fn the_sound_of_a_round_is_kept_for_the_next_one() {
        let mut recoil = Recoil::new(3);
        recoil.sounds = true;
        let round = |n: u64, at: f64| Round { n, at, hash: 77, gun: Gun::Single, kind: guns::kind(group::PISTOL), rate: 0, by_r2: true };
        recoil.step(240, 1_000_000, 230, [round(5, 1_000_000.0)].into_iter());
        assert!(recoil.told.pushes == 1 && !recoil.comes(4) && recoil.comes(5) && !recoil.comes(5));
        let mut i = 0;
        recoil.learns(9600, |part| part.iter_mut().for_each(|x| { i += 1; *x = [0.02 * (i as f32 * 0.03).sin(); 2] }));
        (0..99).for_each(|_| recoil.learns(240, |part| part.fill([0.0; 2])));
        assert!(recoil.metals.knows(77) && !recoil.metals.knows(78));
        // The second one has none in time.
        recoil.step(240, 2_000_000, 230, [round(6, 2_000_000.0)].into_iter());
        recoil.step(240, 2_260_000, 0, [].into_iter());
        assert!(!recoil.comes(6));
        // Nothing is kept without a need for it.
        for (how, sounds, needs) in [(recoil.how, true, true), (recoil.how, false, false), (How { punch: 0.0, ..recoil.how }, true, false), (How { strong: 0.0, ..recoil.how }, true, false)] {
            recoil.turn(240, how, sounds);
            assert_eq!(recoil.listens(), needs, "{how:?} {sounds}");
        }
        silent();
    }

    /// From the menu, one round of the gun that was in the hand last is fired, or a short burst of one that fires on. R2 does not push, and nothing is
    /// fired while the recoil is off.
    #[test]
    fn a_style_is_felt_as_it_is_chosen() {
        use crate::settings;
        let _one = super::super::tests::one();
        silent();
        settings::reset();
        for (group, rate, rounds) in [(group::PISTOL, None, 1), (group::RIFLE, Some(10), BURST)] {
            in_hand(7, group, rate.is_some());
            let mut recoil = Recoil::new(3);
            let mut fires = || {
                let before = NEXT.load(Relaxed);
                sample();
                let mut top = 0.0f32;
                for _ in 0..70 {
                    let mut block = [[0.0; 2]; 480];
                    recoil.turn(480, How { strong: 1.0, punch: 1.0 }, true);
                    recoil.add(&mut block, 1.0);
                    top = block.iter().flatten().fold(top, |top, x| top.max(x.abs()));
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert!(!recoil.plays() && NEXT.load(Relaxed) == before);
                (std::mem::take(&mut recoil.told).pushes, top)
            };
            assert_eq!(fires(), (0, 0.0), "nothing plays");
            super::super::now_is(super::super::Is::Plays);
            let (pushes, top) = fires();
            assert!((rounds..=rounds + u32::from(rounds > 1)).contains(&pushes) && top > 0.9, "{pushes} {top}");
            settings::set(settings::HAPTICS_SHOTS, 0);
            assert_eq!(fires(), (0, 0.0), "the shots are off");
            settings::reset();
            super::super::now_is(super::super::Is::Off);
        }
        HAND.iter().for_each(|x| x.store(0, Relaxed));
        silent();
    }

    /// In a vehicle a gun is fired with another button, so the position of R2 does not matter.
    #[test]
    fn in_a_vehicle_r2_does_not_end_a_burst() {
        let round = |at: f64| Round { n: 0, at, hash: 9, gun: Gun::Rifle, kind: 0, rate: 10, by_r2: false };
        let mut recoil = Recoil::new(3);
        for i in 0..100u64 {
            let now = 1_000_000 + 10_000 * i;
            recoil.step(480, now, 0, (0..5).map(|n| round(1_000_000.0 + 100_000.0 * f64::from(n))).filter(|r| (now as f64 - 10_000.0..now as f64).contains(&r.at)).collect::<Vec<_>>().into_iter());
        }
        assert!(recoil.fire.is_none() && recoil.known[0].stops == 0);
        silent();
    }

    #[test]
    fn reports_of_the_script_are_transferred_unchanged() {
        let from = WENT.load(Relaxed);
        round(0xDEAD_BEEF, group::HEAVY, Some(10), false);
        round(0x1234_5678, group::REVOLVER, None, true);
        let [a, b] = [went(from), went(from + 1)];
        assert_eq!((a.hash, a.gun, a.kind, a.rate, a.by_r2), (0xDEAD_BEEF, Gun::Heavy, guns::kind(group::HEAVY), 10, false));
        assert_eq!((b.hash, b.gun, b.kind, b.rate, b.by_r2), (0x1234_5678, Gun::Revolver, guns::kind(group::REVOLVER), 0, true));
        assert!(b.at >= a.at && a.at > 0.0);
        // The last push of R2 is the most recent one in the past, not a scheduled one.
        silent();
        assert_eq!(kicked(), None);
        let now = micros();
        KICKS.iter().zip([now, now + 60_000_000, 1]).for_each(|(k, at)| k.store(at, Relaxed));
        assert!(kicked().is_some_and(|(n, ago)| n == NEXT.load(Relaxed).wrapping_sub(1) && ago < Duration::from_secs(20)));
        silent();
        // The push is raised to the maximum strength at its position; any other effect on R2 remains unchanged.
        let push = |strength| Trigger::Feedback { position: 5, strength };
        assert_eq!(throws(Some(encode(push(3))), push(3)), Some(encode(push(8))));
        let wall = Some(encode(Trigger::Weapon { start: 2, end: 3, strength: 4 }));
        assert_eq!((throws(wall, push(3)), throws(None, push(3))), (wall, None));
        for (group, on, is) in [(group::PISTOL, true, Gun::Light), (group::SMG, false, Gun::Single), (group::SHOTGUN, true, Gun::Heavy), (group::SNIPER, false, Gun::Sniper), (group::LAUNCHER, false, Gun::Launcher), (0x1234, false, Gun::Single), (group::RIFLE, true, Gun::Rifle)] {
            assert_eq!(Gun::of(7, group, on), is);
        }
        assert_eq!(Gun::of(FF_50, group::SNIPER, false), Gun::Fifty);
    }

    /// Each kind of gun has its own strength: above 100% its push is heavier, and at 0 there is none, neither in the
    /// actuators nor of R2. The other kinds are unchanged.
    #[test]
    fn the_strength_of_a_kind_of_gun_applies_to_its_rounds_only() {
        use crate::settings;
        let _one = super::super::tests::one();
        silent();
        settings::reset();
        // The click of the slide leaves room for the metal at half the strength.
        SHOT.set(Shot { slide: 0.0, ..DRY });
        let fires = |group: u32, rate: Option<u8>| {
            let mut recoil = Recoil::new(3);
            let before = NEXT.load(Relaxed);
            round(7, group, rate, false);
            let mut all = Vec::new();
            for _ in 0..12 {
                let mut block = [[0.0; 2]; 480];
                recoil.turn(480, How { strong: 1.0, punch: 1.0 }, true);
                recoil.add(&mut block, 1.0);
                all.extend(block);
            }
            (all, NEXT.load(Relaxed) - before)
        };
        let guns = [(group::PISTOL, None), (group::RIFLE, None), (group::PISTOL, Some(1)), (group::SMG, Some(1)), (group::RIFLE, Some(1))];
        let all = || guns.map(|(group, rate)| fires(group, rate));
        let top = |of: &(Vec<[f32; 2]>, u32)| of.0.iter().flatten().fold(0.0f32, |top, x| top.max(x.abs()));
        let work = |of: &(Vec<[f32; 2]>, u32)| of.0.iter().map(|x| x[1] * x[1]).sum::<f32>();
        let usual = all();
        assert!(usual.iter().all(|gun| top(gun) > 0.5 && gun.1 > 0));
        settings::read_for_tests("haptics_shots_pistols = off\r\n");
        assert_eq!(all(), usual, "the switch is off");
        // An automatic pistol is a pistol, although its recoil is that of a submachine gun.
        for (choice, by) in [("off", 0.0), ("50%", 0.5), ("200%", 2.0)] {
            settings::read_for_tests(&format!("haptics_shots_each = on\r\nhaptics_shots_pistols = {choice}\r\n"));
            let now = all();
            assert!([1, 3, 4].iter().all(|&n| now[n] == usual[n]), "{choice}: the other guns");
            for n in [0, 2] {
                if by == 0.0 {
                    assert_eq!((top(&now[n]), now[n].1), (0.0, 0));
                } else if by < 1.0 {
                    assert!((top(&now[n]) / top(&usual[n]) - by).abs() < 1e-3);
                } else {
                    assert!(work(&now[n]) > 1.1 * work(&usual[n]) && top(&now[n]) < 1.5 * top(&usual[n]), "{} {}", work(&now[n]) / work(&usual[n]), top(&now[n]) / top(&usual[n]));
                }
            }
        }
        // With the recoil of the gun in hand switched off, R2 is pushed as without the recoil. The title's sound of a
        // round before that is still replaced.
        super::super::now_is(super::super::Is::Plays);
        round(7, group::RIFLE, None, false);
        let on = |group: u32| { crate::title::as_if(false, (7, group), [None; 2]); (on(), takes()) };
        settings::read_for_tests("haptics_shots_each = on\r\nhaptics_shots_pistols = off\r\n");
        assert_eq!([on(group::PISTOL), on(group::RIFLE), on(0)], [(false, true), (true, true), (true, true)]);
        settings::read_for_tests("haptics_shots_each = off\r\n");
        assert_eq!(on(group::PISTOL), (true, true));
        super::super::now_is(super::super::Is::Off);
        guns::tests::unarmed();
        settings::reset();
        silent();
    }

    /// During automatic fire R2 is held so firmly that its push does not move it (measured for 86 bursts). Releasing R2
    /// must not be taken for the movement caused by a push.
    #[test]
    fn releasing_r2_is_not_taken_for_the_movement_of_a_push() {
        silent();
        let mut looks = Looks::default();
        for (n, lasts) in (0u64..).zip([40, 90, 130, 60, 90, 90]) {
            let told = 1_000_000 * (n + 1);
            looks.add(told);
            for ms in 0..400u64 {
                let out = (255 * ms.saturating_sub(25) / lasts).min(255) as u8;
                said(told + 1000 * ms, 255 - out);
                if ms % 10 == 0 {
                    looks.step(told + 1000 * ms);
                }
            }
        }
        assert!(looks.waits.is_empty() && looks.found.is_empty(), "{:?}", looks.found);
        silent();
    }

    /// A controller whose reports follow the commands to R2 with a given latency, as after a stall of the PC. The movement of its shell does
    /// not matter.
    #[test]
    fn the_latency_of_r2_is_measured_by_the_controllers_reports() {
        silent();
        let rounds: Vec<Round> = (0..60).map(|n| Round { n: 0, at: 1_000_000.0 + 66_700.0 * f64::from(n), hash: 7, gun: Gun::Light, kind: 0, rate: 15, by_r2: true }).collect();
        let given = |mut each: Option<&mut dyn FnMut(u64)>| {
            let mut recoil = Recoil::new(3);
            for i in 0..530u64 {
                let now = 10_000 * i;
                recoil.step(480, now, 255, rounds.iter().filter(|r| (now as f64 - 10_000.0..now as f64).contains(&r.at)).copied().collect::<Vec<_>>().into_iter());
                recoil.add(&mut [[0.0; 2]; 480], 1.0);
                if let Some(each) = &mut each {
                    (now..now + 10_000).step_by(1000).for_each(each);
                }
            }
            recoil.looks.told()
        };
        assert_eq!((given(None), palm(), finger()), (None, SHELL, FINGER), "a controller without reports");
        for late in [21_000u64, 9_000, 33_000, 14_000] {
            silent();
            let told = given(Some(&mut |now: u64| {
                // R2 is pushed out from 255 to 150 within 12 ms, stays there for 20 ms, and returns within 13 ms.
                let out = KICKS.iter().filter_map(|k| now.checked_sub(k.load(Relaxed) + late).filter(|_| k.load(Relaxed) > 0)).filter(|t| *t < 45_000).map(|t| (t as f32 / 12_000.0).min(1.0).min((45_000 - t) as f32 / 13_000.0)).fold(0.0, f32::max);
                said(now, 255 - (105.0 * out) as u8);
            }));
            assert!(finger().abs_diff(late) <= 2500 && palm() == SHELL, "{late}: {}", finger());
            assert!(told.is_some_and(|t| t.contains("the controller's reports")));
        }
        silent();
    }
}
