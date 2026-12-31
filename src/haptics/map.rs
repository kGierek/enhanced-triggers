//! Haptics of the large map in the pause menu: zoom, movement, and the buttons L3, R3, square, cross and triangle.
//!
//! Scripts are suspended while the map is open, so no native function can be called. The effects are made from the input
//! of the controller, and the title's interface sounds (bank 451) only tell whether the map is open: [`OPENS`] is played
//! as it opens, and [`ZOOMS`], [`MOVES`] and [`TURNS`] are ticks that the title repeats while the map zooms, moves and
//! turns, every 50 to 100 ms. Tilting it has two or three steps between a plan and a perspective view, which are the same
//! sound as [`OPENS`]. The map counts as open until a sound of leaving it ([`LEAVES`]), until L1 or R1, which
//! change the page, or until the scripts run again. A sound of [`LEAVES`] may also belong to a panel of the map, so one of
//! the ticks opens it again.
//!
//! Each of these ticks has one light click, at the same time, so that what is heard and what is felt are one. The sound of a tick
//! begins with a faint rustle, and clicks after 25 to 60 ms: ticks.rs finds that moment. The zoom has ended if there are no more ticks
//! although the trigger is still pressed.
//!
//! All clicks are dry ([`Tick`], [`Knock`]): up to eleven of them follow each other in a second, and a shell that vibrates for 50 ms
//! after each of them is perceived as reverberation.
//!
//! If the title has not had a tick at all, and none follows an input within [`EXPECTS`], the clicks have a rhythm of their
//! own ([`STEP`], [`SPARSE`], [`DENSE`]), and the range of the zoom is assumed to be [`RANGE`] from one end to the other.
//!
//! A button has one click. There is none if the title has a haptic click of its own then. Whether a sound follows is not
//! known in advance: a button that had one last time waits for it. Cross and triangle only have a click with their sound. Cross sets a
//! marker, or removes it: the title has the same sound for both ([`MARKS`]), lower for the latter, up to 175 ms after the button. The
//! click comes with it, and is lower and softer as well.

use super::grain::{Grains, Shape::{self, *}};
use super::heard::What;
use super::listen::Begun;
use super::menus::OWN;
use super::rain::RATE;
use super::ticks::{For, Ticks, Wave};
use super::{LOUDER, RING};
use crate::pad::{A, DOWN, L1, L3, LEFT, R1, R3, RIGHT, UP, X, Y};

/// Waveforms of the interface bank: one tick of the tilt, also as the map opens, because it tilts then; one tick of the
/// zoom, of the movement, and of the rotation.
const OPENS: u16 = 491;
const ZOOMS: u16 = 279;
const MOVES: u16 = 211;
const TURNS: u16 = 353;
/// The same three with a click, in the order of [`Map::due`], and its earliest time (ms).
const CLICKING: [Wave; 3] = [(ZOOMS, 14), (MOVES, 28), (TURNS, 35)];
/// A marker that is set, or removed: then its first frame is below this frequency (Hz).
const MARKS: u16 = 270;
const REMOVED: f32 = 2620.0;
/// Without a click in so many sounds in a row, a tick is felt at the beginning of its sound.
const MISSES: u32 = 3;
/// One level back, the pause menu closes, and the pause menu opens.
const LEAVES: [u16; 3] = [306, 92, 418];

// Times in samples (48 kHz).
const MS: u64 = 48;
/// Ticks this soon after the map was left are the end of the previous zoom.
const TRAILS: u64 = 300 * MS;
/// The scripts stand still at most this long after the map has opened. A single run of the scripts counts for 400 ms;
/// they run again if it is longer than [`RUNS`].
const STOPS: u64 = 1000 * MS;
const RUNS: u64 = 600 * MS;
/// Assumed time from one end of the zoom to the other, and the part of it that is covered by one tick of the title.
const RANGE: u64 = 1500 * MS;
const PART: u64 = 72 * MS;
/// Without ticks of the title: distance of two detents of the zoom, seven per second; and distance of two ticks of a
/// movement, three per second at a light push, eight at full deflection.
const STEP: u64 = 1000 * MS / 7;
const SPARSE: u64 = 1000 * MS / 3;
const DENSE: u64 = 1000 * MS / 8;
/// Two ticks that are closer to each other are one.
const ONE: u64 = 30 * MS;
/// The ticks of the tilt this soon after the map has opened belong to its opening.
const OPENING: u64 = 500 * MS;
/// How long an input waits for the title's first tick.
const EXPECTS: u64 = 250 * MS;
/// The title's ticks have ended if there is none for this long.
const ENDED: u64 = 180 * MS;
/// A sound this long after a press belongs to it; and how long a click waits for it, and one that does not come without it.
const BELONGS: u64 = 260 * MS;
const WAITS: u64 = 80 * MS;
const WAITS_FOR: u64 = 240 * MS;
/// The positions of the controller are outdated after this time (ms).
const FRESH: u64 = 500;

/// Positions of a trigger from which on it zooms, and from which on it is fully pressed (of 255).
const PULLED: u8 = 30;
const FULLY: u8 = 200;
/// Deflection of a stick below which it is centred; and the deflection that a button of the directional pad stands for.
const CENTRED: f32 = 0.18;
const BY_BUTTON: f32 = 0.6;
/// Share of the side in a movement to the left or right, and position of the stick buttons between the hands.
const ASIDE: f32 = 0.65;
/// Factor for the ticks while a finger on the touchpad moves the map (drag.rs).
const UNDER: f32 = 1.35;
const BUTTON_ASIDE: f32 = 0.5;
/// Change of the zoom's pitch from the middle of the range to its ends.
const RISES: f32 = 0.2;
/// Change of the pitch of a tick of the tilt, up and down.
const TILTS: f32 = 0.12;
/// By this power of its pitch the level of a dry click increases, as the hand is less sensitive at higher frequencies.
const LESS: f32 = 1.9;
const VARIATION: [f32; 2] = [0.02, 0.05];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Does {
    Zooms,
    /// The end of the zoom's range.
    Ends,
    Moves,
    Turns,
    /// A stick button.
    Stick,
    Square,
    Cross,
    Triangle,
    /// Cross, with the sound of a marker that is set, or removed.
    Marks,
    Unmarks,
}
use Does::*;

impl Does {
    /// Shape, frequency (Hz) and level (share of the actuators' range at 100 %). Above the perception threshold: 27 dB for a detent,
    /// 29 dB for the end of the range, 25 dB for a movement or a rotation, 31 dB for square, triangle, a stick button and a marker that is
    /// removed, 34 dB for cross and a marker that is set.
    fn feel(self) -> (Shape, f32, f32) {
        match self {
            Zooms => (Tick, 175.0, 0.23),
            Ends => (Knock, 94.0, 0.125),
            Moves => (Tick, 190.0, 0.205),
            Turns => (Tick, 180.0, 0.185),
            Stick => (Tick, 140.0, 0.29),
            Square => (Tick, 160.0, 0.33),
            Cross => (Tick, 130.0, 0.36),
            Triangle => (Tick, 170.0, 0.36),
            Marks => (Tick, 185.0, 0.50),
            Unmarks => (Tick, 120.0, 0.24),
        }
    }
}

/// Bit, effect, side, name, and whether the click is only made with a sound of the title, as the button may have no
/// function. Circle is not in the list: the title has a haptic click for it.
const BUTTONS: [(u32, Does, f32, &str, bool); 5] = [
    (L3, Stick, -BUTTON_ASIDE, "L3", false),
    (R3, Stick, BUTTON_ASIDE, "R3", false),
    (X, Square, 0.0, "square", false),
    (A, Cross, 0.0, "cross", true),
    (Y, Triangle, 0.0, "triangle", true),
];

/// State of the controller: buttons, L2 and R2, and the left and the right stick (128: centre).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Hands {
    pub(super) held: u32,
    pub(super) pulls: [u8; 2],
    pub(super) sticks: [[u8; 2]; 2],
}

impl Hands {
    const IDLE: Self = Self { held: 0, pulls: [0; 2], sticks: [[128; 2]; 2] };

    /// None while the mod's own menu is open or the controller is not read.
    pub(super) fn now() -> Option<Self> {
        (!crate::pad::menu_open() && crate::pad::pulls_fresh(FRESH)).then(|| Self {
            held: crate::pad::held(),
            pulls: crate::pad::for_triggers().1,
            sticks: [crate::pad::left_stick(), crate::fishing::right_stick()],
        })
    }

    /// Deflection of a stick to the right and down (-1 to 1), and its amount (0 to 1). None: centred.
    fn stick(&self, i: usize) -> Option<([f32; 2], f32)> {
        let [x, y] = self.sticks[i].map(|p| ((f32::from(p) - 128.0) / 127.0).clamp(-1.0, 1.0));
        let far = x.hypot(y).min(1.0);
        (far > CENTRED).then_some(([x, y], far))
    }

    /// The zoom that the triggers ask for, or the right stick if the title's ticks show that it zooms: 0 in, 1 out.
    fn zooms(&self, follows: bool) -> Option<usize> {
        let [l2, r2] = self.pulls;
        if l2.max(r2) >= PULLED {
            return (l2.abs_diff(r2) >= PULLED).then_some(usize::from(l2 > r2));
        }
        let ([_, y], _) = self.stick(1).filter(|_| follows && self.stick(0).is_none())?;
        (y.abs() > CENTRED).then_some(usize::from(y > 0.0))
    }

    /// Deflection (0 to 1) and its part to the right (-1 to 1), of the left stick; or, if the title's ticks show that
    /// they move the map, of the right stick or the directional pad. None: centred.
    fn moves(&self, follows: bool) -> Option<(f32, f32)> {
        if let Some(([x, _], far)) = self.stick(0).or_else(|| self.stick(1).filter(|_| follows)) {
            return Some((far, x));
        }
        let by = |bit: u32| f32::from(u8::from(self.held & bit != 0));
        (follows && self.held & (UP | DOWN | LEFT | RIGHT) != 0).then(|| (BY_BUTTON, by(RIGHT) - by(LEFT)))
    }
}

/// A button that was pressed: when, when its click is due at the latest, whether that is settled (made, or left to the
/// title), whether a sound of the title followed, and the effect that this sound tells.
#[derive(Clone, Copy)]
struct Press {
    at: u64,
    due: u64,
    done: bool,
    heard: bool,
    does: Option<Does>,
}

struct Zoom {
    /// The direction, since when, and the ticks of the title since then.
    to: Option<usize>,
    since: u64,
    ticks: u32,
    /// What is left of the range in both directions, and whether the end was felt since `since`.
    room: [u64; 2],
    ended: bool,
    /// The last detent.
    made: u64,
}

impl Zoom {
    fn new() -> Self {
        Self { to: None, since: 0, ticks: 0, room: [RANGE; 2], ended: false, made: 0 }
    }

    /// Position in the range: 1 zoomed in, -1 zoomed out.
    fn place(&self) -> f32 {
        (self.room[1] as f32 - self.room[0] as f32) / RANGE as f32
    }
}

pub(super) struct Map {
    grains: Grains,
    /// When the map opened; None: closed. When it was left last. Whether the scripts have stood still since, and since
    /// when they run again.
    open: Option<u64>,
    left: u64,
    still: bool,
    runs: Option<u64>,
    /// The title's last tick of the zoom, of the movement and of the rotation; those whose click is still to be made; and
    /// whether there has been a tick at all.
    ticks: [Option<u64>; 3],
    due: [Option<u64>; 3],
    ticked: bool,
    /// The clicks in the sounds of these ticks, the number of sounds without one since the last click, and the last click of each.
    clicks: Ticks,
    missed: u32,
    clicked: [u64; 3],
    /// Beginning of the current input for a movement.
    asked: Option<u64>,
    zoom: Zoom,
    /// The last tick of a movement that was made.
    moved: u64,
    held: u32,
    presses: [Option<Press>; BUTTONS.len()],
    /// Per button: the title had a sound for it last time.
    waits: [bool; BUTTONS.len()],
    /// For the log: effects made, and clicks left to the title.
    made: u32,
    own: u32,
    log: log::Log,
}

impl Map {
    pub(super) fn new(seed: u64) -> Self {
        Self {
            grains: Grains::new(seed),
            open: None,
            left: 0,
            still: false,
            runs: None,
            ticks: [None; 3],
            due: [None; 3],
            ticked: false,
            clicks: Ticks::new(For::Map),
            missed: 0,
            clicked: [0; 3],
            asked: None,
            zoom: Zoom::new(),
            moved: 0,
            held: 0,
            presses: [None; BUTTONS.len()],
            waits: [false, false, false, true, true],
            made: 0,
            own: 0,
            log: log::Log::default(),
        }
    }

    fn opens(&mut self, at: u64, by: &str) {
        (self.open, self.still, self.runs, self.presses) = (Some(at), false, None, [None; BUTTONS.len()]);
        self.log.says(|| format!("open, by {by}"));
    }

    fn closes(&mut self, at: u64, by: &str) {
        if self.open.take().is_some() {
            (self.left, self.presses, self.zoom.to, self.due) = (at, [None; BUTTONS.len()], None, [None; 3]);
            self.log.says(|| format!("closed, by {by}"));
        }
    }

    /// No effects: they are switched off, or a cutscene is running.
    pub(super) fn rests(&mut self) {
        self.closes(RING.got(), "the settings");
        self.clicks.hears(None, &CLICKING, 0, 0, |_| ());
        self.held = u32::MAX;
    }

    /// A voice of the title: an interface sound, or a haptic click that belongs to one.
    pub(super) fn hears(&mut self, voice: &Begun, paused: bool) {
        if voice.already {
            return;
        }
        let bank = matches!(voice.what, What::Bank(super::menus::INTERFACE));
        if bank && voice.wave == OPENS {
            if let Some(open) = self.open {
                let new = self.ticks[2].replace(voice.at).is_none_or(|last| voice.at.abs_diff(last) >= ONE);
                if new && voice.at > open + OPENING {
                    self.due[2] = Some(voice.at);
                }
                return self.log.ticked(2);
            }
            (self.zoom, self.ticks) = (Zoom::new(), [None; 3]);
            return self.opens(voice.at, "its sound");
        }
        if let Some(i) = CLICKING.iter().position(|(wave, _)| bank && voice.wave == *wave) {
            if self.open.is_none() && paused && voice.at > self.left + TRAILS {
                self.opens(voice.at, "a tick");
            }
            let new = self.ticks[i].replace(voice.at).is_none_or(|last| voice.at.abs_diff(last) >= ONE);
            if self.open.is_some() && new {
                (self.missed, self.ticked) = (self.missed + 1, true);
                if self.missed > MISSES {
                    self.due[i] = Some(voice.at);
                }
            }
            self.zoom.ticks += u32::from(voice.wave == ZOOMS);
            return self.log.ticked(i);
        }
        if self.open.is_none() || !bank && !OWN.iter().any(|own| voice.what == What::Piece(*own)) {
            return;
        }
        self.log.says(|| format!("{:+} ms after the last press: {voice}", (voice.at as i64 - self.presses.iter().flatten().map(|p| p.at).max().unwrap_or(0) as i64) / MS as i64));
        let its = |p: &Option<Press>| p.is_some_and(|p| (p.at.saturating_sub(10 * MS)..p.at + BELONGS).contains(&voice.at));
        if let Some(i) = (0..BUTTONS.len()).filter(|&i| its(&self.presses[i])).max_by_key(|&i| self.presses[i].map(|p| p.at)) {
            // The haptic click may be reported after the sound, but before the next block.
            let own = voice.pad || !bank;
            if let Some(p) = &mut self.presses[i] {
                if own && !p.done {
                    self.own += 1;
                    self.log.says(|| format!("{}: none, the title has a click", BUTTONS[i].3));
                }
                (p.due, p.done, p.heard) = (p.due.min(voice.at), p.done || own, true);
                if bank && voice.wave == MARKS && BUTTONS[i].1 == Cross {
                    p.does = Some(if voice.hz < REMOVED { Unmarks } else { Marks });
                }
            }
        }
        if bank && LEAVES.contains(&voice.wave) {
            self.closes(voice.at, "a sound of leaving it");
        }
    }

    /// Called before each block of `frames` samples from ring position `from` on, after [`Self::hears`].
    pub(super) fn turn(&mut self, from: u64, frames: usize, share: f32, paused: bool, hands: Option<Hands>) {
        let (now, end) = (RING.got(), from + frames as u64);
        // Buttons that are already held when the controller is read again are not presses.
        let pressed = hands.map_or(0, |h| h.held) & !std::mem::replace(&mut self.held, hands.map_or(u32::MAX, |h| h.held));
        let hands = &hands.unwrap_or(Hands::IDLE);
        self.lasts(now, paused);
        let (due, clicked, missed) = (&mut self.due, &mut self.clicked, &mut self.missed);
        self.clicks.hears((paused || self.open.is_some()).then_some(super::menus::INTERFACE), &CLICKING, from, frames, |click| {
            let at = from + click.after;
            if let Some(i) = CLICKING.iter().position(|(wave, _)| *wave == click.wave) && at.abs_diff(clicked[i]) >= ONE {
                (due[i], clicked[i], *missed) = (Some(at), at, 0);
            }
        });
        if self.open.is_some() && pressed & (L1 | R1) != 0 {
            self.closes(now, "L1 or R1");
        }
        if self.open.is_none() {
            return self.log.closed(now, paused, pressed, hands);
        }
        crate::drag::map_is_open();
        if let Some(told) = crate::drag::told() {
            self.log.says(|| told);
        }
        let zooms = self.zooms(from, frames as u64, share, hands);
        self.log.input(0, now, zooms, hands);
        let moves = self.moves(from, end, share, hands);
        self.log.input(1, now, moves, hands);
        if let Some(at) = self.due[2].take() {
            let [right, down] = hands.stick(1).map_or([0.0; 2], |s| s.0);
            // A tilt is in the middle, and higher towards the perspective view.
            let (side, pitch) = if down.abs() > right.abs() { (0.0, 1.0 - TILTS * down) } else { (ASIDE * right, 1.0) };
            self.strikes(Turns, at.saturating_sub(from), share, side, pitch);
        }
        for (i, &(bit, .., name, sound)) in BUTTONS.iter().enumerate() {
            if pressed & bit != 0 {
                self.presses[i] = Some(Press { at: now, due: if sound { now + WAITS_FOR } else if self.waits[i] { now + WAITS } else { from }, done: false, heard: false, does: None });
            }
            let Some(p) = self.presses[i] else { continue };
            if !p.done && p.due < end {
                if p.heard || !sound {
                    self.clicks(i, p.does, p.due.saturating_sub(from), share);
                } else {
                    self.log.says(|| format!("{name}: none, the title has no sound"));
                }
                self.presses[i] = Some(Press { done: true, ..p });
            }
            if now > p.at + BELONGS {
                (self.waits[i], self.presses[i]) = (p.heard || sound, None);
            }
        }
    }

    /// Closes the map as soon as the scripts run again.
    fn lasts(&mut self, now: u64, paused: bool) {
        let Some(since) = self.open else { return };
        if paused {
            (self.still, self.runs) = (true, None);
        } else if now > *self.runs.get_or_insert(now) + if self.still { RUNS } else { STOPS } && now > since + STOPS {
            self.closes(now, "the scripts");
        }
    }

    /// Whether the title had a tick of the zoom (0) or of the movement (1) recently.
    fn ticks(&self, i: usize, from: u64) -> bool {
        self.ticks[i].is_some_and(|at| from < at + ENDED)
    }

    /// The zoom in one block. Returns its number of effects, or why there is none; None: no input.
    fn zooms(&mut self, from: u64, frames: u64, share: f32, hands: &Hands) -> Option<log::Made> {
        let (to, tick) = (hands.zooms(self.ticks(0, from)), self.due[0].take().map(|at| at.max(from)));
        if self.zoom.to != to {
            (self.zoom.to, self.zoom.since, self.zoom.ticks, self.zoom.ended) = (to, from, tick.is_some().into(), false);
        }
        let ticks = self.ticks(0, from);
        let Some(to) = to else {
            // The zoom goes on for a moment after the trigger has been released.
            if let Some(at) = tick {
                self.strikes(Zooms, at - from, share, 0.0, 1.0 + RISES * self.zoom.place());
                return Some(Ok(1));
            }
            return (hands.pulls.iter().all(|p| *p >= PULLED)).then_some(Err("L2 and R2 at once"));
        };
        let z = &mut self.zoom;
        if self.ticked {
            if let Some(at) = tick {
                (z.ended, z.made) = (false, at);
                (z.room[to], z.room[1 - to]) = (z.room[to].saturating_sub(PART), (z.room[1 - to] + PART).min(RANGE));
                let pitch = 1.0 + RISES * z.place();
                self.strikes(Zooms, at - from, share, 0.0, pitch);
                return Some(Ok(1));
            }
            if !ticks && z.ticks >= 2 && hands.pulls[1 - to] >= FULLY && !std::mem::replace(&mut z.ended, true) {
                z.room[to] = 0;
                self.strikes(Ends, 0, share, 0.0, 1.0);
                return Some(Ok(1));
            }
            return Some(if z.ended { Err("the end of the range") } else { Ok(0) });
        }
        if from < z.since + EXPECTS {
            return Some(Ok(0));
        }
        if z.room[to] == 0 {
            if !z.ended && z.made > 0 && from < z.made + STEP {
                return Some(Ok(0));
            }
            if !std::mem::replace(&mut z.ended, true) {
                self.strikes(Ends, 0, share, 0.0, 1.0);
                return Some(Ok(1));
            }
            return Some(Err("the end of the range"));
        }
        z.room[to] = z.room[to].saturating_sub(frames);
        z.room[1 - to] = (z.room[1 - to] + frames).min(RANGE);
        let due = if z.made == 0 { from } else { from.max(z.made + STEP) };
        if due >= from + frames {
            return Some(Ok(0));
        }
        z.made = due;
        let pitch = 1.0 + RISES * z.place();
        self.strikes(Zooms, due - from, share, 0.0, pitch);
        Some(Ok(1))
    }

    /// The movement in the block up to `end`. Returns as [`Self::zooms`].
    fn moves(&mut self, from: u64, end: u64, share: f32, hands: &Hands) -> Option<log::Made> {
        let (tick, zooms) = (self.due[1].take().map(|at| at.max(from)), self.zoom.to.is_some() && !self.zoom.ended);
        if self.ticked {
            let input = hands.moves(true);
            return match tick {
                _ if zooms && (tick.is_some() || input.is_some()) => Some(Err("the zoom takes precedence")),
                Some(at) => {
                    self.moved = at;
                    self.moves_by(at - from, share, input.map_or(0.0, |i| i.1));
                    Some(Ok(1))
                }
                None => input.map(|_| Ok(0)),
            };
        }
        let Some((far, right)) = hands.moves(self.ticks(1, from)) else {
            self.asked = None;
            return hands.moves(true).map(|_| Err("the map does not move"));
        };
        if zooms {
            return Some(Err("the zoom takes precedence"));
        }
        if from < *self.asked.get_or_insert(from) + EXPECTS {
            return Some(Ok(0));
        }
        let gap = SPARSE as f32 + (DENSE as f32 - SPARSE as f32) * (far - CENTRED) / (1.0 - CENTRED);
        let due = [(self.moved, gap as u64), (self.zoom.made, STEP)].into_iter().filter(|(at, _)| *at > 0).fold(from, |due, (at, gap)| due.max(at + gap));
        if due >= end {
            return Some(Ok(0));
        }
        self.moved = due;
        self.moves_by(due - from, share, right);
        Some(Ok(1))
    }

    /// One tick of the movement, `right`: its part to the right. Under a finger on the touchpad it is in the middle, and stronger, as
    /// that finger feels only the shell.
    fn moves_by(&mut self, after: u64, share: f32, right: f32) {
        let (share, side) = if crate::drag::moves() { (UNDER * share, 0.0) } else { (share, ASIDE * right) };
        self.strikes(Moves, after, share, side, 1.0);
    }

    /// The click of a button, `after` samples from the start of the next block.
    fn clicks(&mut self, button: usize, does: Option<Does>, after: u64, share: f32) {
        let (_, usual, side, name, _) = BUTTONS[button];
        let does = does.unwrap_or(usual);
        self.strikes(does, after, share, side, 1.0);
        self.log.says(|| format!("{name}: a click ({does:?})"));
    }

    fn strikes(&mut self, does: Does, after: u64, share: f32, side: f32, pitch: f32) {
        self.made += 1;
        let ((shape, hz, loud), g) = (does.feel(), &mut self.grains);
        let (hz, loud) = (hz * pitch * g.unlike(VARIATION[0]), loud * pitch.powf(LESS) * share * g.unlike(VARIATION[1]));
        g.hit(after as f32 / RATE, hz, shape, loud, side);
    }

    /// Adds the effects to a block; returns their level in the near future (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.grains.add(to, 1.0 / LOUDER);
        self.grains.soon(super::order::AHEAD) / LOUDER
    }

    /// For the log: counts since the last call. None: nothing happened.
    pub(super) fn told(&mut self) -> Option<String> {
        let (made, own) = (std::mem::take(&mut self.made), std::mem::take(&mut self.own));
        (made + own > 0).then(|| format!("map: {made} effects, {own} clicks left to the title"))
    }
}

/// Diagnostic builds: when the map is open, its sounds other than the ticks, each press, and one line per zoom or
/// movement with what was made, or why there was nothing.
mod log {
    use super::*;
    use crate::haptics::measure::ON;

    const LINES: u32 = 400;

    /// Number of effects made, or the reason why there is none.
    pub(super) type Made = Result<u32, &'static str>;

    /// Input of one kind with the same result: first and last time, the effects, and the state of the controller.
    struct Row {
        at: [u64; 2],
        made: Made,
        hands: Hands,
    }

    #[derive(Default)]
    pub(super) struct Log {
        rows: [Option<Row>; 2],
        /// The title's ticks of the zoom, of the movement and of the rotation since the last line about it.
        ticks: [u32; 3],
        lines: u32,
    }

    impl Log {
        pub(super) fn says(&mut self, what: impl FnOnce() -> String) {
            if ON && self.lines < LINES {
                self.lines += 1;
                tracing::info!("map: {}", what());
            }
        }

        pub(super) fn ticked(&mut self, which: usize) {
            self.ticks[which] += 1;
        }

        /// The input of a block (0: zoom, 1: movement) and its result.
        pub(super) fn input(&mut self, i: usize, now: u64, made: Option<Made>, hands: &Hands) {
            if !ON {
                return;
            }
            if let (Some(row), Some(made)) = (&mut self.rows[i], made)
                && row.made.err() == made.err()
            {
                (row.at[1], row.hands) = (now, *hands);
                row.made = row.made.and_then(|n| made.map(|more| n + more));
                return;
            }
            let row = std::mem::replace(&mut self.rows[i], made.map(|made| Row { at: [now; 2], made, hands: *hands }));
            // Input of a few blocks without a result is not worth a line.
            if let Some(r) = row.filter(|r| r.made.is_ok() || r.at[1] > r.at[0] + 100 * MS) {
                let ticks = std::mem::take(&mut self.ticks[i]);
                let Hands { pulls: [l2, r2], sticks: [[x, y], [u, v]], .. } = r.hands;
                let is = match r.made {
                    Ok(n) => format!("{n} made"),
                    Err(why) => format!("none, {why}"),
                };
                self.says(|| format!("{} for {} ms: {is}; {ticks} ticks of the title; L2 {l2}, R2 {r2}, sticks {x} {y}, {u} {v}", ["zoom", "movement"][i], (r.at[1] - r.at[0]) / MS));
            }
        }

        /// The same while the map is closed; only in the pause menu.
        pub(super) fn closed(&mut self, now: u64, paused: bool, pressed: u32, hands: &Hands) {
            if !ON {
                return;
            }
            let is = |input: bool| (paused && input).then_some(Err("the map is closed"));
            self.input(0, now, is(hands.zooms(true).is_some()), hands);
            self.input(1, now, is(hands.moves(true).is_some()), hands);
            for (.., name, _) in BUTTONS.iter().filter(|b| paused && pressed & b.0 != 0) {
                self.says(|| format!("{name}: none, the map is closed"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::{self, Look};
    use super::super::listen::{self, Tap, Wants};
    use super::super::menus::INTERFACE;
    use super::super::{FRAME, felt, latency};
    use super::*;

    const ID: u16 = 3600;
    const IDLE: Hands = Hands::IDLE;
    static VOICES: Wants = Wants(&[What::Bank(INTERFACE), What::Piece(OWN[0]), What::Piece(OWN[1])]);

    /// After how long the sound of a tick clicks (ms), as measured.
    fn after(wave: u16) -> u64 {
        [(ZOOMS, 27), (MOVES, 44), (TURNS, 57)].iter().find(|tick| tick.0 == wave).map_or(0, |tick| tick.1)
    }

    /// Plays interface sounds (ms, waveform; `true`: with a haptic click of the title) with the controller in a state
    /// that depends on the time (ms). The scripts stand still while `stands`. Every sound starts with 16 ms of near
    /// silence, as the title's ticks do, and those of a tick click after a while. Returns the signal of both hands.
    fn plays(long: u64, sounds: &[(u64, u16, bool)], hands: impl Fn(u64) -> Hands, stands: impl Fn(u64) -> bool) -> [Vec<f32>; 2] {
        plays_with(true, long, sounds, hands, stands)
    }

    /// The same. `known`: the samples of the sounds can be read.
    fn plays_with(known: bool, long: u64, sounds: &[(u64, u16, bool)], hands: impl Fn(u64) -> Hands, stands: impl Fn(u64) -> bool) -> [Vec<f32>; 2] {
        let (mut map, mut out, mut tap) = (Map::new(5), [vec![], vec![]], Tap::new(&VOICES));
        // The output is as late as the title's sound.
        latency::reset(20.0);
        ahead::frame([0; 3], true);
        let start = RING.got();
        for n in 0..long * MS / FRAME as u64 {
            let ms = n * FRAME as u64 / MS;
            listen::heard_in_tests(ID + 399, What::Bank(1), 0, 0.0001, RING.got());
            for (i, s) in sounds.iter().enumerate() {
                let begins = s.0 * MS / FRAME as u64;
                if (begins..begins + 5).contains(&n) {
                    listen::heard_in_tests(ID + i as u16, What::Bank(INTERFACE), s.1.into(), if n < begins + 3 { 0.0004 } else { 0.02 }, RING.got());
                }
                if known && (begins..begins + 13).contains(&n) && after(s.1) > 0 {
                    // Windows of 1.33 ms: a rustle, in which something faint clicks as well, and the click.
                    let click = after(s.1) as usize * 3 / 4;
                    let looks: Vec<Look> = (0..click + 12).map(|i| Look { top: if i == click { 0.035 } else if i == 9 { 0.012 } else if i > click { 0.006 } else { 0.004 }, hz: 3000.0 }).collect();
                    ahead::heard_in_tests(700 + i as u16 % 300, What::Bank(INTERFACE), s.1.into(), [0.2; 2], RING.got(), if n == begins { &looks } else { &[] });
                }
                if s.2 && begins == n {
                    listen::pad_in_tests(ID + 400 + i as u16, What::Piece(OWN[0]), 0, 0.1, RING.got());
                }
            }
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            listen::frame();
            if n >= 2 {
                let from = start + (n - 2) * FRAME as u64;
                for voice in tap.by_ref() {
                    map.hears(&voice, stands(ms));
                }
                map.turn(from, FRAME, 1.0, stands(ms), Some(hands(ms)));
                let mut block = [[0.0; 2]; FRAME];
                map.add(&mut block);
                out.iter_mut().enumerate().for_each(|(hand, out)| out.extend(block.iter().map(|x| x[hand] * LOUDER)));
            }
        }
        map.rests();
        ahead::frame([0; 3], true);
        latency::reset(0.0);
        out
    }

    /// Start of each effect (ms) and its level (dB above the perception threshold), separated by 45 ms of silence.
    fn effects(of: &[f32]) -> Vec<(u64, f32)> {
        let (mut all, mut last): (Vec<usize>, usize) = (vec![], 0);
        for (i, _) in of.iter().enumerate().filter(|(_, x)| x.abs() > 0.004) {
            if all.is_empty() || i > last + 2160 {
                all.push(i);
            }
            last = i;
        }
        all.iter().map(|&i| (i as u64 / MS, felt::over(&of[i.saturating_sub(48)..(i + 4800).min(of.len())]))).collect()
    }

    fn stands(ms: u64) -> bool {
        ms > 700
    }
    const OPEN: (u64, u16, bool) = (300, OPENS, false);
    fn row(wave: u16, from: u64, to: u64, every: u64) -> Vec<(u64, u16, bool)> {
        (from..to).step_by(every as usize).map(|ms| (ms, wave, false)).collect()
    }
    fn pulls(l2: u8, r2: u8) -> Hands {
        Hands { pulls: [l2, r2], ..IDLE }
    }
    fn left(x: u8, y: u8) -> Hands {
        Hands { sticks: [[x, y], [128; 2]], ..IDLE }
    }
    fn within(all: &[(u64, f32)], level: std::ops::Range<f32>) -> bool {
        all.iter().all(|e| level.contains(&e.1))
    }

    #[test]
    fn a_zoom_has_detents_and_a_soft_end() {
        let _one = super::super::tests::one();
        // In from 1 to 3 s, then out.
        let both = plays(7000, &[OPEN], |ms| if ms < 1000 { IDLE } else if ms < 3000 { pulls(0, 255) } else { pulls(255, 0) }, stands);
        let is = effects(&both[0]);
        println!("without ticks of the title: {is:.1?}");
        assert!(both[0] == both[1] && both[0].iter().all(|x| x.abs() < 1.0));
        let (inward, out): (Vec<_>, Vec<_>) = is.iter().partition(|e| e.0 < 3000);
        assert!(inward.len() == 12 && out.len() == 12, "{} {}", inward.len(), out.len());
        for all in [&inward, &out] {
            let (end, detents) = all.split_last().unwrap();
            assert!(within(detents, 25.0..29.0) && (29.0..33.0).contains(&end.1), "{all:?}");
            assert!(detents.windows(2).all(|w| (138..148).contains(&(w[1].0 - w[0].0))), "{all:?}");
        }
        assert!((1230..1260).contains(&inward[0].0) && (2790..2840).contains(&inward[11].0), "{inward:?}");
        // The pitch rises: distance of the zero crossings at the start of a detent.
        let pitch = |e: &(u64, f32)| {
            let of = &both[0][(e.0 * MS) as usize..][..960];
            let zeros: Vec<usize> = (1..of.len()).filter(|&i| of[i - 1] * of[i] < 0.0).collect();
            // Samples between the first and the third one: the higher the pitch, the fewer.
            usize::MAX - (zeros[2] - zeros[0])
        };
        assert!(pitch(&inward[10]) >= pitch(&inward[0]) && pitch(&inward[10]) > pitch(&out[10]), "{} {} {}", pitch(&inward[0]), pitch(&inward[10]), pitch(&out[10]));
        assert!(plays(3000, &[OPEN], |_| pulls(255, 255), stands).is_silent());
    }

    #[test]
    fn the_end_of_the_zoom_follows_from_the_ticks_of_the_title() {
        let _one = super::super::tests::one();
        let zoom = |until: u64| effects(&plays(4500, &[vec![OPEN], row(ZOOMS, 1000, until, 72)].concat(), |ms| if ms > 1000 { pulls(0, 255) } else { IDLE }, stands)[0]);
        let (short, long) = (zoom(1600), zoom(3800));
        println!("short: {short:.1?}\nlong: {long:.1?}");
        // One detent per tick, at the time of its click, and the end 180 ms after the beginning of the last one.
        for (all, ticks) in [(&short, 9), (&long, 39)] {
            let (end, detents) = all.split_last().unwrap();
            assert!(detents.len() == ticks && within(detents, 24.5..29.0) && (29.0..33.0).contains(&end.1), "{all:?}");
            assert!(detents.iter().enumerate().all(|(n, e)| e.0.abs_diff(1000 + after(ZOOMS) + 72 * n as u64) < 6), "{detents:?}");
            assert!((140..190).contains(&(end.0 - detents[ticks - 1].0)), "{all:?}");
        }
    }

    #[test]
    fn each_tick_of_a_movement_is_felt_when_it_is_heard() {
        let _one = super::super::tests::one();
        // Ticks at uneven intervals, the last two of them after the stick has been released.
        let at = [1010u64, 1100, 1165, 1260, 1330, 1425, 1500, 1590, 1650];
        let sounds: Vec<_> = [OPEN].into_iter().chain(at.map(|ms| (ms, MOVES, false))).collect();
        let is = effects(&plays(2600, &sounds, |ms| if (1000..1580).contains(&ms) { left(255, 128) } else { IDLE }, stands)[1]);
        assert!(is.len() == at.len() && is.iter().zip(at).all(|(e, at)| e.0.abs_diff(at + after(MOVES)) < 6), "{is:?}");
        assert!(within(&is[..7], 23.0..27.0), "{is:?}");
        // If the samples cannot be read, the later ones are felt as their sounds begin.
        let blind = effects(&plays_with(false, 2600, &sounds, |ms| if (1000..1580).contains(&ms) { left(255, 128) } else { IDLE }, stands)[1]);
        assert!(blind.len() == at.len() - MISSES as usize && blind.iter().zip(&at[MISSES as usize..]).all(|(e, at)| e.0.abs_diff(*at) < 14), "{blind:?}");
        // From then on there is nothing without a tick, such as at the edge of the map.
        let ends = effects(&plays(4000, &sounds, |ms| if ms > 1000 { left(255, 128) } else { IDLE }, stands)[1]);
        assert_eq!(ends.len(), at.len(), "{ends:?}");
        // The map turns to the right with the right stick.
        let turns = plays(2100, &[vec![OPEN], row(TURNS, 1100, 2000, 90)].concat(), |ms| if ms >= 1000 { Hands { sticks: [[128; 2], [200, 128]], ..IDLE } } else { IDLE }, stands).map(|of| effects(&of));
        assert!(turns.iter().all(|t| t.len() == 10) && within(&turns[1], 23.0..27.0) && turns[1].iter().zip(&turns[0]).all(|(a, b)| a.1 > b.1 + 2.0), "{turns:?}");
        // It is tilted with two ticks; those as it opens are not felt.
        let tilts = [OPEN, (370, OPENS, false), (2000, OPENS, false), (2070, OPENS, false)];
        let tilts = plays(2600, &tilts, |ms| if ms >= 1900 { Hands { sticks: [[128; 2], [128, 10]], ..IDLE } } else { IDLE }, stands);
        let is = effects(&tilts[0]);
        assert!(tilts[0] == tilts[1] && is.len() == 2 && is[0].0.abs_diff(2000) < 14 && is[1].0.abs_diff(2070) < 14 && within(&is, 23.0..28.0), "{is:?}");
        // A zoom at the same time takes precedence.
        let both = [vec![OPEN], row(ZOOMS, 1000, 2000, 72), row(MOVES, 1030, 2000, 90)].concat();
        let is = effects(&plays(2100, &both, |ms| if ms >= 1000 { Hands { pulls: [0, 255], ..left(255, 128) } } else { IDLE }, stands)[1]);
        assert!(is.len() == 14 && is.iter().enumerate().all(|(n, e)| e.0.abs_diff(1000 + after(ZOOMS) + 72 * n as u64) < 6), "{is:?}");
    }

    #[test]
    fn a_movement_is_a_light_grid_on_its_side() {
        let _one = super::super::tests::one();
        // Two seconds of a movement, without a tick of the title: they begin after 250 ms.
        let moves = |hands: Hands| plays(3250, &[OPEN], move |ms| if ms >= 1000 { hands } else { IDLE }, stands).map(|of| effects(&of));
        let [other, side] = moves(left(255, 128));
        println!("to the right: {side:.1?}, other hand {other:.1?}");
        assert!((15..=17).contains(&side.len()) && within(&side, 23.0..27.0), "{side:?}");
        assert!(side.iter().zip(&other).all(|(a, b)| (4.5..8.0).contains(&(a.1 - b.1))), "{side:?} {other:?}");
        let [a, b] = moves(left(128, 158));
        assert!(a == b && (6..=8).contains(&a.len()), "{a:?}");
        assert!(moves(left(140, 120)).iter().all(Vec::is_empty), "centred");
        // The right stick and the directional pad only count with ticks of the title.
        for hands in [Hands { sticks: [[128; 2], [255, 128]], ..IDLE }, Hands { held: RIGHT, ..IDLE }] {
            assert!(moves(hands)[1].is_empty());
            let with = plays(3080, &[vec![OPEN], row(MOVES, 1100, 3000, 60)].concat(), move |ms| if ms >= 1000 { hands } else { IDLE }, stands);
            assert_eq!(effects(&with[1]).len(), 32);
        }
        // A zoom at the same time takes precedence.
        let zoom = effects(&plays(2650, &[OPEN], |ms| if ms >= 1000 { Hands { pulls: [0, 255], ..left(255, 128) } } else { IDLE }, stands)[1]);
        assert_eq!(zoom.len(), 10, "{zoom:?}");
    }

    #[test]
    fn each_button_has_one_click() {
        let _one = super::super::tests::one();
        let press = |bit: u32, sounds: &[(u64, u16, bool)]| plays(3000, &[&[OPEN][..], sounds].concat(), move |ms| if (2000..2100).contains(&ms) { Hands { held: bit, ..IDLE } } else { IDLE }, stands);
        let of = |bit: u32, sounds: &[(u64, u16, bool)]| press(bit, sounds).map(|of| effects(&of));
        for (bit, name, level, sounds) in [(L3, "L3", 31.0..34.0, None), (R3, "R3", 31.0..34.0, None), (X, "square", 31.0..34.0, None), (A, "cross", 33.5..37.0, Some((2030, 478, false))), (Y, "triangle", 31.0..35.0, Some((2030, 270, false)))] {
            let both = press(bit, sounds.as_slice());
            let is = both.each_ref().map(|of| effects(of));
            let best = is.iter().flatten().map(|e| e.1).fold(0.0, f32::max);
            println!("{name}: {is:.1?}");
            assert!(is[0].len() == 1 && level.contains(&best) && both.iter().flatten().all(|x| x.abs() < 1.0), "{name}: {is:?}");
        }
        assert!(press(Y, &[]).is_silent(), "without a sound it has no function");
        assert!(of(L3, &[])[0][0].1 > of(L3, &[])[1][0].1 + 3.0 && of(R3, &[])[1][0].1 > of(R3, &[])[0][0].1 + 3.0);
        // Cross waits for a sound of the title and starts with it; with a haptic click of the title there is none.
        assert!(press(A, &[]).is_silent());
        assert!(of(A, &[(2050, 270, false)])[0][0].0.abs_diff(2040) < 12);
        assert!(of(A, &[(2180, 270, false)])[0][0].0.abs_diff(2170) < 12, "a late one");
        assert!(press(A, &[(2050, 478, true)]).is_silent());
        // After a press with a haptic click of the title, the next one waits, too.
        let twice = plays(4000, &[OPEN, (2050, 478, true), (3050, 478, true)], |ms| if [20, 30].contains(&(ms / 100)) { Hands { held: X, ..IDLE } } else { IDLE }, stands);
        assert_eq!(effects(&twice[0]).len(), 1);
    }

    #[test]
    fn it_is_only_felt_while_the_map_is_open() {
        let _one = super::super::tests::one();
        let all = |ms: u64| Hands { held: if ms / 100 % 5 == 0 { L3 | R3 | X | A } else { 0 }, pulls: [0, 255], sticks: [[255, 128]; 2] };
        // Other pages of the pause menu, and the title without the pause menu.
        assert!(plays(3000, &[(300, 418, false), (900, 478, true)], all, stands).is_silent());
        assert!(plays(3000, &row(ZOOMS, 1000, 2000, 72), all, |_| false).is_silent());
        assert!(plays(4000, &[OPEN], |ms| if ms > 2000 { all(ms) } else { IDLE }, |_| false).is_silent());
        // Left by going back, although the last zoom still fades out, by closing the menu, and by changing the page.
        for leaves in LEAVES {
            let sounds = [vec![OPEN, (1000, leaves, false)], row(ZOOMS, 1030, 1200, 70)].concat();
            assert!(plays(3000, &sounds, |ms| if ms > 1100 { all(ms) } else { IDLE }, stands).is_silent(), "{leaves}");
        }
        assert!(plays(3000, &[OPEN], |ms| if ms > 1100 { all(ms) } else { Hands { held: if ms > 1000 { R1 } else { 0 }, ..IDLE } }, stands).is_silent());
        // The scripts run again; a single run of them does not close the map.
        let runs = |until: u64| effects(&plays(4000, &[OPEN], |ms| if ms > 2700 { pulls(0, 255) } else { IDLE }, move |ms| ms > 700 && !(1500..until).contains(&ms))[0]).len();
        assert_eq!((runs(4000), runs(1950)), (0, 8));
        // A tick of the title after a panel was closed shows that the map is still open.
        let again = plays(3000, &[OPEN, (1000, 306, false), (2000, ZOOMS, false)], |ms| if ms > 1900 { pulls(0, 255) } else { IDLE }, stands);
        let is = effects(&again[0]);
        assert!(is.len() == 1 && is[0].0.abs_diff(2000 + after(ZOOMS)) < 6, "{is:?}");
    }

    /// Nothing rings after a click, in a firm grip and in a light one: ticks that follow each other quickly remain apart.
    #[test]
    fn each_click_is_dry() {
        for does in [Zooms, Ends, Moves, Turns, Stick, Square, Cross, Triangle, Marks, Unmarks] {
            for (pitch, sharp) in [(1.0 - RISES, 2.6), (1.0, 2.6), (1.0 + RISES, 2.6), (1.0 - RISES, 4.0), (1.0, 4.0), (1.0 + RISES, 4.0)] {
                let (shape, hz, loud) = does.feel();
                let pitch = if [Zooms, Turns].contains(&does) { pitch } else { 1.0 };
                let of: Vec<f32> = [0.0; 960].into_iter().chain(shape.wave(hz * pitch).into_iter().map(|x| loud * x)).chain([0.0; 4800]).collect();
                let db = felt::levels_in(&of, 3, sharp);
                let top = felt::highest(&db);
                let long = db.iter().filter(|db| **db > top - 20.0).count();
                println!("{does:?} at {pitch:.1}, Q {sharp}: {top:.1} dB, above -20 dB for {long} ms");
                assert!(long <= if does == Ends { 30 } else { 19 }, "{does:?} {pitch} {sharp}: {long} ms");
            }
        }
    }

    trait Silent {
        fn is_silent(&self) -> bool;
    }
    impl Silent for [Vec<f32>; 2] {
        fn is_silent(&self) -> bool {
            self.iter().flatten().all(|x| *x == 0.0)
        }
    }
}
