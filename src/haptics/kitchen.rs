//! Single contacts in a kitchen: the door of a fridge and those of a cupboard as they fall shut, and a bottle, a can or a bag that the
//! player throws into a bin. Each of them is one dry contact, at the moment of its sound. A door that opens or swings has none, nor has
//! anything that is taken out.
//!
//! The title gives the controller no copy of these sounds. ahead.rs analyses them up to 100 ms before they are heard.
//! - A door that shuts begins abruptly, as its edge meets the frame, and its impact follows: after 55 to 65 ms for a fridge, whose seal
//!   gives way first, and after 20 to 30 ms for a cupboard. A door that opens or swings begins faintly ([`Door`]).
//! - What is thrown away has sounds from several banks as it lands ([`LANDS`]), which steps and other objects have as well. src/falls.rs
//!   reports the landing 85 to 120 ms before it is heard: the first of these sounds after that is the one.

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::ahead::{self, Reader, Told};
use super::grain::{Grains, Shape::{self, *}};
use super::heard::What;
use super::items::{in_use, listens};
use super::rain::RATE;
use super::{LOUDER, RING, measure, scenes};

/// A contact of two parts: frequency (Hz), shape and level of each, and the delay of the second one (s).
type Contact = ([(f32, Shape, f32); 2], f32);

/// A door of furniture. Levels are peaks, as mixed.
struct Door {
    name: &'static str,
    /// The bank of its sounds.
    bank: u32,
    /// Minimum level at the beginning of the sound ([`BEGINS`]) of a door that shuts: those that open or swing have half of it at most.
    begins: f32,
    /// The time after the beginning at which the loudest part of the impact is (ms), and its minimum and its usual level.
    after: Range<f32>,
    impact: f32,
    usual: f32,
    contact: Contact,
}

/// The beginning of a sound (ms).
const BEGINS: f32 = 12.0;
/// A fridge; and a cupboard, whose bank also has the doors of buildings (fittings.rs).
const DOORS: [Door; 2] = [
    Door { name: "a fridge", bank: 1528, begins: 0.055, after: 40.0..85.0, impact: 0.080, usual: 0.165, contact: FRIDGE },
    Door { name: "a cupboard", bank: 450, begins: 0.034, after: 14.0..32.0, impact: 0.044, usual: 0.070, contact: WOOD },
];
/// Exponent by which the level of a contact follows that of the impact, and the range of the factor.
const GROWS: (f32, [f32; 2]) = (0.3, [0.85, 1.15]);

// Levels are shares of the actuators' full scale at 100 %. The frequencies follow the strongest ones of the sounds below 250 Hz.
/// A fridge: the seal yields, so that the impact is dull and longer. 28 dB above the perception threshold, felt for 23 ms.
const FRIDGE: Contact = ([(100.0, Knock, 0.104), (88.0, Knock, 0.062)], 0.012);
/// A cupboard: wood on wood, with a click. 30 dB, 20 ms.
const WOOD: Contact = ([(205.0, Tick, 0.30), (98.0, Knock, 0.122)], 0.003);
/// Something hard in a bin, a bottle or a can: a light click. 29 dB, 12 ms. Something soft, a bag or a wrapper: 25 dB, 13 ms, without one.
const HARD: Contact = ([(236.0, Tick, 0.45), (140.0, Tick, 0.21)], 0.003);
const SOFT: Contact = ([(110.0, Round, 0.100), (0.0, Round, 0.0)], 0.003);
/// Random variation of pitch and level.
const UNLIKE: [f32; 2] = [0.03, 0.06];

/// The banks of objects that hit something, and the minimum level at the beginning of such a sound.
const LANDS: [u32; 6] = [257, 547, 554, 574, 1557, 1559];
const HEARD: f32 = 0.015;
// Times in frames of the ring.
/// The sound of a landing begins within this time after the report. Without one, the contact is at the end of it.
const COMES: Range<u64> = 1920..6240;
/// The player uses an object, or did so until this long ago (1 s).
const USED: u64 = 48_000;
/// An impact that is found later than this after its time is left out.
const LATEST: u64 = 1440;

/// The last landing that src/falls.rs has reported: its time (frames of the ring) from bit 1 on, and in bit 0 whether the object is hard.
/// 0: none.
static LANDED: AtomicU64 = AtomicU64::new(0);

/// What the player has eaten or drunk has landed in a bin at this time (frames of the ring). `hard`: a bottle or a can.
pub(super) fn lands(hard: bool, at: u64) {
    LANDED.store(at.max(1) << 1 | u64::from(hard), Relaxed);
}

/// For ahead.rs: whether this sound is analysed.
pub(super) fn wants(what: What) -> bool {
    let What::Bank(bank) = what else { return false };
    let landed = LANDED.load(Relaxed) >> 1;
    listens() && (DOORS.iter().any(|door| door.bank == bank) || LANDS.contains(&bank) && landed != 0 && RING.got() < landed + COMES.end)
}

/// The sound of a door: its source, the number of this sound there, and its wave; its door and its beginning (frames of the ring); its
/// level at the beginning; the level and the time of the loudest window of the impact; whether all of that is known, and whether it has
/// been used.
#[derive(Clone, Copy, Default)]
struct Sound {
    id: u16,
    run: u16,
    wave: u16,
    door: usize,
    began: u64,
    begins: f32,
    top: f32,
    at: u64,
    known: bool,
    done: bool,
}

impl Sound {
    const DONE: Self = Self { id: 0, run: 0, wave: 0, door: 0, began: 0, begins: 0.0, top: 0.0, at: 0, known: false, done: true };
}
/// Number of sounds that are followed at once.
const SOUNDS: usize = 8;

/// Generates the contacts. Used on the sound thread.
pub(super) struct Kitchen {
    told: Reader,
    sounds: [Sound; SOUNDS],
    /// The slot that is reused next.
    next: usize,
    grains: Grains,
    on: bool,
    /// Until when the player counts as one who uses an object (frames of the ring).
    used: u64,
    /// The last report ([`LANDED`]); the landing that has no contact yet, and the beginning of its sound (frames of the ring).
    last: u64,
    lands: Option<(u64, bool)>,
    heard: Option<u64>,
    /// For the log: the number of contacts of each door, that of landings, and of those without a sound.
    made: [u32; 4],
}

impl Kitchen {
    pub(super) fn new(seed: u64) -> Self {
        Self { told: Reader::new(), sounds: [Sound::DONE; SOUNDS], next: 0, grains: Grains::new(seed), on: false, used: 0, last: 0, lands: None, heard: None, made: [0; 4] }
    }

    /// Called before each block, after items.rs, whose first sample is frame `from` of the title's mixer and which has `frames` frames.
    /// `strong`: the configured strength; 0 if the option is off, in a cutscene and in a vehicle.
    pub(super) fn hears(&mut self, from: u64, frames: usize, strong: f32) {
        let (on, last) = (strong > 0.0, LANDED.load(Relaxed));
        if std::mem::replace(&mut self.on, on) != on {
            (self.told, self.sounds, self.used, self.last, self.lands) = (Reader::new(), [Sound::DONE; SOUNDS], 0, last, None);
        }
        if !on {
            return;
        }
        let now = from + scenes::sooner();
        let until = now + frames as u64;
        if in_use() {
            self.used = now + USED;
        }
        if std::mem::replace(&mut self.last, last) != last {
            (self.lands, self.heard) = (Some((last >> 1, last & 1 != 0)), None);
        }
        while let Some(told) = self.told.next() {
            self.takes(&told);
        }
        for i in 0..SOUNDS {
            let sound = self.sounds[i];
            if !sound.done && sound.known && sound.at < until {
                self.sounds[i].done = true;
                self.shuts(&sound, now, strong);
            }
        }
        if let Some((at, hard)) = self.lands
            && let due = self.heard.unwrap_or(at + COMES.end)
            && due < until
        {
            self.lands = None;
            self.does(if hard { HARD } else { SOFT }, due.saturating_sub(now), strong);
            self.made[2] += 1;
            self.made[3] += u32::from(self.heard.is_none());
            if measure::ON {
                let ms = |t: u64| (t as i64 - at as i64) as f32 / 48.0;
                tracing::info!("kitchen: into a bin, hard {hard}: its sound {:.0?} ms after the report, the contact {:.0} ms", self.heard.map(ms), ms(due.max(now)));
            }
        }
    }

    /// Consecutive windows of a sound.
    fn takes(&mut self, told: &Told) {
        let What::Bank(bank) = told.what else { return };
        let looks = &told.looks[..told.n.min(told.looks.len())];
        if let Some((at, _)) = self.lands
            && LANDS.contains(&bank)
            && (at + COMES.start..at + COMES.end).contains(&told.began)
            && self.heard.is_none_or(|heard| told.began < heard)
            && let Some(gains) = ahead::gains(told.id, told.run, told.at)
            && looks.iter().any(|look| look.top * gains[0].max(gains[1]) >= HEARD)
        {
            self.heard = Some(told.began);
        }
        let Some(door) = DOORS.iter().position(|door| door.bank == bank).filter(|_| told.began != 0) else { return };
        let known = self.sounds.iter().position(|s| (s.id, s.run, s.began) == (told.id, told.run, told.began));
        let i = known.unwrap_or_else(|| {
            let i = self.next;
            self.next = (i + 1) % SOUNDS;
            self.sounds[i] = Sound { id: told.id, run: told.run, wave: told.wave, door, began: told.began, ..Sound::default() };
            i
        });
        let (sound, after) = (&mut self.sounds[i], &DOORS[door].after);
        for (n, look) in looks.iter().enumerate() {
            let at = told.at + (n as f32 * told.step) as u64;
            let ms = at.saturating_sub(told.began) as f32 / 48.0;
            if ms < BEGINS {
                sound.begins = sound.begins.max(look.top);
            }
            if after.contains(&ms) && look.top > sound.top {
                (sound.top, sound.at) = (look.top, at);
            }
            sound.known |= ms >= after.end;
        }
    }

    /// The impact of a door is due now, if the sound is that of one that shuts. The title gives the controller the sounds of the doors of
    /// buildings.
    fn shuts(&mut self, sound: &Sound, now: u64, strong: f32) {
        let door = &DOORS[sound.door];
        let Some(gains) = ahead::gains(sound.id, sound.run, sound.at) else { return };
        let gain = gains[0].max(gains[1]);
        let (begins, impact) = (gain * sound.begins, gain * sound.top);
        let is = begins >= door.begins && impact >= door.impact && now < self.used && now < sound.at + LATEST && !ahead::is_players(sound.id, sound.run);
        if is {
            let (grows, [least, most]) = GROWS;
            let by = (impact / door.usual).powf(grows).clamp(least, most);
            self.does(door.contact, sound.at.saturating_sub(now), by * strong);
            self.made[sound.door] += 1;
        }
        if measure::ON && begins.max(impact) > 0.01 {
            let ms = |t: u64| (t as i64 - sound.began as i64) as f32 / 48.0;
            let text = if is { "shuts" } else { "does not shut" };
            tracing::info!("kitchen: {} {text}: no {}, begins with {begins:.3}, impact {impact:.3} after {:.0} ms, the contact after {:.0} ms", door.name, sound.wave, ms(sound.at), ms(sound.at.max(now)));
        }
    }

    /// Schedules a contact in `after` frames.
    fn does(&mut self, (parts, behind): Contact, after: u64, by: f32) {
        let (high, by) = (self.grains.unlike(UNLIKE[0]), by * self.grains.unlike(UNLIKE[1]));
        let [one, two] = parts.map(|(hz, shape, level)| (high * hz, shape, by * level));
        self.grains.strike(after as f32 / RATE, one, two, behind, 0.0);
    }

    /// Adds the contacts to a part of the block. Returns the highest level that is due soon (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        let soon = self.grains.soon(super::order::AHEAD).min(1.0) / LOUDER;
        self.grains.blend(to);
        soon
    }

    /// Statistics since the last call. None: nothing was generated.
    pub(super) fn told(&mut self) -> Option<String> {
        let [fridge, cupboard, bin, silent] = std::mem::take(&mut self.made);
        (fridge + cupboard + bin > 0).then(|| format!("kitchen: a fridge shut {fridge}x, a cupboard {cupboard}x, into a bin {bin}x, {silent} without a sound"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::tests::{Player, title};
    use super::super::felt::{best, lasts};
    use super::super::{FRAME, items, latency};
    use super::*;

    /// The level (peak) of a sound at these times (ms), linear between them.
    type Course = [(f32, f32)];
    /// A fridge and a cupboard: a door that shuts; and one that opens or swings, with its latch and its hinges.
    const SHUTS: [&Course; 2] = [
        &[(0.0, 0.137), (10.0, 0.060), (20.0, 0.018), (56.0, 0.012), (60.0, 0.165), (68.0, 0.130), (76.0, 0.070), (95.0, 0.055), (130.0, 0.025), (200.0, 0.0)],
        &[(0.0, 0.045), (6.0, 0.055), (14.0, 0.030), (20.0, 0.050), (25.0, 0.070), (40.0, 0.055), (60.0, 0.040), (100.0, 0.030), (160.0, 0.0)],
    ];
    const OPENS: [&Course; 2] = [
        &[(0.0, 0.002), (8.0, 0.024), (14.0, 0.006), (60.0, 0.033), (84.0, 0.043), (100.0, 0.060), (156.0, 0.094), (200.0, 0.040), (400.0, 0.0)],
        &[(0.0, 0.002), (8.0, 0.026), (15.0, 0.033), (20.0, 0.014), (60.0, 0.010), (66.0, 0.047), (80.0, 0.010), (250.0, 0.043), (400.0, 0.0)],
    ];
    /// The time of the impact in [`SHUTS`] (ms).
    const IMPACTS: [f32; 2] = [60.0, 25.0];
    /// The first sounds of something that lands.
    const FALLS: &Course = &[(0.0, 0.040), (5.0, 0.070), (15.0, 0.050), (40.0, 0.020), (100.0, 0.0)];

    fn wave(course: &Course, by: f32) -> Vec<f32> {
        let (mut dice, long) = (7u32, course[course.len() - 1].0);
        (0..(48.0 * long) as usize)
            .map(|i| {
                dice = dice.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let ms = i as f32 / 48.0;
                let n = course.iter().rposition(|(at, _)| *at <= ms).unwrap().min(course.len() - 2);
                let ([(from, a), (to, b)], up) = ([course[n], course[n + 1]], dice >> 16 & 1 == 0);
                (a + (b - a) * (ms - from) / (to - from)) * if up { by } else { -by }
            })
            .collect()
    }

    /// Output latency for the tests (ms), as it is with a cable.
    const DELAY: f32 = 31.0;
    /// The time at which the first sound begins (ms), and that at which it is mixed: with the next frame of the mixer.
    const AT: f32 = 100.0;
    const BEGINS_AT: f32 = 101.3;

    /// How something is played: whether the player uses an object, whether the title gives the sounds to the controller, the strength, and
    /// for how long (ms).
    struct How {
        used: bool,
        pad: bool,
        strong: f32,
        long: u64,
    }
    const USES: How = How { used: true, pad: false, strong: 1.0, long: 700 };

    /// Plays these sounds: when each of them begins (ms), its bank and its samples. `report`: when something lands in a bin, and whether it
    /// is hard. Returns the signal at the actuators, whose sample 0 is felt as the sound at 0 ms is heard, and the number of contacts.
    fn plays(sounds: Vec<(f32, u32, Vec<f32>)>, report: Option<(f32, bool)>, how: &How) -> (Vec<[f32; 2]>, [u32; 4]) {
        const BLOCK: usize = 240;
        let _title = title();
        latency::reset(DELAY);
        LANDED.store(0, Relaxed);
        items::used(how.used);
        let (mut items, mut kitchen) = (items::Items::new(3), Kitchen::new(5));
        items.hears(RING.got(), 0, how.strong);
        kitchen.hears(RING.got(), 0, how.strong);
        for _ in 0..12 {
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
        }
        let mut players: Vec<_> = sounds.into_iter().enumerate().map(|(i, (at, bank, wave))| (30 + i as u16, at, Player::one(30 + i as u16, What::Bank(bank), wave))).collect();
        let (from, mut report) = (RING.got(), report);
        let (mut fed, mut all) = (from - scenes::sooner(), Vec::new());
        while RING.got() < from + 48 * how.long {
            let ms = (RING.got() - from) as f32 / 48.0;
            for (id, _, player) in players.iter_mut().filter(|(_, at, _)| ms >= *at) {
                if player.frame([1.0, 0.8]) && how.pad {
                    ahead::on_pad(*id);
                }
            }
            if let Some((_, hard)) = report.take_if(|(at, _)| ms >= *at) {
                lands(hard, RING.got());
            }
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            while fed + 2 * BLOCK as u64 <= RING.got() {
                let mut block = [[0.0; 2]; BLOCK];
                items.hears(fed, BLOCK, how.strong);
                kitchen.hears(fed, BLOCK, how.strong);
                assert!(kitchen.add(&mut block) <= 1.0 / LOUDER);
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
                fed += BLOCK as u64;
            }
        }
        items.hears(fed, BLOCK, 0.0);
        assert!(!wants(What::Bank(DOORS[0].bank)));
        items::used(false);
        ahead::frame([0; 3], true);
        latency::reset(0.0);
        assert!(all.iter().flatten().all(|x| x.abs() <= 1.0));
        (all, kitchen.made)
    }

    /// Begin and end of the signal (ms). NaN: silence.
    fn spans(all: &[[f32; 2]]) -> [f32; 2] {
        let is = |x: &[f32; 2]| x.iter().any(|x| x.abs() > 1e-4);
        [all.iter().position(is), all.iter().rposition(is)].map(|n| n.map_or(f32::NAN, |n| n as f32 / 48.0))
    }

    /// Level above the perception threshold (dB), and for how long it is felt (ms).
    fn felt(all: &[[f32; 2]]) -> (f32, f32) {
        (best(all), lasts(&all.iter().map(|x| x[0]).collect::<Vec<_>>()).1)
    }

    fn door(door: usize, course: &Course, by: f32, how: &How) -> (Vec<[f32; 2]>, [u32; 4]) {
        plays(vec![(AT, DOORS[door].bank, wave(course, by))], None, how)
    }

    #[test]
    fn a_door_that_shuts_has_one_contact_at_its_impact() {
        for (n, level) in [28.0f32, 30.0].into_iter().enumerate() {
            for by in [0.85, 1.0, 1.5] {
                let (all, made) = door(n, SHUTS[n], by, &USES);
                let ([from, to], (loud, long)) = (spans(&all).map(|at| at - BEGINS_AT - IMPACTS[n]), felt(&all));
                println!("{}, {by}: {from:.1} to {to:.1} ms after the impact, {loud:.1} dB, felt for {long:.0} ms", DOORS[n].name);
                assert!(made == std::array::from_fn(|i| u32::from(i == n)), "{made:?}");
                assert!((-3.0..4.0).contains(&from) && to < 36.0 && (16.0..26.0).contains(&long), "{from} {to} {long}");
                assert!((loud - level).abs() < 1.8, "{loud}");
            }
        }
    }

    #[test]
    fn a_door_that_opens_or_swings_has_none() {
        let silent = |(all, made): (Vec<[f32; 2]>, [u32; 4])| made == [0; 4] && spans(&all)[0].is_nan();
        for n in 0..2 {
            assert!(silent(door(n, OPENS[n], 1.0, &USES)), "{}", DOORS[n].name);
            // One in another room; one that somebody else shuts; the option is off.
            assert!(silent(door(n, SHUTS[n], 0.35, &USES)) && silent(door(n, SHUTS[n], 1.0, &How { used: false, ..USES })) && silent(door(n, SHUTS[n], 1.0, &How { strong: 0.0, ..USES })));
        }
        // The door of a building, which is in the same bank.
        assert!(silent(door(1, SHUTS[1], 1.0, &How { pad: true, ..USES })));
    }

    #[test]
    fn what_lands_in_a_bin_has_one_contact_with_its_sound() {
        for (hard, heard) in [(true, Some(88.0)), (false, Some(88.0)), (true, Some(110.0)), (false, None)] {
            // A step before it does not count, and there are several sounds as it lands.
            let step = (AT + 20.0, 574, wave(FALLS, 1.0));
            let mut sounds = vec![step];
            sounds.extend(heard.into_iter().flat_map(|at| [(0.0, 257), (10.0, 1557), (300.0, 257)].map(|(later, bank)| (AT + at + later, bank, wave(FALLS, 1.0)))));
            let (all, made) = plays(sounds, Some((AT, hard)), &How { used: false, ..USES });
            let ([from, to], (loud, long)) = (spans(&all).map(|at| at - BEGINS_AT), felt(&all));
            println!("hard {hard}, heard {heard:?}: {from:.1} to {to:.1} ms after the report, {loud:.1} dB, felt for {long:.0} ms");
            assert!(made == [0, 0, 1, u32::from(heard.is_none())], "{made:?}");
            let later = from - heard.unwrap_or(COMES.end as f32 / 48.0);
            assert!((-1.0..18.0).contains(&later) && to - from < 24.0 && long < 18.0, "{from} {to} {long}");
            assert!((if hard { 28.0..31.0 } else { 24.0..27.0 }).contains(&loud), "{loud}");
        }
        let (all, made) = plays(vec![(AT + 88.0, 257, wave(FALLS, 1.0))], Some((AT, true)), &How { strong: 0.0, ..USES });
        assert!(made == [0; 4] && spans(&all)[0].is_nan());
        // Such sounds without a landing are not even analysed.
        let (all, made) = plays(vec![(AT, 257, wave(FALLS, 1.0))], None, &USES);
        assert!(made == [0; 4] && spans(&all)[0].is_nan() && !wants(What::Bank(257)));
    }
}
