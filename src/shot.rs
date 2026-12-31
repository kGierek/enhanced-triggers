//! Position of R2 at which the gun fires, so that a wall ends there or just before it; and the rounds as they are
//! fired, for the push that each of them gives R2 ([`crate::trigger::kick`]).
//!
//! The title registers R2 as the attack input from a certain position on, which differs between launchers: three
//! quarters of the travel with most of them (measured in 37 pulls: never below 0.75), but 40% with at least one
//! (measured in 36 pulls: not yet at 99 of 255, registered by 102). With the latter, every wall that ends further in
//! ends after the shot, which is perceptible: a pistol fires slightly before the click. The position is therefore
//! determined at run time from two sources: the title, whether the attack input is active, once per frame of its
//! script; and the controller, the position of R2 and whether the finger is inside the wall or through it, in each of
//! its reports.
//!
//! The position also differs between guns: with the same launcher, the title can register a pistol's pull at 40%, and
//! that of another gun not yet at 75%. It is therefore determined for each gun from its own pulls, and kept for the
//! current run of the game only.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::trigger::{self, Shot};
use crate::vh::Api;

/// GET_CONTROL_NORMAL (pad 0, control) -> float: 0 until the title registers R2 as the attack input. The controls:
/// INPUT_ATTACK, the same as in the companion mod Berserk, and for L2 INPUT_AIM, identified by its name.
const NORMAL: u64 = 0xACD8_4A9C_13C3_6472;
const ATTACK: u64 = 0x07CE_1E61;
const AIM: u64 = 0xF84F_A74F;

/// Whether this is a diagnostic build, which logs each pull and the effect of the pushes.
const TEST: bool = option_env!("ET_TEST").is_some();

// ---- Reports of the controller, on the thread that reads them --------------

/// Whether the reports have to be evaluated.
static WATCHED: AtomicBool = AtomicBool::new(false);
/// Lowest and highest position of R2 since the script last read them.
static SPAN: [AtomicU8; 2] = [AtomicU8::new(u8::MAX), AtomicU8::new(0)];
/// The wall in the current pull: the position at which the finger entered it, the highest position inside it, and the
/// position at which the finger was through (0: not yet); and whether the controller has reported a wall.
static WALL: [AtomicU8; 3] = [const { AtomicU8::new(0) }; 3];
static THERE: AtomicBool = AtomicBool::new(false);
/// The kind of the wall that the finger has entered. And the last two values of [`WALL`] from the previous pull, for a
/// weapon's pull only: after a complete pull, they also cover a wall that ends after the shot.
static KIND: AtomicU8 = AtomicU8::new(0);
static LAST: [AtomicU8; 2] = [const { AtomicU8::new(0) }; 2];
/// R2 is pulled; and the wall was replaced by another effect during this pull, a push or none, so that the rest of the
/// pull cannot be evaluated.
static DOWN: AtomicBool = AtomicBool::new(false);
static SPOILT: AtomicBool = AtomicBool::new(false);
/// Below this position R2 counts as released, and the next pull begins.
const LET_GO: u8 = 25;

/// Called with R2 from each report of the controller, and with the effect on R2 that the report states: its kind (1 a
/// resistance, 2 a weapon's pull) and its status (1: the finger is inside it; 2: it is through a weapon's pull).
pub(crate) fn pulled(r2: u8, (kind, status): (u8, u8)) {
    if !WATCHED.load(Relaxed) {
        return;
    }
    SPAN[0].fetch_min(r2, Relaxed);
    SPAN[1].fetch_max(r2, Relaxed);
    let [into, held, gave] = WALL.each_ref().map(|w| w.load(Relaxed));
    let wall = matches!(kind, 1 | 2);
    if r2 < LET_GO {
        if DOWN.swap(false, Relaxed) {
            let told = if into != 0 && KIND.load(Relaxed) == 2 { [held, gave] } else { [0; 2] };
            LAST.iter().zip(told).for_each(|(to, at)| to.store(at, Relaxed));
        }
        WALL.iter().for_each(|w| w.store(0, Relaxed));
        THERE.store(wall, Relaxed);
        SPOILT.store(false, Relaxed);
        return;
    }
    DOWN.store(true, Relaxed);
    // The effect was replaced or removed: the finger did not get through it.
    if into != 0 && KIND.load(Relaxed) != kind {
        SPOILT.store(true, Relaxed);
    }
    if !wall || gave != 0 || SPOILT.load(Relaxed) {
        return;
    }
    THERE.store(true, Relaxed);
    if status == 1 {
        if into == 0 {
            WALL[0].store(r2, Relaxed);
            KIND.store(kind, Relaxed);
        }
        WALL[1].store(held.max(r2), Relaxed);
    } else if (kind, status) == (2, 2) || kind == 1 && into != 0 && r2 >= held {
        // A thin wall can be passed between two reports; it still counts as entered.
        if into == 0 {
            WALL[0].store(r2, Relaxed);
            KIND.store(kind, Relaxed);
        }
        WALL[2].store(r2, Relaxed);
    }
}

/// Lowest and highest position of R2 since the last call (its current position if there was no report), and the wall in
/// the current pull.
fn looked(now: u8) -> ([u8; 2], Wall) {
    let span = [SPAN[0].swap(u8::MAX, Relaxed), SPAN[1].swap(0, Relaxed)];
    let span = if span[0] > span[1] { [now; 2] } else { span };
    let [into, held, gave] = WALL.each_ref().map(|w| w.load(Relaxed));
    (span, Wall { there: THERE.load(Relaxed), into, held, gave })
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Wall {
    there: bool,
    into: u8,
    held: u8,
    gave: u8,
}

// ---- Evaluation, in the script ---------------------------------------------

/// One frame of the script.
#[derive(Clone, Copy, Debug)]
struct Frame {
    ms: u64,
    /// Lowest and highest position of R2 in this frame.
    span: [u8; 2],
    wall: Wall,
    /// The title requests a weapon's pull on R2: the gun can fire.
    armed: bool,
    /// The attack input is active in the title.
    taken: bool,
}

/// What a pull shows about the wall that was on R2.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Says {
    /// The gun fired while the finger was still inside the wall, or in front of it.
    Early,
    /// The wall ended before the shot; and by more than one zone.
    Late,
    TooLate,
}

/// The title has just registered a pull. `not_yet`: the highest position of R2 at which it had not done so yet; `by`:
/// the highest position by the time it had.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Taken {
    says: Option<Says>,
    not_yet: u8,
    by: u8,
    wall: Wall,
}

/// Maximum age of the value of R2 that the title evaluates, relative to the frame in which it reports the result: the
/// delay of the launcher (ms).
const OLD: u64 = 15;
/// More than one zone, whichever width the controller's zones have.
const ZONE: u8 = 30;

/// The current pull.
#[derive(Clone, Copy)]
struct Pull {
    /// Whether the pull can be evaluated: it began with R2 released and a weapon's pull on it, which has been there
    /// without interruption since.
    counts: bool,
    not_yet: u8,
    over: bool,
}

struct Watch {
    /// The last frames, the newest one last: the time of each (ms), and the lowest and highest position of R2 in it.
    frames: [(u64, [u8; 2]); 8],
    pull: Option<Pull>,
    /// R2 was released with a weapon's pull on it.
    ready: bool,
}

impl Watch {
    const NEW: Self = Self { frames: [(0, [0; 2]); 8], pull: None, ready: false };

    fn step(&mut self, f: Frame) -> Option<Taken> {
        let before = self.frames[7].0;
        self.frames.rotate_left(1);
        self.frames[7] = (f.ms, f.span);
        if f.span[1] < LET_GO {
            (self.pull, self.ready) = (None, f.armed);
            return None;
        }
        // The value that the title evaluated for this frame is within the range of these frames.
        let these = self.frames.iter().filter(|(at, _)| *at + OLD > before);
        let [least, most] = these.fold([u8::MAX, 0], |[l, m], (_, s)| [l.min(s[0]), m.max(s[1])]);
        let pull = self.pull.get_or_insert(Pull { counts: self.ready, not_yet: 0, over: false });
        if pull.over {
            return None;
        }
        if !f.taken {
            pull.counts &= f.armed;
            pull.not_yet = pull.not_yet.max(least);
            return None;
        }
        pull.over = true;
        let (not_yet, wall) = (pull.not_yet, f.wall);
        let says = match wall {
            Wall { there: false, .. } => None,
            Wall { gave: 0, .. } => Some(Says::Early),
            Wall { gave, .. } if not_yet > gave.saturating_add(ZONE) => Some(Says::TooLate),
            Wall { gave, .. } if not_yet > gave => Some(Says::Late),
            // Both happened between two samples: their order is unknown, and the difference is not perceptible.
            _ => None,
        };
        pull.counts.then_some(Taken { says, not_yet, by: most, wall })
    }
}

/// The two types of walls: a weapon's pull, and a resistance per zone. The controller ends them at different positions.
pub(crate) const PULL: usize = 0;
pub(crate) const ZONES: usize = 1;

/// The controller's zones are ninths of the travel: a wall that begins in zone 3 is perceptible from 86 of 255 on
/// (measured in 26 pulls).
const NINTH: f32 = 255.0 / 9.0;
/// For each type of wall, the distance from the beginning of its end zone to the position at which the resistance ends,
/// until the controller's reports give a better value. Measured: a weapon's pull that ends in zone 5 still held at 150
/// of 255 and had ended at 162.
const GIVES: [f32; 2] = [14.0, 2.0];
/// Limits of that distance.
const WITHIN: [f32; 2] = [-26.0, 30.0];

/// Position at which the title fires if nothing is known: three quarters of the travel. And the launchers that are
/// known to differ, with the weapon group for which the position was measured.
const USUAL: u8 = 191;
const KNOWN: [(&str, u32, u8); 1] = [("darner.exe", crate::trigger::group::PISTOL, 101)];

/// Range in which the title fires, by several pulls. Each pull is given as the position at which the title had not
/// registered it yet, and the position by which it had. Returns the range that most of them have in common, three at
/// least.
fn place(pulls: &[[u8; 2]]) -> Option<[u8; 2]> {
    let mut marks: Vec<u8> = pulls.iter().flatten().copied().collect();
    marks.sort_unstable();
    marks.dedup();
    let between = marks.windows(2).map(|w| ([w[0], w[1]], pulls.iter().filter(|p| p[0] <= w[0] && w[1] <= p[1]).count()));
    between.max_by_key(|b| b.1).filter(|b| b.1 >= 3).map(|b| b.0)
}

/// Position at which the title fires: by the pulls of a gun, otherwise the assumed one.
fn at(pulls: &[[u8; 2]], guess: Option<u8>) -> Option<u8> {
    let Some([not_yet, by]) = place(pulls) else { return guess };
    // The assumed position is kept as long as the pulls do not contradict it. Otherwise the result is close to the
    // limit that they set: fast pulls only give a wide range, and at low frame rates R2 can be fully pressed before the
    // title registers anything.
    let (was, near) = (guess.unwrap_or(USUAL), ((by - not_yet) / 2).min(12));
    Some(if was > by { by - near } else if was <= not_yet { not_yet + near + 1 } else { was })
}

/// End zone for a wall whose resistance ends `gives` behind the beginning of that zone: the one that comes closest to
/// the shot, preferably before it. `now`: the current end zone, which is kept unless another one is clearly better.
fn end_at(shot: u8, gives: f32, now: u8) -> u8 {
    let far = |end: u8| {
        let after = NINTH * f32::from(end) + gives - f32::from(shot);
        if after > 0.0 { 4.0 * after } else { -after }
    };
    let best = (3..=8).min_by(|&a, &b| far(a).total_cmp(&far(b))).unwrap_or(now);
    if far(best) + 5.0 < far(now) { best } else { now }
}

/// The data of a gun that is not in hand now, with its hash and its group.
struct Gun {
    hash: u32,
    group: u32,
    pulls: Vec<[u8; 2]>,
    many: u32,
    guess: Option<u8>,
    early: [u8; 9],
    shot: Shot,
}

struct Learnt {
    watch: Watch,
    /// Hash and group of the gun in hand. The fields below belong to it, except `known`, `gives` and `lines`. And the
    /// guns held before, the most recent one last.
    gun: (u32, u32),
    others: Vec<Gun>,
    /// Position at which the title fires with this launcher, for one weapon group, known by the launcher's name.
    known: Option<(u32, u8)>,
    /// The last pulls (see [`place`]), the newest one last, and the total number of pulls.
    pulls: Vec<[u8; 2]>,
    many: u32,
    /// The assumed position: that of another gun of the same group, or the one known for the launcher.
    guess: Option<u8>,
    /// As [`GIVES`], corrected by the controller's reports.
    gives: [f32; 2],
    /// By end zone: a counter of the pulls that the title registered while the finger was still inside a weapon's pull
    /// that ends there.
    early: [u8; 9],
    /// The result for walls and pushes; and whether there are new data since.
    shot: Shot,
    news: bool,
    lines: u32,
}

static LEARNT: Mutex<Learnt> = Mutex::new(Learnt::NEW);
/// [`Learnt::shot`], for the code that creates the effects.
static SHOT: [AtomicU16; 4] = {
    let Shot { ends, behind, push } = Shot::USUAL;
    [AtomicU16::new(ends[0] as u16), AtomicU16::new(ends[1] as u16), AtomicU16::new(behind), AtomicU16::new(push as u16)]
};

/// Position of R2 at which the gun in hand fires, as far as known.
static AT: AtomicU8 = AtomicU8::new(USUAL);
pub(crate) fn fires_at() -> u8 {
    AT.load(Relaxed)
}

/// The zones in which walls have to end and from which on pushes may begin.
pub(crate) fn shot() -> Shot {
    let [pull, zones, behind, push] = SHOT.each_ref().map(|s| s.load(Relaxed));
    Shot { ends: [pull as u8, zones as u8], behind, push: push as u8 }
}

/// Called at startup with the name of the program that has launched the title.
pub(crate) fn launcher(name: Option<&str>) {
    let known = name.and_then(|name| KNOWN.iter().find(|k| k.0.eq_ignore_ascii_case(name)));
    LEARNT.lock().unwrap_or_else(|e| e.into_inner()).known = known.map(|&(_, group, at)| (group, at));
}

impl Learnt {
    const NEW: Self = Self {
        watch: Watch::NEW, gun: (0, 0), others: Vec::new(), known: None, pulls: Vec::new(), many: 0, guess: None, gives: GIVES, early: [0; 9], shot: Shot::USUAL,
        news: false, lines: 0,
    };

    /// The gun in hand: uses its own data, otherwise the position of the last gun of its group, otherwise the one known
    /// for the launcher.
    fn takes(&mut self, gun: (u32, u32)) {
        if gun == self.gun {
            return;
        }
        let (hash, group) = std::mem::replace(&mut self.gun, gun);
        let was = Gun {
            hash, group, pulls: std::mem::take(&mut self.pulls), many: std::mem::take(&mut self.many), guess: self.guess, early: std::mem::take(&mut self.early), shot: self.shot,
        };
        self.others.retain(|g| g.hash != was.hash);
        self.others.push(was);
        (self.watch, self.news) = (Watch::NEW, false);
        if let Some(at) = self.others.iter().position(|g| g.hash == gun.0) {
            let Gun { pulls, many, guess, early, shot, .. } = self.others.remove(at);
            (self.pulls, self.many, self.guess, self.early, self.shot) = (pulls, many, guess, early, shot);
        } else {
            let like = self.others.iter().rev().find(|g| g.group == gun.1 && place(&g.pulls).is_some()).and_then(|g| at(&g.pulls, g.guess));
            self.guess = like.or(self.known.filter(|known| known.0 == gun.1).map(|known| known.1));
            self.shot = Shot::USUAL;
            self.moves();
        }
        self.tell();
    }

    /// Position at which the title fires: by the pulls, otherwise the assumed one.
    fn place(&self) -> Option<u8> {
        at(&self.pulls, self.guess)
    }

    /// Processes one frame. `wall`: the wall of this mod that is on R2 while the title requests a weapon's pull: its
    /// type and its end zone (None: there is none).
    fn step(&mut self, frame: Frame, wall: Option<(usize, u8)>) {
        let taken = self.watch.step(frame);
        if frame.span[1] < LET_GO && std::mem::take(&mut self.news) {
            let last = LAST.each_ref().map(|l| l.swap(0, Relaxed));
            if let Some((PULL, end)) = wall {
                self.feels(PULL, end, last);
                if TEST && self.many <= 15 {
                    tracing::info!("TEST wall: one that ends in zone {end} held at {} at most and was through at {} (0: never), so {:.0} behind its zone", last[0], last[1], self.gives[PULL]);
                }
            }
            // One or two pulls do not change anything.
            if self.pulls.len() >= 3 {
                self.moves();
                self.tell();
            }
        }
        let Some(taken) = taken else { return };
        if self.pulls.len() == 12 {
            self.pulls.remove(0);
        }
        self.pulls.push([taken.not_yet, taken.by]);
        (self.many, self.news) = (self.many + 1, true);
        if TEST && self.many <= 15 {
            let Taken { not_yet, by, wall: Wall { into, held, gave, .. }, says } = taken;
            let gives = if gave > 0 { format!("through at {gave}") } else { format!("still in it at {held}") };
            tracing::info!("TEST pull {} of {:#x}: R2 in the wall from {into}, {gives}; the title had it not yet at {not_yet}, by {by} it had ({says:?}, {wall:?}, the shot at {:?})", self.many, self.gun.0, self.place());
        }
        let Some((sort, end)) = wall else { return };
        self.feels(sort, end, [taken.wall.held, taken.wall.gave]);
        if sort == PULL && let Some(early) = self.early.get_mut(usize::from(end)) {
            match taken.says {
                Some(Says::Early) => *early = (*early + 1).min(6),
                Some(_) => *early = early.saturating_sub(2),
                None => {}
            }
        }
    }

    /// Evaluates the controller's reports about a wall that ends in this zone. `held`: the highest position at which
    /// the finger was still inside it; `gave`: the position at which it was through (0: none).
    fn feels(&mut self, sort: usize, end: u8, [held, gave]: [u8; 2]) {
        let begins = NINTH * f32::from(end);
        let gives = &mut self.gives[sort];
        if held > 0 {
            *gives = gives.max(f32::from(held) - begins);
        }
        if gave > 0 {
            *gives = gives.min(f32::from(gave) - begins);
        }
        *gives = gives.clamp(WITHIN[0], WITHIN[1]);
    }

    /// Updates the zones for walls and pushes from the current data.
    fn moves(&mut self) {
        let known = self.place();
        let at = known.unwrap_or(USUAL);
        let ends = [PULL, ZONES].map(|sort| end_at(at, self.gives[sort], self.shot.ends[sort]));
        // The end of a gun's own wall, which does not follow the shot, is changed only if it is more than one and a
        // half zones behind the shot, or if the gun has repeatedly fired before the click.
        let late = |end: u8| known.is_some_and(|at| NINTH * f32::from(end) + self.gives[PULL] > f32::from(at) + 1.5 * NINTH) || self.early[usize::from(end)] >= 3;
        let behind = (3..=8u8).filter(|&end| end > ends[PULL] && late(end)).fold(0, |all, end| all | 1 << end);
        // A push begins at least one whole zone behind the shot: a strong one moves the finger further out than its own
        // range, and if this releases the attack input, the returning finger fires again.
        let push = (f32::from(at) / NINTH + 1.0).ceil().clamp(4.0, 8.0) as u8;
        self.shot = Shot { ends, behind, push };
    }

    /// Makes the result available to the effects, and logs it.
    fn tell(&mut self) {
        AT.store(self.place().unwrap_or(USUAL), Relaxed);
        let Shot { ends, behind, push } = self.shot;
        if shot() == self.shot {
            return;
        }
        let new = [ends[0].into(), ends[1].into(), behind, push.into()];
        SHOT.iter().zip(new).for_each(|(to, n)| to.store(n, Relaxed));
        if self.lines < 20 {
            self.lines += 1;
            let how = if place(&self.pulls).is_some() { "by the pulls so far" } else if self.guess.is_some() { "as others of its kind here" } else { "not known yet" };
            tracing::info!("weapon: {:#x} fires at R2 {} of 255, {how}: walls give way in the zones {ends:?}, those that end behind it ({behind:#b}) too; pushes from zone {push} on", self.gun.0, self.place().unwrap_or(USUAL));
        }
    }
}

// ---- The rounds ------------------------------------------------------------

/// Time and weapon group of the last round; and the number of rounds.
static ROUND: Mutex<Option<(Instant, u32)>> = Mutex::new(None);
static ROUNDS: AtomicU32 = AtomicU32::new(0);

/// Called when the gun in hand fires a round in this frame.
pub(crate) fn round(group: u32) {
    let now = Instant::now();
    *ROUND.lock().unwrap_or_else(|e| e.into_inner()) = Some((now, group));
    ROUNDS.fetch_add(1, Relaxed);
    if TEST {
        let r2 = crate::pad::for_triggers().1[1];
        PUSHED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert((now, group, [r2, u8::MAX], false));
    }
}

/// Time since the last round, and its weapon group.
pub(crate) fn last_round() -> Option<(Duration, u32)> {
    let last = *ROUND.lock().unwrap_or_else(|e| e.into_inner());
    last.map(|(at, group)| (at.elapsed(), group))
}

/// Number of rounds fired so far.
pub(crate) fn rounds() -> u32 {
    ROUNDS.load(Relaxed)
}

/// Whether the push of the last round is on R2 now.
pub(crate) fn kicks() -> bool {
    last_round().is_some_and(|(ago, group)| ago < Duration::from_millis(trigger::kick(group, Shot::USUAL).1))
}

/// Whether the rounds of every gun have to be counted, not only those of automatic weapons.
pub(crate) fn counts() -> bool {
    let o = crate::settings::options();
    TEST || o.guns && o.bursts == trigger::KICKS || crate::jolts::hands() || crate::magic::counts()
}

/// Diagnostic builds: a round whose push is being examined: its time, its weapon group, the position of R2 at that time
/// and the lowest one since, and whether its frame is over.
static PUSHED: Mutex<Option<(Instant, u32, [u8; 2], bool)>> = Mutex::new(None);

/// Diagnostic builds: logs how far a push moves R2 out within 100 ms after the round. `least`: lowest position of R2 in
/// this frame.
fn pushed(least: u8) {
    static LINES: AtomicU32 = AtomicU32::new(0);
    let mut slot = PUSHED.lock().unwrap_or_else(|e| e.into_inner());
    let Some((at, group, r2, over)) = &mut *slot else { return };
    // In the frame of the round itself, R2 is still moving in.
    if !std::mem::replace(over, true) {
        return;
    }
    r2[1] = r2[1].min(least);
    if at.elapsed() >= Duration::from_millis(100) {
        if LINES.fetch_add(1, Relaxed) < 40 {
            tracing::info!("TEST round of a {}: R2 at {}, at least {} in the next 100 ms", crate::title::group_name(*group), r2[0], r2[1]);
        }
        *slot = None;
    }
}

/// Diagnostic builds: logs the position of L2 at which the title registers it as the aim input. The title's effect on
/// L2 does not show this: it is active as soon as the gun is in hand, even with L2 at 0.
fn aimed(api: &Api) {
    static WAS: [AtomicU8; 2] = [AtomicU8::new(u8::MAX), AtomicU8::new(1)];
    static LINES: AtomicU32 = AtomicU32::new(0);
    if !api.has(NORMAL) {
        return;
    }
    let (l2, aims) = (crate::pad::for_triggers().1[0], f32::from_bits(api.ask(NORMAL, &[0, AIM])[0] as u32) > 0.0);
    let (before, aimed) = (WAS[0].swap(l2, Relaxed), WAS[1].swap(aims.into(), Relaxed) != 0);
    if aims && !aimed && LINES.fetch_add(1, Relaxed) < 30 {
        tracing::info!("TEST aim: the title had L2 not yet at {before} of 255, and by {l2} it aims");
    }
}

/// Called by the script, every frame. `shoots`: a round is fired in this frame (None: not determined).
pub(crate) fn poll(api: &Api, gun: bool, shoots: Option<bool>) {
    let o = crate::settings::options();
    // Needed for the walls of this mod on R2, and for pushes.
    let asked = o.guns && (matches!(o.weapons, 1 | 2 | trigger::AT_THE_SHOT) || o.bursts >= 3) || crate::magic::counts() || crate::barrel::wanted();
    let on = gun && (asked || TEST) && !crate::title::driving();
    WATCHED.store(on, Relaxed);
    if !on {
        return;
    }
    let [l2, r2] = crate::pad::for_triggers().1;
    let (span, wall) = looked(r2);
    if crate::barrel::wanted() {
        crate::barrel::poll(l2, crate::barrel::aims(api, NORMAL, AIM));
    }
    if TEST {
        crate::second::logs();
        pushed(span[0]);
        aimed(api);
    }
    // Without that native, the round itself is used. It comes slightly later than the attack input, so the position
    // that is found can be too far in.
    let taken = if api.has(NORMAL) { f32::from_bits(api.ask(NORMAL, &[0, ATTACK])[0] as u32) > 0.0 } else { shoots == Some(true) };
    crate::sear::heard(taken);
    // While the title receives R2 from the simulated trigger (sear.rs), the position at which it fires by itself cannot
    // be determined.
    let armed = crate::title::pulls() && !crate::sear::tells();
    // SAFETY: only reads the clock.
    let ms = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    let mut learnt = LEARNT.lock().unwrap_or_else(|e| e.into_inner());
    learnt.takes((crate::title::gun().0, crate::title::r2_group()));
    let ours = if o.guns { trigger::wall_of(o, crate::title::r2_group(), shot()) } else { None };
    learnt.step(Frame { ms, span, wall, armed, taken }, ours);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trigger::group;

    /// Simulation of a finger, a controller with a wall, a launcher and the title, in steps of 1 ms.
    struct Range {
        /// Position of R2 at which the title fires; width of the controller's zones; and distance from the beginning of
        /// a wall's end zone to the end of its resistance.
        fires: f32,
        zone: f32,
        gives: f32,
        /// Age of the values that the launcher passes on (ms), and the frames per second.
        late: u64,
        fps: f32,
        /// The title keeps its weapon's pull on R2 when the gun fires.
        stays: bool,
    }

    const PAD: Range = Range { fires: 191.25, zone: NINTH, gives: 14.0, late: 2, fps: 60.0, stays: false };

    impl Range {
        /// Pulls R2 `n` times at `speed` (of 255 per second; a third of it inside the wall, three times as fast behind
        /// it). Returns the end zone of the wall in each pull. `own`: end zone of a gun's own wall; None: a wall of the
        /// type `sort` that follows the shot.
        fn shoot(&self, learnt: &mut Learnt, from: &mut u64, sort: usize, own: Option<u8>, n: usize, speed: f32) -> Vec<u8> {
            let mut ends = Vec::new();
            let mut dice = 7u32 + speed as u32 + self.fps as u32;
            let mut roll = || { dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (dice >> 16) as f32 / 65_535.0 };
            for _ in 0..n {
                let end = match own {
                    Some(own) if learnt.shot.behind >> own & 1 != 0 => learnt.shot.ends[PULL],
                    Some(own) => own,
                    None => learnt.shot.ends[sort],
                };
                ends.push(end);
                let gives = self.zone * f32::from(end) + self.gives;
                let there = Wall { there: true, ..Wall::default() };
                let (mut r2, mut past, mut span, mut wall) = (0.0f32, vec![0.0f32; 60], [u8::MAX, 0u8], there);
                let (speed, mut next, mut fired, mut held, mut rests) = (speed * (0.8 + 0.4 * roll()), *from as f32, false, 0, 0);
                let start = *from + 40 + (roll() * 40.0) as u64;
                loop {
                    *from += 1;
                    let ms = *from;
                    let through = r2 >= gives;
                    // When the gun fires, the title removes its weapon's pull, and the wall with it.
                    let on = !fired || self.stays;
                    let slow = if through { 3.0 } else if on && r2 >= gives - 2.0 * self.zone { 0.33 } else { 1.0 };
                    if held > 150 { r2 = (r2 - 3.0).max(0.0) } else if ms > start { r2 = (r2 + speed * slow / 1000.0).min(255.0) }
                    held += u32::from(r2 >= 255.0 || held > 0);
                    past.push(r2);
                    let at = r2 as u8;
                    span = [span[0].min(at), span[1].max(at)];
                    // As in `pulled`.
                    let status = u8::from(on && !through && r2 >= gives - 2.0 * self.zone);
                    if at < LET_GO {
                        if wall.into != 0 {
                            LAST.iter().zip([wall.held, wall.gave]).for_each(|(to, at)| to.store(at, Relaxed));
                        }
                        wall = there;
                    } else if on && wall.gave == 0 {
                        if status == 1 {
                            wall = Wall { into: if wall.into == 0 { at } else { wall.into }, held: wall.held.max(at), ..wall };
                        } else if wall.into != 0 && at >= wall.held {
                            wall.gave = at;
                        }
                    }
                    if ms as f32 >= next {
                        next += 1000.0 / self.fps * (0.8 + 0.4 * roll());
                        // The title has read the launcher's value at the beginning of its frame, a few ms ago.
                        let seen = past[past.len() - 1 - self.late as usize - (roll() * 4.0) as usize];
                        let taken = seen >= self.fires;
                        learnt.step(Frame { ms, span, wall, armed: !fired || self.stays, taken }, Some((sort, end)));
                        fired |= taken;
                        span = [at; 2];
                    }
                    // R2 rests for some frames before the next pull, as the wall can change only then.
                    rests += u32::from(held > 150 && r2 <= 0.0);
                    if rests > 120 {
                        break;
                    }
                }
                *from += 60;
            }
            ends
        }

        /// `n` pulls with a wall that follows the shot, starting without any data.
        fn learns(&self, sort: usize, n: usize, speed: f32) -> (Vec<u8>, Learnt) {
            let (mut learnt, mut from) = (new(), 1000);
            let ends = self.shoot(&mut learnt, &mut from, sort, None, n, speed);
            (ends, learnt)
        }
    }

    fn new() -> Learnt {
        Learnt { lines: 100, many: 100, ..Learnt::NEW }
    }

    /// Measured pulls with a launcher that registers a pistol's pull at 40%: for each, the highest position of R2 at
    /// which the title had not registered it yet, and the position by which it had.
    const DARNER: [[u8; 2]; 26] = [
        [0, 120], [82, 106], [47, 109], [68, 108], [95, 105], [66, 114], [82, 104], [37, 102], [0, 104], [99, 104], [99, 103], [87, 108], [0, 114],
        [0, 109], [0, 134], [0, 150], [0, 111], [0, 149], [0, 135], [0, 144], [0, 126], [99, 106], [11, 106], [0, 111], [0, 123], [0, 111],
    ];

    #[test]
    fn the_firing_position_is_known_after_three_pulls() {
        assert_eq!([0, 1, 2].map(|n| place(&DARNER[..n])), [None; 3]);
        assert_eq!((place(&DARNER[..3]), place(&DARNER[..5]), place(&DARNER[..12]), place(&DARNER)), (Some([82, 106]), Some([95, 105]), Some([99, 102]), Some([99, 102])));
        // Any three consecutive pulls, slow or fast, move the wall from its usual zone to zone 3, where it ends at 99,
        // or with very fast pulls to zone 4 at first and to zone 3 after a few more.
        let by = |pulls: &[[u8; 2]]| {
            let mut learnt = Learnt { pulls: pulls.to_vec(), ..new() };
            learnt.moves();
            learnt.shot
        };
        assert!(DARNER.windows(3).all(|three| by(three).ends[PULL] <= 4), "{:?}", DARNER.windows(3).map(by).collect::<Vec<_>>());
        for some in DARNER.windows(7) {
            assert!(matches!(by(some), Shot { ends: [3, 3], behind: 0b1_1110_0000, push: 5 }), "{some:?}: {:?}", by(some));
        }
        // Contradictory pulls give no result; a single deviating pull among many has no influence.
        assert_eq!(place(&[[0, 60], [80, 104], [120, 190]]), None);
        assert_eq!(place(&[&[[150, 160], [0, 30]][..], &DARNER[..8]].concat()), Some([95, 102]));
        // Fast pulls only: slightly below the lowest position by which the title had registered one.
        let quick = |pulls: &[[u8; 2]], guess| Learnt { pulls: pulls.to_vec(), guess, ..new() }.place();
        assert_eq!(quick(&[[0, 122], [0, 118], [0, 150], [0, 116]], None), Some(104));
        // Where the pulls are compatible with the assumed position, it is kept.
        assert_eq!([None, Some(101)].map(|guess| quick(&[[0, 255], [0, 230], [0, 243]], guess)), [Some(191), Some(101)]);
        assert_eq!((quick(&DARNER, Some(101)), quick(&DARNER, None)), (Some(101), Some(101)));
        assert_eq!(quick(&[[180, 210], [195, 220], [199, 255]], None), Some(205), "later than that");
    }

    /// For a known launcher its name is sufficient; otherwise the position is three quarters of the travel until three
    /// pulls show a different one.
    #[test]
    fn a_launcher_that_is_known_needs_no_pulls() {
        for (name, group, at) in KNOWN {
            let mut learnt = Learnt { known: Some((group, at)), ..new() };
            learnt.takes((1, group));
            assert_eq!(learnt.shot, Shot { ends: [3, 3], behind: 0b1_1110_0000, push: 5 }, "{name}");
            learnt.takes((2, group::RIFLE));
            assert_eq!(learnt.shot, Shot::USUAL, "{name}: of the others nothing is known");
        }
        let mut learnt = new();
        learnt.moves();
        assert_eq!(learnt.shot, Shot::USUAL, "nothing known, and nothing moved");
        // At any position of the shot, a push begins at least one zone behind it.
        for at in 60..=196u8 {
            let mut learnt = Learnt { guess: Some(at), ..new() };
            learnt.moves();
            assert!(NINTH * f32::from(learnt.shot.push) >= f32::from(at) + NINTH, "{at}: {:?}", learnt.shot);
        }
    }

    /// Each gun has its own position; another gun of the same group starts with that one. The data of a gun are kept
    /// when it is put away.
    #[test]
    fn each_gun_is_learnt_by_itself() {
        let (mut learnt, mut from) = (new(), 1000);
        let mut shoot = |learnt: &mut Learnt, gun: (u32, u32), fires: f32, n: usize| {
            learnt.takes(gun);
            Range { fires, ..PAD }.shoot(learnt, &mut from, PULL, None, n, 220.0)
        };
        let [pistol, other, rifle] = [(1, group::PISTOL), (2, group::PISTOL), (3, group::RIFLE)];
        assert_eq!(shoot(&mut learnt, pistol, 101.0, 6), [6, 6, 6, 3, 3, 3]);
        assert_eq!(shoot(&mut learnt, rifle, 191.0, 6), [6; 6], "not affected by the pistol before it");
        assert_eq!(shoot(&mut learnt, other, 101.0, 6), [3; 6], "as that of its group");
        assert_eq!(shoot(&mut learnt, rifle, 191.0, 4), [6; 4]);
        assert_eq!(shoot(&mut learnt, pistol, 101.0, 4), [3; 4]);
        assert_eq!((learnt.others.len(), learnt.others.iter().filter(|g| g.hash == 1).count()), (3, 0), "no gun at first, and these two");
    }

    /// At three quarters of the travel, as with most launchers, zone 6 is correct, for slow and fast pulls and at any
    /// frame rate. Of the guns' own walls, only those that end in the last zone may be moved.
    #[test]
    fn a_wall_that_is_right_stays() {
        for fps in [20.0, 28.0, 45.0, 60.0, 144.0, 240.0] {
            for late in [1, 4, 8] {
                for speed in [150.0, 300.0, 700.0, 2000.0] {
                    let (ends, learnt) = Range { late, fps, ..PAD }.learns(PULL, 40, speed);
                    let what = format!("{fps} fps, {late} ms late, {speed}: {ends:?} {:?} {:?}", learnt.pulls, learnt.gives);
                    assert!(ends.iter().all(|&e| e == 6) && learnt.shot.behind & !(1 << 8) == 0 && learnt.shot.push == 8, "{what}");
                    assert!(learnt.place().is_some_and(|at| at.abs_diff(191) <= 4), "{:?} {what}", learnt.place());
                }
            }
        }
    }

    /// At any position of the shot: after three pulls, each type of wall ends as close to it as the controller allows
    /// and not perceptibly after it, and stays there.
    #[test]
    fn a_wall_goes_where_the_gun_fires() {
        // Zones of a ninth with a wall that ends half a zone late, as measured; and zones of a tenth with a wall that
        // ends at once.
        for (zone, gives) in [(NINTH, 14.0f32), (25.5, 0.0)] {
            for fires in [102.0, 128.0, 145.0, 160.0, 175.0, 191.0, 204.0, 230.0] {
                for stays in [false, true] {
                    for (sort, gives) in [(PULL, gives), (ZONES, gives.min(2.0))] {
                        for fps in [28.0, 60.0, 144.0] {
                            let (ends, learnt) = Range { fires, zone, gives, stays, fps, ..PAD }.learns(sort, 24, 220.0);
                            let at = |end: u8| zone * f32::from(end) + gives - fires;
                            let what = format!("fires at {fires}, zones of {zone} + {gives}, sort {sort}, stays {stays}, {fps} fps: {ends:?}, {:?} {:?}", learnt.gives, learnt.pulls);
                            let last = ends[23];
                            // If the shot is far behind a wall that ends at three quarters, the finger reaches the end
                            // of the travel before the title registers the pull, so the position that is found is less
                            // accurate.
                            let near = at(last) >= -zone - 4.0 || last == 8 || fires > 210.0;
                            assert!(at(last) <= 9.0 && near, "{:.0} after the shot: {what}", at(last));
                            assert!(ends[..3] == [6; 3], "not by one or two pulls: {what}");
                            assert!(ends[8..].windows(2).filter(|w| w[0] != w[1]).count() <= 1, "it stays there: {what}");
                        }
                    }
                }
            }
        }
    }

    /// A gun's own wall is not changed until it is known to end after the shot: either far behind the shot, or because
    /// the title has repeatedly registered the pull while the finger was still inside the wall.
    #[test]
    fn a_guns_own_wall_is_moved_only_if_it_clicks_after_the_shot() {
        let shoot = |range: Range, own: u8, speed: f32| {
            let (mut learnt, mut from) = (new(), 1000);
            let ends = range.shoot(&mut learnt, &mut from, PULL, Some(own), 12, speed);
            (ends, learnt.shot)
        };
        for speed in [150.0, 400.0, 2000.0] {
            for own in [5, 6] {
                assert_eq!(shoot(PAD, own, speed).0, [own; 12], "at three quarters: before the shot");
            }
            // With a launcher that fires at 40%, each of these walls is moved after three pulls.
            for own in [5, 6, 7] {
                let (ends, shot) = shoot(Range { fires: 101.5, stays: true, ..PAD }, own, speed);
                assert!(ends[..3] == [own; 3] && ends[3..] == [3; 9], "{own}: {ends:?} {shot:?}");
            }
        }
        // A rifle's wall that ends in zone 7: its resistance ends at 212, after a shot at three quarters, which the
        // controller's reports show in slow pulls.
        let (ends, _) = shoot(PAD, 7, 150.0);
        assert!(ends[..3] == [7; 3] && ends[11] == 6, "{ends:?}");
        // It is kept with a controller on which it ends before the shot.
        assert_eq!(shoot(Range { zone: 25.5, gives: 0.0, ..PAD }, 7, 150.0).0, [7; 12]);
    }

    /// Pulls that are not evaluated: those that began without a weapon's pull on R2 (R2 was held already when the
    /// player aimed or when the menu was closed), and those without a shot. A controller that does not report the state
    /// of the wall only gives the position of the shot.
    #[test]
    fn only_a_whole_pull_counts() {
        let wall = Wall { there: true, into: 130, held: 190, gave: 0 };
        let f = |ms, r2: u8, armed, taken| Frame { ms, span: [r2; 2], wall, armed, taken };
        let run = |frames: &[(u8, bool, bool)]| {
            let mut watch = Watch::NEW;
            frames.iter().enumerate().filter_map(|(i, &(r2, armed, taken))| watch.step(f(1000 + 30 * i as u64, r2, armed, taken))).collect::<Vec<_>>()
        };
        let whole = run(&[(0, true, false), (120, true, false), (180, true, false), (190, true, false), (195, false, true), (255, false, true)]);
        assert_eq!(whole.iter().map(|t| (t.says, t.not_yet, t.by)).collect::<Vec<_>>(), [(Some(Says::Early), 180, 195)]);
        for frames in [
            &[(0, false, false), (120, true, false), (190, true, false), (195, false, true)][..],
            &[(200, true, false), (255, true, true)],
            &[(0, true, false), (120, true, false), (180, false, false), (190, true, false), (195, false, true)],
            &[(0, true, false), (120, true, false), (180, true, false), (90, true, false), (0, true, false)],
        ] {
            assert_eq!(run(frames), [], "{frames:?}");
        }
        // Without the controller's report: the position is known, but nothing about the wall.
        let mut watch = Watch::NEW;
        let blind = [(0, false), (150, false), (200, true)].map(|(r2, taken)| watch.step(Frame { wall: Wall::default(), ..f(2000 + u64::from(r2), r2, true, taken) }));
        assert_eq!(blind[2].map(|t| (t.says, t.by)), Some((None, 200)));
    }

    /// The controller's reports: into the wall, through it, and a new pull. An effect that is removed does not count as
    /// passed.
    #[test]
    fn the_controllers_reports_show_where_the_wall_ends() {
        WATCHED.store(true, Relaxed);
        let told = |all: &[(u8, (u8, u8))]| {
            pulled(0, (2, 0));
            looked(0);
            all.iter().for_each(|&(r2, plays)| pulled(r2, plays));
            looked(9)
        };
        let through = [(60, (2, 0)), (130, (2, 1)), (170, (2, 1)), (180, (2, 2)), (255, (2, 2)), (200, (2, 2))];
        let there = Wall { there: true, ..Wall::default() };
        assert_eq!(told(&through), ([60, 255], Wall { into: 130, held: 170, gave: 180, ..there }));
        assert_eq!(told(&[(60, (2, 0)), (240, (2, 2))]).1, Wall { into: 240, gave: 240, ..there }, "in between two reports");
        assert_eq!(told(&[(60, (2, 0)), (90, (2, 0))]).1, there, "not there yet");
        let zones = [(60, (1, 1)), (176, (1, 1)), (179, (1, 0)), (240, (1, 1)), (250, (1, 0))];
        assert_eq!(told(&zones), ([60, 250], Wall { into: 60, held: 176, gave: 179, ..there }), "a push behind it does not count");
        assert_eq!(told(&[(130, (2, 1)), (185, (2, 1)), (195, (0, 0)), (255, (0, 0))]).1, Wall { into: 130, held: 185, ..there }, "the title took it away");
        assert_eq!(told(&[(130, (2, 1)), (150, (2, 1)), (120, (2, 0))]).1.gave, 0, "back out of it");
        // The values of the last complete pull are kept: the highest position inside the wall, and the one behind it.
        // The latter not if a push has replaced the wall.
        let last = |all: &[(u8, (u8, u8))]| {
            told(all);
            pulled(3, (2, 0));
            LAST.each_ref().map(|l| l.swap(0, Relaxed))
        };
        assert_eq!((last(&through), last(&[(60, (2, 0)), (130, (2, 1)), (150, (2, 1))])), ([170, 180], [150, 0]));
        assert_eq!(last(&[(130, (2, 1)), (150, (2, 1)), (160, (1, 0)), (200, (1, 1)), (220, (2, 1)), (240, (2, 2))]), [150, 0], "a push, and the wall again behind it");
        assert_eq!((last(&[(60, (2, 0)), (90, (2, 0))]), last(&zones)), ([0; 2], [0; 2]), "never in it; and zones, which the push is made of too");
        // After a release nothing is left of the pull, and without a new report the current position applies. Then a
        // controller without an effect on R2, or one that does not report it.
        pulled(10, (2, 0));
        assert_eq!((looked(9).1, looked(9).0), (there, [9; 2]));
        pulled(10, (0, 0));
        pulled(200, (0, 0));
        assert_eq!(looked(9).1, Wall::default());
        WATCHED.store(false, Relaxed);
        pulled(255, (2, 1));
        assert_eq!(looked(3), ([3; 2], Wall::default()), "not requested");
    }
}
