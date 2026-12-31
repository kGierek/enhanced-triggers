//! Impacts in single sounds: a bottle that is put down, a palm on a door, a snap of fingers, a clap of hands. In a
//! cutscene the title plays each of them as a voice of its own, and most are no louder than the background noise, so
//! that they cannot be found in the mix. Each sound is therefore analysed separately (ahead.rs). An impact is a short
//! peak with three times the level before it, which decays at once. It is reported once, shortly before it is heard,
//! with its loudness and its pitch.
//!
//! The banks were identified in the title's cutscenes: a beer that is opened or put down and the handle and the lock of
//! a door are in banks of their own, which contain almost nothing else. One bank contains all shoes, and possibly
//! hands. Of these sounds, only those that are as short as a knock, loud, and distinct from the steps around them are
//! reported. A missed event is preferred to a false one.
//!
//! items.rs and shop.rs use the same analysis for other banks during the game.

use super::ahead::{self, Look, Reader, SOURCES, Told};
use super::heard::What;
use super::kinds::{self, Kind};

/// How a sound is analysed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Sort {
    /// Each impact counts.
    Thing,
    /// Shoes, and possibly hands.
    Hands,
    /// Shoes and the ground under them: only their loudness is used.
    Shoes,
    /// A stream that contains speech: only a clap of hands or a snap of fingers counts.
    Talk,
}

/// The bank of the movements of people, and that of the ground under their shoes.
const PEOPLE: u32 = 1571;
const GROUND: u32 = 35;
/// Banks without impacts: menus and transitions between cutscenes (451, 457), clothes, and quiet continuous sounds of
/// the surroundings, such as wind, insects, a crowd or a room.
const NOTHING: [u32; 24] = [45, 47, 49, 256, 293, 299, 451, 457, 484, 486, 493, 494, 584, 585, 586, 588, 589, 626, 695, 913, 1401, 6931, 6932, 7024];

/// Banks of doors: handles, locks, and the door itself.
const DOORS: [u32; 2] = [40, 448];

/// Banks of bottles, glasses, cans and other small objects that are handled.
pub(super) const PROPS: std::ops::RangeInclusive<u32> = 1421..=1482;

/// Whether a sound that bypasses the effects is a stream of a cutscene. In long cutscenes the speech is there, together
/// with the sounds of the speakers' hands: a clap is not a sound of its own.
pub(super) fn is_talk(what: What) -> bool {
    matches!(what, What::Bank(bank) if !NOTHING.contains(&bank)) && kinds::known(what).is_none()
}

/// How a sound of a cutscene is analysed. None: not at all.
pub(super) fn sort(what: What) -> Option<Sort> {
    match what {
        What::Bank(PEOPLE) => return Some(Sort::Hands),
        What::Bank(GROUND) => return Some(Sort::Shoes),
        What::Bank(bank) if NOTHING.contains(&bank) => return None,
        _ => {}
    }
    match (kinds::known(what), what) {
        // In the scene of a script (stage.rs) water drips from a tap.
        (Some(Kind::Water), What::Bank(_)) if crate::stage::scene() => Some(Sort::Thing),
        (Some(Kind::Engines | Kind::Road | Kind::Weather | Kind::Water | Kind::Parachute | Kind::Menus | Kind::Phone | Kind::Steps), _) | (_, What::Made) => None,
        // As far as they are known, sounds that are composed of pieces are steps, menus and engines.
        (None, What::Piece(_)) => None,
        _ => Some(Sort::Thing),
    }
}

// ---- Detection of impacts --------------------------------------------------

/// Number of analysis windows ([`Look`], 1.33 ms) that are kept for each sound.
const KEPT: usize = 64;
/// An impact has `TIMES` the level of the loudest window in the range `BEFORE` before it. Then its level falls to the
/// share `GONE` within the range `WITHIN` after it, for `WAVE` windows, the period of a low-pitched sound. If the sound
/// begins with it, the share is `GOES`, as hardly any other sound begins at its highest level. For hands it is `THIRD`.
const TIMES: f32 = 3.0;
const BEFORE: [u32; 2] = [8, 28];
const GONE: f32 = 0.45;
const GOES: f32 = 0.65;
const WITHIN: [u32; 2] = [8, 31];
const WAVE: u32 = 4;
/// Number of windows after an impact in which the same sound has no other one.
const RESTS: u32 = 20;
/// An impact begins where the level reaches this share of its peak, at most `RISES` windows before the peak.
const BEGINS: f32 = 0.3;
const RISES: u32 = 7;
/// The length of an impact is the number of windows above this share of its peak.
const THIRD: f32 = 0.33;

/// A clap of hands or a snap of fingers in a stream with speech begins and ends abruptly, whereas a word continues. It
/// has `RISES_BY` times the highest level in the range `CLAP_BEFORE` before it; in the range `CLAP_AFTER` after it, at
/// most the share `LEFT_OF_IT` is left; its pitch is at least `CLAP_FROM` (Hz), and its length at most `CLAP_LONG`
/// windows. Claps have levels of 0.24 to 0.28. The only part of speech with this shape is a final consonant, at 0.07 or
/// less.
const RISES_BY: f32 = 6.0;
const CLAP_BEFORE: [u32; 2] = [4, 24];
const CLAP_AFTER: [u32; 2] = [9, 37];
const LEFT_OF_IT: f32 = 0.40;
const CLAP_FROM: f32 = 900.0;
const CLAP_LONG: u32 = 12;
/// Minimum level of a clap as a share of the recent level of the words, and the time constant with which that level
/// decays (windows). Final consonants have a fifth of it, claps 0.7 or more.
const LIKE_TALK: f32 = 0.45;
const TALK: f32 = 2250.0;

/// An impact in a sound.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Struck {
    /// Number of windows since it began.
    ago: u32,
    /// Its peak in the samples of the wave, its pitch (Hz), and its length (windows).
    top: f32,
    hz: f32,
    long: u32,
}

/// State of one sound.
#[derive(Clone)]
struct Voice {
    run: u16,
    sort: Option<Sort>,
    looks: [Look; KEPT],
    /// Number of windows so far; the window of a possible impact; and the first window in which there can be another
    /// one.
    n: u32,
    maybe: Option<u32>,
    next: u32,
    /// In a stream: the recent level of the words.
    talk: f32,
}

impl Voice {
    const fn new() -> Self {
        Self { run: 0, sort: None, looks: [Look { top: 0.0, hz: 0.0 }; KEPT], n: 0, maybe: None, next: 0, talk: 0.0 }
    }

    /// The window with this number; silence if it is not available.
    fn look(&self, n: u32) -> Look {
        if n < self.n && n + KEPT as u32 >= self.n { self.looks[n as usize % KEPT] } else { Look::default() }
    }

    /// Highest peak in this range of windows.
    fn most(&self, from: u32, to: u32) -> f32 {
        (from..=to).fold(0.0, |top, n| top.max(self.look(n).top))
    }

    /// Processes one window. `least`: minimum peak of an impact.
    fn step(&mut self, look: Look, least: f32) -> Option<Struck> {
        let now = self.n;
        self.looks[now as usize % KEPT] = look;
        self.n += 1;
        if look.top >= least && now >= self.next && self.maybe.is_none_or(|n| look.top > self.look(n).top) {
            // There is nothing before the start of the sound.
            let before = if now < BEFORE[0] { 0.0 } else { self.most(now.saturating_sub(BEFORE[1]), now - BEFORE[0]) };
            // A sound that only rises has no impact.
            self.maybe = (look.top >= TIMES * before).then_some(now);
        }
        let is = self.maybe?;
        let (top, age) = (self.look(is).top, now - is);
        let gone = if self.sort == Some(Sort::Hands) { THIRD } else if is < BEFORE[0] { GOES } else { GONE };
        if age >= WITHIN[0] + WAVE - 1 && self.most(now + 1 - WAVE, now) <= gone * top {
            (self.maybe, self.next) = (None, is + RESTS);
            let begins = (is.saturating_sub(RISES)..is).find(|n| self.look(*n).top > BEGINS * top).unwrap_or(is);
            // Pitch: the mean, weighted by the square of the level.
            let (sum, all) = (is.saturating_sub(2)..is + WITHIN[0]).map(|n| self.look(n)).fold((0.0, 1e-12), |(sum, all), l| (sum + l.top * l.top * l.hz, all + l.top * l.top));
            let long = (begins..=now).filter(|n| self.look(*n).top > THIRD * top).count() as u32;
            return Some(Struck { ago: now - begins, top, hz: sum / all, long });
        }
        if age > WITHIN[1] {
            self.maybe = None;
        }
        None
    }

    /// Processes one window of a stream with speech. A clap is known 50 ms after its peak.
    fn clap(&mut self, look: Look, least: f32) -> Option<Struck> {
        let now = self.n;
        self.looks[now as usize % KEPT] = look;
        self.n += 1;
        // The start of a stream is not a clap.
        let is = now.checked_sub(CLAP_AFTER[1]).filter(|is| *is > CLAP_BEFORE[0])?;
        let top = self.look(is).top;
        self.talk = (self.talk * (1.0 - 1.0 / TALK)).max(self.look(is - CLAP_BEFORE[0]).top);
        if top < least || is < self.next || top < LIKE_TALK * self.talk || top < self.most(is - 3, is + CLAP_AFTER[0] - 1) {
            return None;
        }
        let before = self.most(is.saturating_sub(CLAP_BEFORE[1]), is - CLAP_BEFORE[0]);
        let after = self.most(is + CLAP_AFTER[0], now);
        let (sum, all) = (is - 2..is + CLAP_AFTER[0]).map(|n| self.look(n)).fold((0.0, 1e-12), |(sum, all), l| (sum + l.top * l.top * l.hz, all + l.top * l.top));
        let (hz, long) = (sum / all, (is - 3..=now).filter(|n| self.look(*n).top > THIRD * top).count() as u32);
        if top < RISES_BY * before || after > LEFT_OF_IT * top || hz < CLAP_FROM || long > CLAP_LONG {
            return None;
        }
        self.next = now;
        let begins = (is - 3..is).find(|n| self.look(*n).top > BEGINS * top).unwrap_or(is);
        Some(Struck { ago: now - begins, top, hz, long })
    }
}

// ---- Selection -------------------------------------------------------------

/// An impact that is reported.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Thing {
    /// Its time (frames of the ring), up to 100 ms ahead.
    pub(super) at: u64,
    /// Its peak left and right, as mixed, and its pitch (Hz).
    pub(super) loud: [f32; 2],
    pub(super) hz: f32,
    /// It is that of a hand, or of a step that cannot be distinguished from one.
    pub(super) hands: bool,
    /// It is a clap of hands or a snap of fingers in a stream with speech.
    pub(super) claps: bool,
    /// It is a drop of water in the scene of a script.
    pub(super) drop: bool,
    /// The title also gives the sound to the pad: the player causes it.
    pub(super) players: bool,
    /// For the log: the sound.
    pub(super) what: What,
    pub(super) wave: u16,
}

impl Thing {
    pub(super) fn door(&self) -> bool {
        matches!(self.what, What::Bank(bank) if DOORS.contains(&bank))
    }

    /// Whether it is a bottle, a glass or a similar object.
    pub(super) fn prop(&self) -> bool {
        matches!(self.what, What::Bank(bank) if PROPS.contains(&bank))
    }
}

/// An impact that is not due yet.
#[derive(Clone, Copy, Debug)]
struct Waits {
    id: u16,
    run: u16,
    at: u64,
    struck: Struck,
    sort: Sort,
    what: What,
    wave: u16,
    /// Time since the start of its sound (frames of the ring).
    age: u64,
}

/// Minimum loudness of an impact: at the start of its sound, and later than `WITH_IT` in it (s), where most of a sound
/// is background. Clothes, chairs and people outside the picture are below it. A can that is opened has 0.056 to 0.11,
/// a bottle that is put down 0.13 to 0.33, a palm on a door 0.16.
pub(super) const LEAST: [f32; 2] = [0.045, 0.070];
const WITH_IT: f32 = 1.0;
/// A drop of water in the scene of a script (stage.rs) can be quieter than that: the range of its loudness and of its
/// pitch (Hz), its maximum length (windows), and the minimum time from one to the next (frames of the ring), so that a
/// rustling of clothes is not a row of drops.
const DROP: std::ops::Range<f32> = 0.02..0.12;
const DROP_HZ: std::ops::Range<f32> = 800.0..4500.0;
const DROP_LONG: u32 = 14;
const DRIPS: u64 = 12_000;
/// Minimum loudness of hands (shoes reach 0.097), and of a clap in speech. Maximum length of hands (windows), and their
/// minimum ratio to the loudest step of the last `LATELY` half-seconds. `UNDER`: factor for the loudness of the ground
/// under shoes.
const HAND: f32 = 0.11;
const CLAP: f32 = 0.12;
const SHORT: u32 = 10;
const OVER: f32 = 1.7;
const LATELY: u64 = 5;
const HALF_SECOND: u64 = 24_000;
const UNDER: f32 = 0.5;
/// Maximum number of hands within this time (frames of the ring). If there are more, they are the steps of a ped.
const MANY: usize = 4;
const IN: u64 = 192_000;

pub(super) struct Things {
    /// How the sounds are analysed ([`sort`] in a cutscene), and the minimum loudness of an impact ([`LEAST`] there).
    sorts: fn(What) -> Option<Sort>,
    least: [f32; 2],
    told: Reader,
    voices: Vec<Voice>,
    waits: Vec<Waits>,
    /// Loudness of the loudest step in each half-second, with the number of that half-second.
    steps: [(u64, f32); 16],
    hands: [u64; MANY],
    /// Time of the last drop of water.
    drop: u64,
    /// Number of impacts that were not reported: too quiet, too long, or not distinct from the steps around them.
    pub(super) left: u32,
}

impl Things {
    pub(super) fn new() -> Self {
        Self::of(sort, LEAST)
    }

    pub(super) fn of(sorts: fn(What) -> Option<Sort>, least: [f32; 2]) -> Self {
        Self { sorts, least, told: Reader::new(), voices: vec![Voice::new(); SOURCES], waits: Vec::with_capacity(64), steps: [(0, 0.0); 16], hands: [0; MANY], drop: 0, left: 0 }
    }

    /// Resets the state for another cutscene.
    pub(super) fn forget(&mut self) {
        self.told = Reader::new();
        self.waits.clear();
        self.voices.iter_mut().for_each(|v| (v.sort, v.n, v.maybe, v.next) = (None, 0, None, 0));
        (self.steps, self.hands, self.drop, self.left) = ([(0, 0.0); 16], [0; MANY], 0, 0);
    }

    /// Processes all windows since the last call.
    pub(super) fn looks(&mut self) {
        while let Some(told) = self.told.next() {
            self.takes(&told);
        }
    }

    fn takes(&mut self, told: &Told) {
        let Some(voice) = self.voices.get_mut(usize::from(told.id)) else { return };
        if voice.sort.is_none() || voice.run != told.run {
            let sort = if ahead::is_stream(told.id, told.run) { Some(Sort::Talk) } else { (self.sorts)(told.what) };
            *voice = Voice { run: told.run, sort, ..Voice::new() };
        }
        let (Some(sort), Some(gains)) = (voice.sort, ahead::gains(told.id, told.run, told.at)) else { return };
        let gain = gains[0].max(gains[1]);
        let time = |n: f32| told.at + (n.max(0.0) * told.step) as u64;
        let looks = &told.looks[..told.n.min(told.looks.len())];
        if sort == Sort::Shoes {
            let top = looks.iter().fold(0.0f32, |top, l| top.max(l.top));
            return step(&mut self.steps, told.at, UNDER * gain * top);
        }
        let least = if crate::stage::scene() { DROP.start } else { self.least[0].min(HAND) };
        for (i, look) in looks.iter().enumerate() {
            let struck = if sort == Sort::Talk { voice.clap(*look, CLAP / gain.max(1e-6)) } else { voice.step(*look, least / gain.max(1e-6)) };
            let Some(struck) = struck else { continue };
            let at = time(i as f32).saturating_sub((struck.ago as f32 * told.step) as u64);
            if self.waits.len() < self.waits.capacity() {
                self.waits.push(Waits { id: told.id, run: told.run, at, struck, sort, what: told.what, wave: told.wave, age: at.saturating_sub(told.began) });
            }
        }
    }

    /// The next impact before this time (frames of the ring).
    pub(super) fn next(&mut self, until: u64) -> Option<Thing> {
        loop {
            let first = (0..self.waits.len()).filter(|&i| self.waits[i].at < until).min_by_key(|&i| self.waits[i].at)?;
            let is = self.waits.swap_remove(first);
            // The sound has been stopped in the meantime.
            let Some(gains) = ahead::gains(is.id, is.run, is.at) else { continue };
            let (loud, found) = (gains.map(|g| g * is.struck.top), Thing { at: is.at, loud: [0.0; 2], hz: is.struck.hz, hands: is.sort == Sort::Hands, claps: is.sort == Sort::Talk, drop: false, players: ahead::is_players(is.id, is.run), what: is.what, wave: is.wave });
            let drop = is_drop(&is, loud[0].max(loud[1]));
            if self.counts(&is, loud[0].max(loud[1]), drop) {
                return Some(Thing { loud, drop, ..found });
            }
            self.left += 1;
        }
    }

    fn counts(&mut self, is: &Waits, loud: f32, drop: bool) -> bool {
        match is.sort {
            Sort::Talk => return loud >= CLAP,
            Sort::Hands => {}
            _ if drop => return is.at.abs_diff(std::mem::replace(&mut self.drop, is.at)) >= DRIPS,
            _ => return loud >= self.least[usize::from(is.age as f32 > WITH_IT * 48_000.0)],
        }
        let half = is.at / HALF_SECOND;
        let steps = self.steps.iter().filter(|(when, _)| *when + LATELY >= half && *when <= half + 1).fold(0.0f32, |top, (_, loud)| top.max(*loud));
        let many = self.hands[MANY - 1] != 0 && is.at.saturating_sub(self.hands[MANY - 1]) < IN;
        if is.struck.long <= SHORT && loud >= HAND && loud >= OVER * steps && !many {
            self.hands.rotate_right(1);
            self.hands[0] = is.at;
            return true;
        }
        step(&mut self.steps, is.at, loud);
        false
    }
}

/// Whether an impact of this loudness is a drop of water in the scene of a script.
fn is_drop(is: &Waits, loud: f32) -> bool {
    crate::stage::scene() && is.sort == Sort::Thing && DROP.contains(&loud) && DROP_HZ.contains(&is.struck.hz) && is.struck.long <= DROP_LONG
}

/// Stores the loudness of a step.
fn step(steps: &mut [(u64, f32); 16], at: u64, loud: f32) {
    let half = at / HALF_SECOND;
    let of = &mut steps[half as usize % 16];
    *of = (half, if of.0 == half { of.1.max(loud) } else { loud });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::ahead::tests::{Player, done, title};
    use super::super::{FRAME, RING};
    use super::*;

    const RATE: f32 = 48_000.0;
    const PROPS: What = What::Bank(1445);

    fn hiss(dice: &mut u32) -> f32 {
        *dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *dice as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
    fn tone(hz: f32, t: f32) -> f32 {
        (std::f32::consts::TAU * hz * t).sin()
    }
    fn dies(t: f32, in_ms: f32) -> f32 {
        (-t * 1000.0 / in_ms).exp()
    }
    /// A test sound with a peak of 1: its length (s), and its value at each time.
    pub(crate) fn sound(seconds: f32, at: impl Fn(f32, &mut u32) -> f32) -> Vec<f32> {
        let mut dice = 7u32;
        let all: Vec<f32> = (0..(seconds * RATE) as usize).map(|i| at(i as f32 / RATE, &mut dice)).collect();
        let top = all.iter().fold(0.0f32, |top, x| top.max(x.abs()));
        all.iter().map(|x| x / top * 0.98).collect()
    }
    /// Test sounds of objects and hands, each from its impact on: name and waveform.
    pub(crate) const THINGS: [(&str, fn(f32, &mut u32) -> f32); 7] = [
        ("a palm on a door", |t, d| 0.05 * hiss(d) * dies(t, 3.0) + (0.7 * tone(210.0, t) + 0.4 * tone(330.0, t)) * (t / 0.002).min(1.0) * dies(t, 18.0)),
        ("knuckles", |t, d| 0.1 * hiss(d) * dies(t, 2.0) + (0.8 * tone(340.0, t) + 0.3 * tone(700.0, t)) * dies(t, 9.0)),
        ("a finger on wood", |t, d| 0.15 * hiss(d) * dies(t, 2.0) + (0.8 * tone(480.0, t) + 0.2 * tone(900.0, t)) * dies(t, 10.0)),
        ("a bottle on wood", |t, d| 0.35 * hiss(d) * dies(t, 2.0) + (0.6 * tone(420.0, t) + 0.4 * tone(1150.0, t)) * dies(t, 12.0)),
        ("a clap", |t, d| (0.8 * tone(1300.0, t) + 0.5 * tone(1900.0, t) + 0.3 * hiss(d)) * dies(t, 7.0)),
        ("a snap", |t, d| (0.7 * tone(2700.0, t) + 0.6 * hiss(d)) * dies(t, 4.0)),
        ("a can that is opened", |t, d| 0.8 * hiss(d) * dies(t, 3.0) + 0.08 * hiss(d) * dies(t, 120.0)),
    ];

    /// Plays these sounds for a number of frames. For each: the frame in which it begins, and its level on both sides.
    /// Returns the reported impacts, and how far each of them is ahead of the mixer (ms).
    fn played(mut sounds: Vec<(usize, Player, f32)>, frames: usize) -> Vec<(Thing, f32)> {
        done(0);
        done(1);
        done(1);
        let (mut things, mut out) = (Things::new(), Vec::new());
        for f in 0..frames {
            sounds.iter_mut().filter(|s| s.0 <= f).for_each(|(_, player, gain)| { player.frame([*gain; 2]); });
            done(1);
            // The haptics are about 14 ms behind the mixer, and an impact is due 40 ms ahead of that.
            things.looks();
            while let Some(t) = things.next(RING.got() - 672 + 1920) {
                out.push((t, (t.at as f32 - RING.got() as f32) / 48.0));
            }
        }
        done(0);
        out
    }

    #[test]
    fn each_object_is_reported_once_and_in_time() {
        let _title = title();
        let mut heights = Vec::new();
        for (name, of) in THINGS {
            for loud in [0.05, 0.10, 0.5] {
                // The sound begins with the impact, or with 90 ms of quiet noise.
                for before in [0.0, 0.09] {
                    let wave = sound(before + 0.3, |t, d| if t < before { 0.05 * hiss(d) } else { of(t - before, d) });
                    let from = RING.got() + 3 * FRAME as u64;
                    let told = played(vec![(0, Player::one(3, PROPS, wave), loud)], 90);
                    assert_eq!(told.len(), 1, "{name}, {loud}, {before}: {told:?}");
                    let (t, sooner) = told[0];
                    let late = (t.at as f32 - from as f32) / 48.0 - 1000.0 * before;
                    assert!((-2.0..4.0).contains(&late) && (t.loud[0] / loud - 1.0).abs() < 0.12 && t.loud[1] == t.loud[0] && !t.hands, "{name}, {loud}, {before}: {late} ms off, {t:?}");
                    // An impact at the start of its sound is known at the end of that frame, any other one long before
                    // it is mixed.
                    assert!(if before > 0.0 { sooner > 20.0 } else { sooner > -6.0 }, "{name}, {loud}, {before}: {sooner} ms");
                    if loud == 0.5 && before == 0.0 {
                        heights.push(t.hz);
                    }
                }
            }
        }
        // The pitch increases from each of them to the next.
        assert!(heights.is_sorted() && heights[0] < 300.0 && (500.0..1000.0).contains(&heights[2]) && heights[5] > 4000.0, "{heights:?}");
    }

    #[test]
    fn continuous_and_swelling_sounds_are_no_impacts() {
        let _title = title();
        type Sound = fn(f32, &mut u32) -> f32;
        let all: [(&str, Sound); 6] = [
            ("an engine", |t, _| (tone(38.0, t) + 0.5 * tone(76.0, t)) * (t / 0.3).min(1.0)),
            ("wind", |t, d| hiss(d) * (0.6 + 0.4 * tone(0.7, t))),
            ("clothes", |t, d| hiss(d) * (t / 0.09).min(1.0) * ((0.4 - t) / 0.25).clamp(0.0, 1.0)),
            ("a word", |t, d| (0.3 * hiss(d) + tone(130.0, t) + 0.7 * tone(520.0, t) + 0.5 * tone(1300.0, t)) * (t / 0.045).min(1.0) * ((0.35 - t) / 0.1).clamp(0.0, 1.0)),
            ("a door on its way", |t, _| (tone(90.0, t) + 0.4 * tone(620.0, t)) * (t / 0.2).min(1.0) * ((1.1 - t) / 0.4).clamp(0.0, 1.0)),
            ("a bell", |t, _| tone(1900.0, t) * dies(t, 900.0)),
        ];
        for (name, of) in all {
            let told = played(vec![(0, Player::one(4, PROPS, sound(1.3, of)), 0.3)], 240);
            assert_eq!(told, [], "{name}");
        }
        // Steady noise with a tick in it, at the level of background noise and louder; and an impact that is too quiet.
        let ticks = sound(1.5, |t, d| 0.1 * hiss(d) + if t > 1.2 { THINGS[5].1(t - 1.2, d) } else { 0.0 });
        assert_eq!(played(vec![(0, Player::one(5, PROPS, ticks.clone()), 0.03)], 280), []);
        assert_eq!(played(vec![(0, Player::one(5, PROPS, ticks), 0.2)], 280).len(), 1);
        assert_eq!(played(vec![(0, Player::one(6, PROPS, sound(0.3, THINGS[3].1)), 0.012)], 60), []);
        // Banks without impacts.
        for bank in [451, 486, 1401, 7024] {
            assert_eq!(played(vec![(0, Player::one(6, What::Bank(bank), sound(0.3, THINGS[3].1)), 0.5)], 60), []);
        }
        assert_eq!([What::Made, What::Piece(0x554B_6D55), What::Piece(0x1234_5678), What::Bank(918), What::Bank(269)].map(sort), [None; 5]);
        assert_eq!([What::Bank(35), What::Bank(1571), What::Bank(448), What::Bank(5000), What::Bank(433)].map(sort), [Some(Sort::Shoes), Some(Sort::Hands), Some(Sort::Thing), Some(Sort::Thing), Some(Sort::Thing)]);
    }

    /// Hands and shoes are in one bank: only an impact that is distinct from the steps of the last seconds is that of a
    /// hand.
    #[test]
    fn a_hand_is_distinguished_from_the_steps_around_it() {
        let _title = title();
        let foot = || sound(0.3, |t, d| (0.6 * tone(420.0, t) + 0.5 * hiss(d)) * dies(t, 13.0));
        let steps = |loud: f32| (0..12).map(move |n| (20 + 90 * n, Player::one(10 + n as u16, What::Bank(PEOPLE), foot()), loud * (1.0 + 0.1 * (n % 3) as f32))).collect::<Vec<_>>();
        let clap = |at: usize, loud: f32| (at, Player::one(40, What::Bank(PEOPLE), sound(0.2, THINGS[4].1)), loud);
        // Walking peds, near and far.
        assert_eq!(played(steps(0.05), 1200), []);
        assert!(played(steps(0.12), 1200).len() <= 1, "at most the first one");
        // A clap during the steps, and after them.
        let told = |loud: f32, clap| { let mut all = steps(loud); all.push(clap); played(all, 2000).iter().filter(|t| t.0.hz > 1100.0).map(|t| t.0.hands).collect::<Vec<_>>() };
        assert_eq!([told(0.05, clap(600, 0.15)), told(0.12, clap(600, 0.15)), told(0.12, clap(1700, 0.15)), told(0.05, clap(600, 0.07))], [vec![true], vec![], vec![true], vec![]]);
        // Of a long series of blows, the first four are hands. The others count as steps.
        let fists = (0..12).map(|n| (20 + 70 * n, Player::one(60 + n as u16, What::Bank(PEOPLE), sound(0.2, THINGS[1].1)), 0.14)).collect();
        let told = played(fists, 1000).len();
        assert!((4..=5).contains(&told), "{told}");
    }

    /// In a stream with speech, only a clap and a snap of fingers are found, and only in a pause.
    #[test]
    fn only_hands_are_detected_during_speech() {
        let _title = title();
        let vowel = |t: f32| if (0.0..0.16).contains(&t) { (0.6 * tone(140.0, t) + 0.5 * tone(560.0, t) + 0.3 * tone(1700.0, t)) * (t / 0.012).min(1.0) * ((0.16 - t) / 0.05).min(1.0) } else { 0.0 };
        // A word that begins with a hard consonant, and one that ends with it.
        let word = move |t: f32, d: &mut u32| if t < 0.0 { 0.0 } else { 0.5 * hiss(d) * dies(t, 4.0) + vowel(t - 0.03) };
        let ends = move |t: f32, d: &mut u32| if t < 0.0 { 0.0 } else { vowel(t) + if t > 0.23 { 0.12 * hiss(d) * dies(t - 0.23, 4.0) } else { 0.0 } };
        type Sound<'a> = Box<dyn Fn(f32, &mut u32) -> f32 + 'a>;
        let told = |of: Sound, loud: f32| {
            done(0);
            (0..2).for_each(|_| { ahead::frame([1, 0, 3], false); RING.push(&[0.0; FRAME], &[0.0; FRAME]) });
            let mut player = Player::one(12, What::Bank(7674), sound(1.6, |t, d| of(t, d)));
            let (mut things, mut out, from) = (Things::new(), Vec::new(), RING.got());
            for _ in 0..330 {
                player.talks([loud; 2]);
                ahead::frame([1, 0, 3], false);
                RING.push(&[0.0; FRAME], &[0.0; FRAME]);
                things.looks();
                while let Some(t) = things.next(RING.got() - 672 + 1920) {
                    out.push(((t.at - from) as f32 / RATE, t.claps, (t.at as f32 - RING.got() as f32) / 48.0));
                }
            }
            done(0);
            out
        };
        for thing in [4, 5] {
            let all = told(Box::new(move |t, d| if t < 0.5 { 0.0 } else { THINGS[thing].1(t - 0.5, d) } + 0.4 * word(t - 0.75, d)), 0.3);
            assert!(matches!(all[..], [(at, true, sooner)] if (at - 0.5).abs() < 0.004 && sooner > 20.0), "{}: {all:?}", THINGS[thing].0);
            // Just before a word, within a word, and too quiet.
            assert_eq!(told(Box::new(move |t, d| if t < 0.5 { 0.0 } else { 0.5 * THINGS[thing].1(t - 0.5, d) } + word(t - 0.52, d)), 0.3), []);
            assert_eq!(told(Box::new(move |t, d| if t < 0.5 { 0.0 } else { THINGS[thing].1(t - 0.5, d) } + word(t - 0.42, d)), 0.3), []);
            assert_eq!(told(Box::new(move |t, d| if t < 0.5 { 0.0 } else { THINGS[thing].1(t - 0.5, d) }), 0.08), []);
        }
        assert_eq!(told(Box::new(|t, d| word(t - 0.3, d) + word(t - 0.6, d) + ends(t - 1.0, d)), 0.5), []);
        // A knock on a door is too low-pitched for a clap. Menus and other known sounds are not speech.
        for thing in [0, 1] {
            assert_eq!(told(Box::new(move |t, d| if t < 0.5 { 0.0 } else { THINGS[thing].1(t - 0.5, d) }), 0.3), [], "{}", THINGS[thing].0);
        }
        assert_eq!([What::Bank(7674), What::Bank(451), What::Made, What::Piece(5)].map(is_talk), [true, false, false, false]);
    }

    #[test]
    fn a_sound_that_is_stopped_early_is_not_reported() {
        let _title = title();
        let late = || sound(0.4, |t, d| if t < 0.09 { 0.03 * hiss(d) } else { THINGS[3].1(t - 0.09, d) });
        assert_eq!(played(vec![(0, Player::one(8, PROPS, late()), 0.3)], 60).len(), 1);
        // The title stops the sound after 30 ms: the impact is known, but not reported.
        done(0);
        (0..2).for_each(|_| done(1));
        let (mut things, mut player) = (Things::new(), Player::one(8, PROPS, late()));
        for f in 0..40 {
            if f < 6 {
                player.frame([0.3; 2]);
            }
            done(1);
            things.looks();
            assert!(f < 5 || !things.waits.is_empty() || f > 10);
            assert_eq!(things.next(RING.got() - 672 + 1920), None, "{f}");
        }
        assert!(things.waits.is_empty());
        // Nothing is left of the last cutscene.
        things.forget();
        assert!(things.voices.iter().all(|v| v.sort.is_none()) && things.left == 0);
        done(0);
    }
}
