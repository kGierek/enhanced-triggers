//! Handling of a gun on foot. Two moments of a reload are felt: a magazine or a shell that is seated, and the bolt, the slide or the cover
//! that is worked. Of a weapon that is drawn or held only its bolt is felt (rack.rs), and nothing of one that is put away ([`muted`]).
//!
//! The mechanical sounds of a reload are in banks of their own ([`PARTS`]). ahead.rs reports the peak of each window of 1.33 ms before it
//! is heard, so that the contact, which is the loudest window in the first part of a sound, is felt at the same time. It has the rhythm of
//! that sound: each part of it strikes the resonances of a magazine or of a bolt (studio.rs).
//!
//! 5 to 15 of these sounds belong to a reload, and most of them are minor ones: a sling, a hand that slides along the gun. Which part of the gun
//! each wave belongs to is known for the guns of this build ([`KNOWN`]). For any other wave the title's clicks for the controller are used, with
//! which it accompanies each sound ([`CLICK`]), at a level by its importance: up to 0.11 for a minor one, 0.14 to 0.39 for a magazine or a shell,
//! 0.4 to 0.6 for a cover and a bolt. They come up to 80 ms after the contact, too late to be felt together with it: their level is kept for each
//! wave ([`Grades`]) and applies from the next time on. A wave without a grade counts if it is loud ([`LOUD`]).
//!
//! The clicks of the pump of a shotgun and of the bolt of a sniper rifle after a shot are those of strokes.rs.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use super::ahead::{self, Told};
use super::grain;
use super::heard::{self, What};
use super::kinds::Kind;
use super::rain::RATE;
use super::studio::{Player, Thing, struck};
use super::{LOUDER, RING, scenes};
use crate::trigger::group;

/// The banks: long guns, pistols and submachine guns, launchers.
const PARTS: [u32; 5] = [422, 423, 437, 438, 1619];
/// The title's click for guns.
const CLICK: What = What::Piece(0x10D3_065E);

/// From this level of the title's click on a contact is felt, and from the second one on it is that of a bolt.
const COUNTS: f32 = 0.13;
const BOLT: f32 = 0.50;
/// A wave without a grade counts from this peak level on, with the grade that follows. Below the level of [`LEAST`] there is no contact.
const LOUD: (f32, f32) = (0.17, 0.20);
const LEAST: f32 = 0.05;
/// The contact is in the first part of a sound (s). It is looked for as soon as this much of the sound is known, which is within three
/// frames of the mixer, or, in a shorter one, after this time (frames).
const PART: f32 = 0.150;
const LONG: f64 = 3600.0;
const SOON: f64 = 960.0;
/// A click belongs to the loudest of the contacts within this time of it (frames), after its typical delay (frames).
const NEAR: u64 = 4320;
const DELAY: u64 = 1440;
/// At first the gun is opened, or the empty magazine is removed: this has no click (s). Minimum time between two clicks (s).
const OPENS: f32 = 0.30;
const APART: f32 = 0.16;
/// A contact that is known too late by more than this is left out (frames).
const LATEST: f64 = 1440.0;
/// Before this time a snap without a magazine is that with which the reload of an empty gun begins (s).
const SNAPS: f32 = 1.0;
/// The title can regard a gun as loaded just before its bolt or its barrels close. For so long after that they are still felt (s).
const CLOSES: f32 = 0.20;

/// What a sound of a reload is: a magazine or a shell that goes in; a bolt, a cover, a cylinder or a barrel that is worked at any time; a bolt or a
/// slide that snaps forward, which is felt once something has gone in ([`SNAPS`]); or nothing that is felt.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Part {
    Seats,
    Works,
    Snaps,
    Minor,
}
use Part::*;

/// The waves of the guns of this build: bank, wave, grade, the earliest time of the contact (ms after the beginning of the sound) if a fainter one is
/// before it, and the part. A gun that was empty begins with the snap of its bolt, which is not felt. The bolt that goes back right before the last snap
/// is not felt either.
const KNOWN: [(u32, u16, f32, u16, Part); 114] = [
    // The bolts of sniper rifles and machine guns, and the covers of the latter.
    (422, 19, 0.30, 60, Works), (422, 36, 0.30, 60, Works), (422, 63, 0.30, 60, Works), (422, 23, 0.30, 40, Works), (422, 34, 0.30, 80, Works), (422, 58, 0.30, 80, Works), (422, 72, 0.30, 40, Works),
    // Rifles, sniper rifles and large pistols: the magazine, and the bolt.
    (422, 13, 0.22, 0, Seats), (422, 16, 0.22, 0, Seats), (422, 21, 0.22, 0, Seats), (422, 46, 0.22, 0, Seats), (422, 50, 0.22, 0, Seats), (422, 57, 0.22, 0, Seats), (422, 80, 0.22, 0, Seats),
    (422, 93, 0.22, 0, Seats), (1619, 32, 0.22, 40, Seats), (1619, 35, 0.22, 40, Seats),
    (422, 0, 0.22, 60, Snaps), (422, 1, 0.22, 50, Snaps), (422, 41, 0.22, 0, Snaps), (422, 44, 0.22, 0, Snaps), (422, 73, 0.22, 0, Snaps), (422, 82, 0.22, 60, Snaps), (422, 83, 0.22, 0, Snaps),
    (422, 91, 0.22, 50, Snaps),
    // Submachine guns with sounds of their own.
    (1619, 4, 0.22, 0, Seats), (1619, 11, 0.22, 0, Seats), (1619, 18, 0.22, 0, Seats), (1619, 34, 0.22, 0, Seats),
    (1619, 2, 0.22, 50, Snaps), (1619, 5, 0.22, 0, Snaps), (1619, 40, 0.22, 45, Snaps), (1619, 42, 0.22, 50, Snaps), (1619, 45, 0.22, 40, Snaps),
    (1619, 22, 0.22, 0, Snaps), (1619, 28, 0.22, 0, Snaps), (1619, 49, 0.22, 0, Snaps),
    // Pistols: the magazine, and the slide.
    (423, 11, 0.22, 0, Seats), (423, 22, 0.22, 0, Seats), (423, 25, 0.22, 0, Seats), (423, 41, 0.22, 0, Seats), (423, 56, 0.22, 0, Seats), (423, 60, 0.22, 0, Seats),
    (423, 2, 0.22, 30, Snaps), (423, 3, 0.22, 30, Snaps), (423, 23, 0.22, 30, Snaps), (423, 32, 0.22, 30, Snaps), (423, 63, 0.22, 30, Snaps),
    // Revolvers: the shells that fall out, and the cylinder that closes.
    (423, 42, 0.18, 0, Works), (423, 50, 0.18, 0, Works), (423, 10, 0.18, 40, Works), (423, 40, 0.18, 40, Works),
    // Shotguns: the shells, which the title accompanies only faintly, a pump, and barrels that open and close.
    (422, 10, 0.14, 0, Seats), (422, 18, 0.14, 0, Seats), (422, 55, 0.14, 0, Seats), (422, 61, 0.14, 0, Seats),
    (422, 20, 0.20, 100, Works), (422, 66, 0.20, 100, Works), (422, 69, 0.20, 100, Works), (422, 7, 0.16, 150, Works), (422, 67, 0.16, 150, Works), (422, 84, 0.16, 160, Works),
    // Launchers.
    (437, 6, 0.16, 0, Works), (438, 2, 0.38, 0, Works), (438, 12, 0.38, 0, Works), (438, 17, 0.38, 0, Works),
    // A magazine that is taken out, a bolt that goes back, a hand that takes hold of the gun, its sling.
    (422, 3, 0.0, 0, Minor), (422, 6, 0.0, 0, Minor), (422, 8, 0.0, 0, Minor), (422, 9, 0.0, 0, Minor), (422, 11, 0.0, 0, Minor), (422, 14, 0.0, 0, Minor), (422, 15, 0.0, 0, Minor),
    (422, 22, 0.0, 0, Minor), (422, 25, 0.0, 0, Minor), (422, 27, 0.0, 0, Minor), (422, 28, 0.0, 0, Minor), (422, 30, 0.0, 0, Minor), (422, 38, 0.0, 0, Minor), (422, 40, 0.0, 0, Minor),
    (422, 42, 0.0, 0, Minor), (422, 43, 0.0, 0, Minor), (422, 49, 0.0, 0, Minor), (422, 54, 0.0, 0, Minor), (422, 60, 0.0, 0, Minor), (422, 75, 0.0, 0, Minor), (422, 77, 0.0, 0, Minor),
    (422, 86, 0.0, 0, Minor), (422, 87, 0.0, 0, Minor), (422, 88, 0.0, 0, Minor), (422, 96, 0.0, 0, Minor),
    (422, 64, 0.0, 0, Minor), (423, 9, 0.0, 0, Minor), (423, 15, 0.0, 0, Minor), (423, 18, 0.0, 0, Minor), (423, 19, 0.0, 0, Minor), (423, 29, 0.0, 0, Minor), (423, 36, 0.0, 0, Minor),
    (438, 6, 0.0, 0, Minor), (438, 18, 0.0, 0, Minor), (438, 22, 0.0, 0, Minor), (438, 28, 0.0, 0, Minor),
    (1619, 1, 0.0, 0, Minor), (1619, 8, 0.0, 0, Minor), (1619, 9, 0.0, 0, Minor), (1619, 21, 0.0, 0, Minor), (1619, 29, 0.0, 0, Minor), (1619, 16, 0.0, 0, Minor), (1619, 19, 0.0, 0, Minor), (1619, 20, 0.0, 0, Minor), (1619, 26, 0.0, 0, Minor), (1619, 33, 0.0, 0, Minor), (1619, 38, 0.0, 0, Minor),
    (1619, 43, 0.0, 0, Minor),
];
/// Three small submachine guns, by their hashes: their only loud sound is a snap at the beginning of the reload.
const QUICK: [u32; 3] = [0x3b20_9582, 0x241c_85a2, 0x817f_229b];

/// How a contact is felt: what is struck, and the level of its highest peak at 100% for a click of 0.22. About 31 dB above the perception
/// threshold (felt.rs).
type Feel = (Thing, f32);
const SEATS: Feel = (Thing { modes: [[130.0, 2.5, 1.0], [200.0, 4.0, 0.7]], soft: 0.0010 }, 0.32);
const WORKS: Feel = (Thing { modes: [[170.0, 4.0, 1.0], [245.0, 6.0, 0.8]], soft: 0.0004 }, 0.37);
/// Exponent by which the level grows with the grade, and its limits.
const GROWS: f32 = 0.30;
const LEVELS: [f32; 2] = [0.85, 1.15];
/// The left hand works, the right one holds the gun.
const SIDE: f32 = -0.35;
/// Length of a window (frames), the number of them that is kept of a sound, and how many before and after the contact belong to it.
const WINDOW: f64 = 64.0;
const WINDOWS: usize = 170;
const AROUND: [usize; 2] = [9, 45];

/// Whether the sounds are analysed now, and when the weapon in the hand was last changed (frames of the ring; 0: never).
static LISTENS: AtomicBool = AtomicBool::new(false);
static CHANGED: AtomicU64 = AtomicU64::new(0);
/// For so long after a change the sounds are those of drawing and of putting away; an object that is thrown can leave the hand sooner (s).
const DRAWS: f32 = 2.0;
const DRAWS_THROWN: f32 = 0.9;

pub(super) fn listens() -> bool {
    LISTENS.load(Relaxed)
}

/// For ahead.rs: whether the windows of this sound are needed.
pub(super) fn wants(what: What) -> bool {
    listens() && matches!(what, What::Bank(bank) if PARTS.contains(&bank))
}

/// Called when the weapon in the player's hand is another one.
pub(crate) fn changed() {
    CHANGED.store(RING.got().max(1), Relaxed);
}

/// For small.rs, when a sound of the title for the controller begins: whether it belongs to a weapon that is handled and has no effect. In a
/// vehicle this kind has other meanings, and the characters' hands and the strokes after a shot have haptics of their own.
pub(super) fn muted(kind: Kind) -> bool {
    if kind != Kind::Handling || crate::title::driving() || crate::hands::lately() || super::strokes::works() {
        return false;
    }
    let changed = CHANGED.load(Relaxed);
    let draws = if crate::title::group() == group::THROWN { DRAWS_THROWN } else { DRAWS };
    crate::title::gun().1 || changed != 0 && RING.got().saturating_sub(changed) < (draws * RATE) as u64
}

/// The waves as in [`KNOWN`], and after them those that were found, with the title's grades.
struct Grades {
    of: [(u32, u16, f32, u16, Part); 200],
    many: usize,
}

/// What is known of a wave: its grade, the earliest time of its contact (ms), and the part of the gun, unless the grade is the title's.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Of {
    grade: f32,
    after: u16,
    part: Option<Part>,
}

impl Grades {
    fn new() -> Self {
        let mut of = [(0, 0, 0.0, 0, Minor); 200];
        of[..KNOWN.len()].copy_from_slice(&KNOWN);
        Self { of, many: KNOWN.len() }
    }

    fn get(&self, bank: u32, wave: u16) -> Option<Of> {
        let i = self.of.iter().position(|of| (of.0, of.1) == (bank, wave))?;
        Some(Of { grade: self.of[i].2, after: self.of[i].3, part: (i < KNOWN.len()).then_some(self.of[i].4) })
    }

    /// A click with this level came with the wave. The known ones stay, and the oldest others are replaced.
    fn learn(&mut self, bank: u32, wave: u16, grade: f32) {
        if let Some(i) = self.of.iter().position(|of| (of.0, of.1) == (bank, wave)) {
            if i >= KNOWN.len() {
                self.of[i].2 = self.of[i].2.max(grade);
            }
        } else {
            self.of[self.many] = (bank, wave, grade, 0, Minor);
            self.many = if self.many + 1 < self.of.len() { self.many + 1 } else { KNOWN.len() };
        }
    }
}

/// A sound: its source, the number of this sound there, its bank and wave, the time of its first sample, and that from which on its contact is
/// looked for; its loudest window so far, with the time of that; the end of the last window (frames of the ring); and whether it has been decided on.
#[derive(Clone, Copy, Default)]
struct Sound {
    id: u16,
    run: u16,
    bank: u32,
    wave: u16,
    began: u64,
    after: f64,
    top: f32,
    at: f64,
    until: f64,
    done: bool,
}

/// Used on the sound thread.
pub(super) struct Reload {
    told: ahead::Reader,
    clicks: heard::Reader,
    /// The title's clicks whose level is not known yet.
    waits: [Option<heard::Begun>; 8],
    sounds: [Sound; 16],
    /// The level of each window of these sounds, from their beginning on.
    tops: Box<[[f32; WINDOWS]; 16]>,
    next: usize,
    grades: Grades,
    player: Player<3>,
    /// The reload that is running: when it began and when the title ended it (frames of the ring), the time of its last click, and the number of its
    /// clicks other than those of a bolt.
    since: Option<u64>,
    over: Option<u64>,
    last: f64,
    seated: u32,
    /// For the log: number of clicks since the last call of [`Reload::told`].
    made: [u32; 2],
}

impl Reload {
    pub(super) fn new() -> Self {
        LISTENS.store(false, Relaxed);
        Self { told: ahead::Reader::new(), clicks: heard::Reader::new(), waits: [None; 8], sounds: [Sound { done: true, ..Sound::default() }; 16], tops: Box::new([[0.0; WINDOWS]; 16]), next: 0, grades: Grades::new(), player: Player::new(), since: None, over: None, last: 0.0, seated: 0, made: [0; 2] }
    }

    /// Called before each block of `frames`, whose first one is the frame `from` of the ring. `strong`: the configured strength, 0 if it is
    /// off; `loads`: whether the player reloads a gun on foot.
    pub(super) fn hears(&mut self, from: u64, frames: usize, strong: f32, loads: bool) {
        if strong > 0.0 && loads {
            if self.since.is_none() || self.over.is_some() {
                (self.told, self.clicks, self.waits) = (ahead::Reader::new(), heard::Reader::new(), [None; 8]);
                self.sounds = [Sound { done: true, ..Sound::default() }; 16];
                (self.since, self.over, self.last, self.seated) = (Some(from), None, 0.0, 0);
            }
        } else if self.since.is_some() && (strong == 0.0 || from > *self.over.get_or_insert(from) + (CLOSES * RATE) as u64) {
            self.since = None;
        }
        LISTENS.store(self.since.is_some(), Relaxed);
        let Some(since) = self.since else { return };
        while let Some(told) = self.told.next() {
            if told.began != 0 && let What::Bank(bank) = told.what && PARTS.contains(&bank) {
                self.takes(bank, &told);
            }
        }
        self.learns(from);
        let from = (from + scenes::sooner()) as f64;
        let quick = QUICK.contains(&crate::title::gun().0);
        let opens = since as f64 + if quick { 0.0 } else { f64::from(OPENS * RATE) };
        for i in 0..self.sounds.len() {
            let sound = self.sounds[i];
            let known = sound.until >= (sound.began as f64 + LONG).max(sound.after + SOON) || from >= (sound.began as f64 + SOON).max(sound.after);
            if sound.done || sound.top == 0.0 || sound.at >= from + frames as f64 || !known {
                continue;
            }
            self.sounds[i].done = true;
            let loud = sound.top * ahead::gains(sound.id, sound.run, sound.at as u64).map_or(0.0, |gains| gains[0].max(gains[1]));
            let of = self.grades.get(sound.bank, sound.wave).unwrap_or(Of { grade: if loud >= LOUD.0 { LOUD.1 } else { 0.0 }, after: 0, part: None });
            let opening = of.part == Some(Snaps) && self.seated == 0 && !quick && sound.at < since as f64 + f64::from(SNAPS * RATE);
            let over = self.over.is_some_and(|over| sound.at >= over as f64) && !matches!(of.part, Some(Snaps | Works));
            let grade = if opening || over { 0.0 } else { of.grade };
            let late = sound.at < from - LATEST || sound.at < opens || self.last > 0.0 && sound.at < self.last + f64::from(APART * RATE);
            if loud >= LEAST && grade >= COUNTS && !late {
                self.last = sound.at;
                self.makes(i, sound.at - from, Of { grade, ..of }, strong);
            }
        }
    }

    /// Schedules the contact of the sound `i`, whose loudest moment is `after` frames after the beginning of the block.
    fn makes(&mut self, i: usize, after: f64, of: Of, strong: f32) {
        let sound = self.sounds[i];
        // Shells are seated one after the other, a magazine only once.
        let shells = [group::SHOTGUN, group::REVOLVER].contains(&crate::title::group());
        let works = of.part.map_or(of.grade >= BOLT || self.seated > 0 && !shells, |part| part != Seats);
        self.seated += u32::from(!works);
        self.made[usize::from(works)] += 1;
        let (thing, level) = if works { &WORKS } else { &SEATS };
        let level = level * (of.grade / 0.22).powf(GROWS).clamp(LEVELS[0], LEVELS[1]) * strong;
        let at = (((sound.at - sound.began as f64) / WINDOW) as usize).min(WINDOWS - 1);
        // What comes right before the contact is left out as far as it is too late for that. The contact itself is always felt from its beginning on:
        // the rest of it alone is dull.
        let after = after.max(0.0);
        let from = at.saturating_sub(AROUND[0].min((after / WINDOW) as usize));
        let take = struck(&self.tops[i][from..(at + AROUND[1]).min(WINDOWS)], WINDOW as f32 / RATE, thing);
        let hands = grain::hands(SIDE).map(|hand| (hand * level).min(1.0));
        self.player.plays(take.into(), (after - (at - from) as f64 * WINDOW) as i32, hands);
    }

    /// Some windows of a sound.
    fn takes(&mut self, bank: u32, told: &Told) {
        let known = self.sounds.iter().position(|s| s.until > 0.0 && (s.id, s.run) == (told.id, told.run));
        let i = known.unwrap_or_else(|| {
            let i = self.next % self.sounds.len();
            let after = told.began + 48 * u64::from(self.grades.get(bank, told.wave).map_or(0, |of| of.after));
            self.tops[i] = [0.0; WINDOWS];
            (self.sounds[i], self.next) = (Sound { id: told.id, run: told.run, bank, wave: told.wave, began: told.began, after: after as f64, ..Sound::default() }, i + 1);
            i
        });
        let (sound, step) = (&mut self.sounds[i], f64::from(told.step));
        let ends = (sound.began as f64 + f64::from(PART * RATE)).max(sound.after + 2.0 * SOON);
        for (n, look) in told.looks[..told.n.min(told.looks.len())].iter().enumerate() {
            let at = told.at as f64 + n as f64 * step;
            // A sound that plays more slowly has longer windows.
            let place = |at: f64| ((at - sound.began as f64) / WINDOW).max(0.0) as usize;
            let last = place(at + step - 1.0).min(WINDOWS - 1);
            self.tops[i][place(at).min(last)..=last].iter_mut().for_each(|top| *top = top.max(look.top));
            if look.top > sound.top && (sound.after..ends).contains(&at) && !sound.done {
                (sound.top, sound.at) = (look.top, at + 0.5 * step);
            }
            sound.until = at + step;
        }
    }

    /// The level of the title's clicks, for the waves with which they come.
    fn learns(&mut self, from: u64) {
        for click in self.clicks.by_ref().filter(|click| click.what == CLICK) {
            if let Some(to) = self.waits.iter_mut().find(|to| to.is_none()) {
                *to = Some(click);
            }
        }
        for i in 0..self.waits.len() {
            // It has its level after 20 ms.
            let Some(click) = self.waits[i].take_if(|click| from > click.at + 960) else { continue };
            let grade = click.loud().into_iter().fold(0.0, f32::max);
            let near = |sound: &&Sound| sound.top > 0.0 && (sound.at as u64).abs_diff(click.at.saturating_sub(DELAY)) < NEAR;
            if let Some(sound) = self.sounds.iter().filter(near).max_by(|a, b| a.top.total_cmp(&b.top)) {
                self.grades.learn(sound.bank, sound.wave, grade);
            }
        }
    }

    /// Summary for the log since the last call. None: no clicks.
    pub(super) fn told(&mut self) -> Option<String> {
        let [seated, worked] = std::mem::take(&mut self.made);
        (seated + worked > 0).then(|| format!("reload: {seated} magazines or shells, {worked} times a bolt; {} waves known", self.grades.of.iter().filter(|of| of.0 != 0).count()))
    }

    /// Adds the clicks to a part of the block. Returns the level that they are about to have (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.player.add(to, 1.0 / LOUDER);
        self.player.soon(super::order::AHEAD) / LOUDER
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::tests::{Player, title};
    use super::super::{FRAME, felt, latency};
    use super::*;
    use crate::title::as_if;

    const PISTOL: (u32, u32) = (0x63701876, group::PISTOL);
    /// The wave of a [`Player`].
    const WAVE: u16 = 99;

    /// A rustle of 0.2 s with a click of 2 ms at `at` seconds.
    fn part(at: f32) -> Vec<f32> {
        let mut dice = super::super::rain::Dice(5);
        (0..(0.2 * RATE) as usize).map(|i| {
            let (t, noise) = (i as f32 / RATE, 2.0 * dice.roll() - 1.0);
            0.05 * noise + if (0.0..0.002).contains(&(t - at)) { noise.signum() } else { 0.0 }
        }).collect()
    }

    /// The signal of one hand during a reload that begins at 0.1 s, while these sounds of a bank begin at their times (s) with their gain;
    /// and the title's clicks, with their level.
    fn felt_of(reload: &mut Reload, sounds: &[(f32, u32, f32)], clicks: &[(f32, f32)], strong: f32, seconds: f32) -> Vec<f32> {
        let sounds: Vec<_> = sounds.iter().map(|&(at, bank, gain)| (at, (bank, WAVE), gain, 0.045)).collect();
        felt_with(reload, &sounds, clicks, strong, seconds)
    }

    /// The same for waves with these numbers in their bank, and the time from their beginning to the contact (s).
    fn felt_with(reload: &mut Reload, sounds: &[(f32, (u32, u16), f32, f32)], clicks: &[(f32, f32)], strong: f32, seconds: f32) -> Vec<f32> {
        latency::reset(31.0);
        reload.hears(RING.got(), 240, 0.0, false);
        let mut players: Vec<_> = sounds.iter().enumerate().map(|(i, (at, (bank, wave), gain, contact))| (*at, *gain, Player::one(60 + i as u16, What::Bank(*bank), part(*contact)).numbered(*wave))).collect();
        let (begin, mut fed, mut all) = (RING.got(), RING.got(), vec![]);
        while RING.got() < begin + (seconds * RATE) as u64 {
            let now = (RING.got() - begin) as f32 / RATE;
            for (at, gain, player) in players.iter_mut().filter(|p| now >= p.0) {
                let _ = at;
                player.frame([*gain; 2]);
            }
            for (i, (at, loud)) in clicks.iter().enumerate() {
                if (*at..*at + 0.03).contains(&now) {
                    heard::plays(700 + i as u16, CLICK, 1, [*loud; 2], RING.got(), || (Kind::Handling, 700.0));
                }
            }
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            while fed + 480 <= RING.got() {
                let mut block = [[0.0; 2]; 240];
                reload.hears(fed, 240, strong, now > 0.1);
                reload.add(&mut block);
                all.extend(block.map(|x| x[0] * LOUDER));
                fed += 240;
            }
        }
        reload.hears(fed, 240, 0.0, false);
        (0..3).for_each(|_| { ahead::frame([0; 3], true); RING.push(&[0.0; FRAME], &[0.0; FRAME]) });
        latency::reset(0.0);
        all
    }

    /// The events that are felt: when (s) and how strong (dB).
    fn events(all: &[f32]) -> Vec<(f32, f32)> {
        let db = felt::levels(all, 3);
        let mut is: Vec<(f32, f32)> = vec![];
        for (i, level) in db.iter().enumerate().filter(|(_, level)| **level > 22.0) {
            let t = i as f32 / 1000.0;
            match is.last_mut() {
                Some(last) if t - last.0 < 0.10 => if *level > last.1 { *last = (t, *level) },
                _ => is.push((t, *level)),
            }
        }
        is
    }

    /// The magazine and the slide have a click each, at the time of their contact, and the minor sounds of the reload have none.
    #[test]
    fn a_magazine_and_a_slide_are_felt_with_their_sound() {
        let _title = title();
        as_if(false, PISTOL, [None; 2]);
        let mut reload = Reload::new();
        // The empty magazine, two minor sounds, the magazine, the slide.
        let sounds = [(0.25, 423, 0.18), (0.70, 423, 0.10), (0.95, 422, 0.09), (1.30, 423, 0.25), (1.70, 423, 0.25)];
        let all = felt_of(&mut reload, &sounds, &[], 1.0, 2.1);
        let is = events(&all);
        println!("{is:.3?}");
        assert!(is.len() == 2 && is.iter().all(|is| (30.0..35.0).contains(&is.1)));
        // The contact is 45 ms after the beginning of the sound, which is mixed at the next frame. It is heard 20 ms after its time, and
        // the output is felt 31 ms after its own.
        assert!(is.iter().zip([1.30, 1.70]).all(|(is, at)| (0.025..0.055).contains(&(is.0 - at))), "{is:?}");
        assert!(reload.told().is_some_and(|line| line.contains("1 magazines or shells, 1 times a bolt")) && reload.told().is_none());
        assert!(all.iter().all(|x| x.abs() <= 1.0));
        // Weaker at 50%, and nothing at 0.
        let half = events(&felt_of(&mut reload, &sounds, &[], 0.5, 2.1));
        assert!(half.len() == 2 && half.iter().zip(&is).all(|(half, whole)| (4.0..8.0).contains(&(whole.1 - half.1))));
        assert!(felt_of(&mut reload, &sounds, &[], 0.0, 2.1).iter().all(|x| *x == 0.0));
        as_if(false, (0, 0), [None; 2]);
    }

    /// The level of the title's click decides from the second time on: a faint sound that has a strong one, and a loud sound that has none.
    #[test]
    fn a_wave_is_graded_by_the_click_of_the_title() {
        let _title = title();
        as_if(false, PISTOL, [None; 2]);
        for (gain, click, felt) in [(0.10, 0.30, [0, 1]), (0.25, 0.02, [1, 0])] {
            let mut reload = Reload::new();
            assert_eq!(reload.grades.get(423, WAVE), None);
            let times = [0, 1].map(|_| events(&felt_of(&mut reload, &[(1.0, 423, gain)], &[(1.08, click)], 1.0, 1.5)).len());
            assert_eq!((times, reload.grades.get(423, WAVE)), (felt, Some(Of { grade: click, after: 0, part: None })));
        }
        as_if(false, (0, 0), [None; 2]);
    }

    /// Of a gun that is drawn, held or put away nothing is felt; a vehicle, an object that is thrown and other things in the hand are not
    /// concerned.
    #[test]
    fn a_gun_that_is_drawn_or_put_away_is_silent() {
        let _title = title();
        let after = |seconds: f32| (0..(seconds * RATE) as usize / FRAME).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
        as_if(false, PISTOL, [None; 2]);
        assert!(muted(Kind::Handling) && !muted(Kind::Shots));
        as_if(true, PISTOL, [None; 2]);
        assert!(!muted(Kind::Handling), "in a vehicle these are the joints of a road");
        as_if(false, (0, 0), [None; 2]);
        changed();
        after(1.5);
        assert!(muted(Kind::Handling), "put away");
        after(0.6);
        assert!(!muted(Kind::Handling), "something else in the hand");
        as_if(false, (0x93E2_20BD, group::THROWN), [None; 2]);
        changed();
        after(0.8);
        assert!(muted(Kind::Handling));
        after(0.2);
        assert!(!muted(Kind::Handling), "it can be thrown");
        CHANGED.store(0, Relaxed);
        as_if(false, (0, 0), [None; 2]);
    }

    #[test]
    fn grades_are_kept() {
        let mut grades = Grades::new();
        let (bolt, found) = (Some(Of { grade: 0.30, after: 60, part: Some(Works) }), Some(Of { grade: 0.3, after: 0, part: None }));
        assert_eq!((grades.get(422, 19), grades.get(1, 2)), (bolt, None));
        for wave in 0..500 {
            grades.learn(7, wave, 0.3);
        }
        assert_eq!((grades.get(422, 19), grades.get(7, 499), grades.get(7, 0)), (bolt, found, None));
        grades.learn(7, 499, 0.1);
        assert_eq!(grades.get(7, 499), found);
        // What is known from the beginning does not depend on the title's clicks.
        grades.learn(422, 11, 0.5);
        assert_eq!(grades.get(422, 11).map(|of| of.grade), Some(0.0));
        assert!((0..KNOWN.len()).all(|i| (KNOWN[i].4 == Minor) == (KNOWN[i].2 == 0.0) && !KNOWN[..i].iter().any(|of| (of.0, of.1) == (KNOWN[i].0, KNOWN[i].1))));
    }

    /// The reload of a gun that was empty begins with a snap of its bolt or slide, which is not felt: only the magazine and the last snap are, also of
    /// the pair of waves of which the bolt consists. A gun that was not empty has the magazine alone. A small submachine gun has nothing but the snap
    /// at the beginning.
    #[test]
    fn one_click_for_the_magazine_and_one_for_the_bolt() {
        let _title = title();
        let (rifle, small) = ((0x298D_4E30, group::RIFLE), (QUICK[0], group::SMG));
        let felt = |gun, sounds: &[(f32, (u32, u16), f32, f32)]| {
            as_if(false, gun, [None; 2]);
            let mut reload = Reload::new();
            let is = events(&felt_with(&mut reload, sounds, &[], 1.0, 2.4));
            println!("{is:.3?}");
            (is.iter().map(|is| is.0).collect::<Vec<_>>(), reload.told().unwrap_or_default())
        };
        let near = |is: &[f32], at: &[f32]| is.len() == at.len() && is.iter().zip(at).all(|(is, at)| (is - at).abs() < 0.03);
        for (gun, empty, seats, back, snaps) in [
            (PISTOL, (423, 3), (423, 22), None, [(423, 23), (423, 23)]),
            (rifle, (422, 41), (422, 16), Some((422, 49)), [(422, 44), (422, 83)]),
        ] {
            let mut sounds = vec![(0.45, empty, 0.25, 0.045), (0.80, (422, 11), 0.25, 0.045), (1.20, seats, 0.25, 0.045), (1.80, snaps[0], 0.25, 0.045), (1.83, snaps[1], 0.25, 0.045)];
            sounds.extend(back.map(|back| (1.70, back, 0.25, 0.045)));
            let (is, told) = felt(gun, &sounds);
            assert!(near(&is, &[1.245, 1.845]) && told.contains("1 magazines or shells, 1 times a bolt"), "{is:.3?} {told}");
            let (is, told) = felt(gun, &[(0.80, (422, 11), 0.25, 0.045), (1.20, seats, 0.25, 0.045)]);
            assert!(near(&is, &[1.245]) && told.contains("1 magazines or shells, 0 times a bolt"), "{is:.3?} {told}");
        }
        let (is, _) = felt(small, &[(0.30, (1619, 49), 0.25, 0.045)]);
        assert!(near(&is, &[0.345]), "{is:.3?}");
        as_if(false, (0, 0), [None; 2]);
    }

    /// A contact right at the beginning of its sound is known too late to be felt with it: it follows as soon as possible, and is as strong as any other.
    #[test]
    fn an_early_contact_is_felt_whole() {
        let _title = title();
        as_if(false, PISTOL, [None; 2]);
        let of = |contact: f32| events(&felt_with(&mut Reload::new(), &[(0.8, (423, 56), 0.25, contact)], &[], 1.0, 1.4));
        let usual = of(0.060);
        for contact in [0.002, 0.012, 0.022, 0.035] {
            let is = of(contact);
            println!("{contact}: {is:.3?}, usually {usual:.3?}");
            assert!(is.len() == 1 && (is[0].1 - usual[0].1).abs() < 3.0 && (-0.01..0.04).contains(&(is[0].0 - 0.8 - contact)), "{contact}: {is:?} {usual:?}");
        }
        as_if(false, (0, 0), [None; 2]);
    }
}
