//! The water at the hull of a boat or a jet ski, by the title's own sounds of it: the splash as the hull falls back after a jump, a wave
//! that it meets, and the water that rushes up in a sharp turn. The sounds themselves are rendered (waves.rs): what is heard is felt.
//!
//! The title plays about 30 of these sounds at once. Most of them are the wash along the hull, which never stops while the boat goes: a
//! murmur, which is not rendered. Where the hull meets a wave, there is a splash of about 0.5 s and a deeper one 0.1 s after it. A fall
//! has five sounds at once, of up to 1.6 s. Only the events that hull.rs reports open the sounds:
//!
//! - A fall and a wave: those that begin around it, for a limited time. The script mostly finds the event 40 to 130 ms before its sound
//!   begins, and at times up to 100 ms after that.
//! - A sharp turn: the wash of the player's own hull, which the title also gives to the controller (ahead.rs, `is_players`). It becomes
//!   louder in a turn, and is rendered for as long as the hull slides sideways.
//!
//! The loudest sound of an event has the full strength of the event, and the others are as much weaker as they are quieter. Where the title
//! has no such sounds, hull.rs generates the water.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use super::ahead;
use super::contacts::{self, Contacts, Group};
use super::heard::What;
use super::hull::OUTWARDS;
use super::rain::{RATE, mix};
use super::waves::{self, Began};
use super::{RING, measure, scenes};

/// The banks with the sounds of a hull in the water.
const BANKS: [u32; 3] = [1582, 1605, 1722];
/// The wash along the hull: one of these waves after the other, every 0.61 s, each 0.8 s long.
const WASH: [u16; 10] = [42, 116, 367, 411, 444, 460, 462, 511, 583, 584];
/// By ear, the splash of a wave has -32 to -26 dB, and the wash in a sharp turn -33 to -26. A fall is louder. `felt`: the strength in a
/// fall at the higher speed of hull.rs; the other events have a share of this level.
const WATER: Group = Group { tone: waves::SPLASH, voices: 64, heard: [-50.0, -28.0], felt: [18.0, 37.7], rises: 0.150, tires: 0.0, peaks: contacts::PEAKS };
/// These shares: of the slowest fall; of a small, a middle and a big wave; and of a hull that slides at the least and at the full sideways
/// speed.
const FALLS: f32 = 0.80;
const WAVES: [f32; 3] = [0.33, 0.43, 0.62];
const SLIDES: [f32; 2] = [0.24, 0.43];
/// Time (s) for which a wave of each size and a fall have their full level, and the time constant with which they go out then: the
/// title's sounds go on, and what is left of them would be a murmur. An event is over below the share `OVER`.
const LONG: [[f32; 2]; 3] = [[0.20, 0.07], [0.27, 0.08], [0.35, 0.09]];
const FALL_LONG: [f32; 2] = [0.42, 0.12];
const OVER: f32 = 0.03;
/// Time in which the water swells (s): it has no edge. Time constants with which its level follows the slide (s).
const SWELLS: f32 = 0.035;
const FOLLOWS: [f32; 2] = [0.080, 0.120];
/// The sounds of an event begin within this time before and after it (frames); if there is none until `WAITS` (frames), it has none.
/// Sounds below this gain are not used; and the strength (dB, see [`WATER`]) from which on the sound of an event has begun: the wash of
/// other parts of the hull is weaker.
const BEFORE: u64 = 7200;
const AFTER: u64 = 12_000;
const WAITS: u64 = 9600;
const FAINT: f32 = 0.02;
const FOUND: f32 = 28.0;
/// The title has sounds of the player's hull as long as the last one of its wash was there this long ago at most (frames); and the time
/// constants with which [`Splash::found`] rises and falls (s).
const LATELY: u64 = 7200;
const FINDS: [f32; 2] = [0.030, 0.150];

/// A value `dt` seconds later that approaches another one with these time constants, upwards and downwards.
fn follows(is: f32, to: f32, [up, down]: [f32; 2], dt: f32) -> f32 {
    if (to - is).abs() < 0.01 { to } else { is + (to - is) * (dt / if to > is { up } else { down }).min(1.0) }
}

/// Whether the sounds are analysed now.
static LISTENS: AtomicBool = AtomicBool::new(false);

pub(super) fn listens() -> bool {
    LISTENS.load(Relaxed)
}

/// For waves.rs: whether the samples of this sound are needed.
pub(super) fn wants(what: What) -> bool {
    listens() && matches!(what, What::Bank(bank) if BANKS.contains(&bank))
}

/// An event at the hull.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Event {
    /// It falls onto the water; the share of the level of the fastest fall.
    Falls(f32),
    /// It meets a wave: its class (hull.rs), and its side from -1 (left) to 1 (right).
    Meets(usize, f32),
}

#[derive(Clone, Copy)]
struct Open {
    what: Event,
    /// Its level, and the side.
    loud: f32,
    side: f32,
    /// When it was reported (frames of the ring); and since when its sounds are rendered (frames of the title's mix).
    at: u64,
    since: Option<u64>,
    /// The loudest of its sounds so far by ear, at least the upper limit of [`WATER`] (dB).
    top: f32,
}

impl Open {
    fn long(&self) -> [f32; 2] {
        match self.what {
            Event::Falls(_) => FALL_LONG,
            Event::Meets(class, _) => LONG[class.min(LONG.len() - 1)],
        }
    }

    /// Time for which its sounds have been rendered at the time `at` of the title's mix (s).
    fn after(&self, at: u64) -> f32 {
        self.since.map_or(0.0, |since| at.saturating_sub(since) as f32 / RATE)
    }

    /// The share of its level at that time.
    fn share(&self, at: u64) -> f32 {
        let [long, fades] = self.long();
        (-(self.after(at) - long).max(0.0) / fades).exp()
    }

    /// Whether a sound can belong to it. The wash goes on all the time, and is not that of a wave.
    fn takes(&self, sound: &Began) -> bool {
        (self.at.saturating_sub(BEFORE)..=self.at + AFTER).contains(&sound.at) && (matches!(self.what, Event::Falls(_)) || !WASH.contains(&sound.wave))
    }
}

pub(super) struct Splash {
    pieces: waves::Reader,
    water: Contacts,
    /// The latest event, until it is over.
    open: Option<Open>,
    /// Level of the water while the hull slides sideways, and its side.
    slides: f32,
    outer: f32,
    /// When a sound of the wash of the player's hull was last there (frames of the ring; 0: never), and how far the title's sounds
    /// replace the generated ones in a sharp turn (0 to 1).
    own: u64,
    found: f32,
    /// How sure it is that the title has a sound for each wave: 2: the last one had one; 0: the last two had none.
    sure: u8,
    told: Told,
}

/// Diagnostic builds only: the sounds of the present event, each with the time from the event to it (ms); and the number of lines so far.
#[derive(Default)]
struct Told {
    sounds: [Option<(u16, f32)>; 16],
    lines: u32,
}

impl Told {
    fn takes(&mut self, open: &Open, sound: &Began) {
        if let Some(free) = self.sounds.iter_mut().find(|sound| sound.is_none()) {
            *free = Some((sound.wave, (sound.at as f32 - open.at as f32) / 48.0));
        }
    }

    fn ends(&mut self, open: &Open) {
        let sounds = std::mem::take(&mut self.sounds);
        self.lines += 1;
        if self.lines <= 200 {
            let sounds: Vec<_> = sounds.iter().flatten().map(|(wave, after)| format!("{wave} {after:+.0} ms")).collect();
            tracing::info!("TEST splash: {:?}, {}, by ear up to {:.0} dB; its sounds: {}", open.what, if open.since.is_some() { "found" } else { "not found" }, open.top, sounds.join(", "));
        }
    }
}

impl Splash {
    pub(super) fn new() -> Self {
        LISTENS.store(false, Relaxed);
        Self { pieces: waves::Reader::new(), water: Contacts::new(WATER), open: None, slides: 0.0, outer: 0.0, own: 0, found: 0.0, sure: 2, told: Told::default() }
    }

    /// Whether the title plays sounds of the player's hull now.
    pub(super) fn has(&self) -> bool {
        listens() && self.own != 0 && RING.got().saturating_sub(self.own) <= LATELY
    }

    /// How far the title's sounds replace the generated ones in a sharp turn, 0 to 1.
    pub(super) fn found(&self) -> f32 {
        self.found
    }

    /// An event at the hull begins; `strong`: the configured strength. Returns false if the title has no sounds of the hull.
    pub(super) fn opens(&mut self, what: Event, strong: f32) -> bool {
        let (there, loud, side) = match what {
            // In the air, the hull has no wash.
            Event::Falls(share) => (listens(), mix([FALLS, 1.0], share), 0.0),
            Event::Meets(class, side) => (self.has(), WAVES[class.min(WAVES.len() - 1)], OUTWARDS * side),
        };
        if there {
            if measure::ON && let Some(open) = &self.open {
                self.told.ends(open);
            }
            self.open = Some(Open { what, loud: loud * strong, side, at: RING.got(), since: None, top: WATER.heard[1] });
        }
        there
    }

    /// Called before each block of `frames`, whose first sample is frame `from` of the title's mixer. `on`: whether the sounds are
    /// needed at all. `slides`: while the hull slides sideways, the position of the outer side between the hands, the share of the level,
    /// and the configured strength. Returns a wave without a sound, which is to be generated.
    pub(super) fn hears(&mut self, from: u64, frames: usize, on: bool, slides: Option<(f32, f32, f32)>) -> Option<Event> {
        if LISTENS.swap(on, Relaxed) != on {
            (self.pieces, self.open, self.own, self.found, self.sure) = (waves::Reader::new(), None, 0, 0.0, 2);
        } else if !on && !self.water.plays() {
            self.slides = 0.0;
            return None;
        }
        for piece in self.pieces.by_ref().filter(|piece| wants(piece.what)) {
            self.water.takes(&piece);
        }
        let (at, now, dt, slides) = (from + scenes::sooner(), RING.got(), frames as f32 / RATE, slides.filter(|_| on));
        let Self { water, open, own, told, .. } = self;
        water.begins(at, |sound| {
            let mine = ahead::is_players(sound.id, sound.run);
            if mine {
                *own = now;
            }
            let loud = ahead::gains(sound.id, sound.run, sound.at).map_or(0.0, |gains| gains[0].max(gains[1]));
            let of_event = open.filter(|open| loud >= FAINT && open.takes(sound));
            if measure::ON && let Some(open) = of_event {
                told.takes(&open, sound);
            }
            of_event.is_some() || mine && slides.is_some()
        });
        if self.water.plays() {
            self.own = now;
        }
        if let Some((side, share, strong)) = slides {
            self.outer = side;
            self.slides = follows(self.slides, mix(SLIDES, share) * strong, FOLLOWS, dt);
        } else {
            self.slides = follows(self.slides, 0.0, FOLLOWS, dt);
        }
        self.found = follows(self.found, f32::from(u8::from(self.has())), FINDS, dt);
        // The level at the end of the block.
        let until = at + frames as u64;
        let (loud, side, under) = match self.open.map(|open| (open.loud * open.share(until), open)) {
            Some((loud, open)) if loud > self.slides => (loud, open.side, open.after(until) / SWELLS),
            _ => (self.slides, self.outer, 1.0),
        };
        self.water.up_to(self.open.map_or(WATER.heard[1], |open| open.top));
        self.water.turn(at, frames, loud, under, side, |_| false);
        self.closes(at, now)
    }

    /// Notes that the present event has a sound, and ends it if it is over or has none.
    fn closes(&mut self, at: u64, now: u64) -> Option<Event> {
        let open = self.open.as_mut()?;
        let ([heard, felt], is_wave) = (self.water.now(), matches!(open.what, Event::Meets(..)));
        open.top = open.top.max(heard);
        if open.since.is_none() && felt >= FOUND {
            open.since = Some(at);
            super::power::whole(open.long()[0]);
            if is_wave {
                self.sure = 2;
            }
        }
        let missing = open.since.is_none() && now > open.at + WAITS;
        if !missing && open.share(at) >= OVER {
            return None;
        }
        let open = self.open.take()?;
        if measure::ON {
            self.told.ends(&open);
        }
        // Where the others have a sound, a wave without one is not heard, and not felt either.
        let generated = missing && is_wave && self.sure == 0;
        if missing && is_wave {
            self.sure = self.sure.saturating_sub(1);
        }
        generated.then_some(open.what)
    }

    /// Adds the haptics to a part of the block, at the level of the title's mix.
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) {
        self.water.add(to);
    }

    /// Level of the last block (for order.rs), at that of the title's mix.
    pub(super) fn level(&self) -> f32 {
        self.water.level()
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::tests::{Player, title};
    use super::super::{FRAME, LOUDER, felt, latency};
    use super::*;

    const WATER: What = What::Bank(1605);
    /// A sound: when it begins (s), its bank, its number there, its wave, its gain, and whether the title gives it to the controller.
    type Sound = (f32, What, u16, Vec<f32>, f32, bool);

    /// The noise of water up to about 1 kHz with this course of its level, `long` s.
    fn noise(seed: u32, long: f32, course: impl Fn(f32) -> f32) -> Vec<f32> {
        let (mut dice, mut kept) = (seed.wrapping_mul(2_654_435_761) | 1, 0.0f32);
        (0..(long * RATE) as usize)
            .map(|i| {
                dice = dice.wrapping_mul(1_103_515_245).wrapping_add(12345);
                kept += 0.13 * ((dice >> 16) as f32 / 32768.0 - 1.0 - kept);
                let t = i as f32 / RATE;
                kept * course(t) * (t / 0.02).min((long - t) / 0.05).clamp(0.0, 1.0)
            })
            .collect()
    }

    /// The wash of the player's hull for `long` s: one sound of 0.8 s after the other. Around it others that are quiet or belong to
    /// other boats.
    fn wash(long: f32) -> Vec<Sound> {
        (0..(long / 0.6) as usize).flat_map(|i| {
            let (at, seed) = (0.02 + 0.6 * i as f32, 3 * i as u32);
            [(at, WATER, WASH[i % 10], noise(seed, 0.8, |t| 0.9 * (t / 0.2).min((0.8 - t) / 0.2).min(1.0)), 0.30, true), (at + 0.2, WATER, 540, noise(seed + 1, 0.7, |_| 0.7), 0.012, false), (at + 0.3, What::Bank(1071), 10, noise(seed + 2, 0.7, |_| 1.0), 0.3, false)]
        }).collect()
    }

    /// The sounds of a wave: a splash, and a deeper one after it.
    fn wave(at: f32) -> [Sound; 2] {
        let splash = |seed: u32, long: f32| noise(seed, long, |t| 1.3 * (t / 0.03).min(1.0) * (-t / 0.16).exp());
        [(at, WATER, 504, splash(91, 0.5), 0.22, false), (at + 0.1, WATER, 459, splash(92, 0.6), 0.15, false)]
    }

    /// Those of a fall: the blow of the water, and two splashes that go on.
    fn fall(at: f32) -> [Sound; 3] {
        let long = |seed: u32| noise(seed, 1.6, |t| (t / 0.05).min(1.0) * (-(t - 0.8).max(0.0) / 0.3).exp());
        [(at, WATER, 273, noise(95, 0.7, |t| 1.5 * (-t / 0.15).exp()), 0.35, true), (at + 0.035, WATER, 310, long(96), 0.10, true), (at + 0.035, WATER, 707, long(97), 0.10, true)]
    }

    /// The haptics while these sounds play, with these events; `slides`: the outer side and the share of the level at each time (s).
    /// Also returns the waves that are to be generated.
    fn felt_of(seconds: f32, sounds: Vec<Sound>, strong: f32, events: &[(f32, Event)], slides: impl Fn(f32) -> Option<(f32, f32)>) -> (Vec<[f32; 2]>, Vec<(f32, Event)>) {
        let _title = title();
        latency::reset(31.0);
        let (mut splash, on) = (Splash::new(), strong > 0.0);
        splash.hears(RING.got(), 240, on, None);
        assert_eq!((listens(), wants(WATER), wants(What::Bank(45))), (on, on, false));
        ahead::frame([1, 0, 0], true);
        let (from, mut fed, mut next, mut generated, mut all) = (RING.got(), RING.got(), 0, vec![], vec![]);
        let now = |at: u64| (at - from) as f32 / RATE;
        let mut players: Vec<_> = sounds.into_iter().enumerate().map(|(i, (at, what, number, wave, gain, pad))| (at, gain, pad, 500 + i as u16, Player::one(500 + i as u16, what, wave).numbered(number))).collect();
        while now(RING.got()) < seconds {
            for (_, gain, pad, id, player) in players.iter_mut().filter(|player| player.0 <= now(RING.got())) {
                if player.frame([*gain; 2]) && *pad {
                    ahead::on_pad(*id);
                }
            }
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            while events.get(next).is_some_and(|event| event.0 <= now(RING.got())) {
                if !splash.opens(events[next].1, strong) {
                    generated.push(events[next]);
                }
                next += 1;
            }
            while fed + 480 <= RING.got() {
                let mut block = [[0.0; 2]; 480];
                generated.extend(splash.hears(fed, 480, on, slides(now(fed)).map(|(side, share)| (side, share, strong))).map(|event| (now(fed), event)));
                splash.add(&mut block);
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
                fed += 480;
            }
        }
        splash.hears(RING.got(), 240, false, None);
        assert!(!listens() && !wants(WATER));
        (0..3).for_each(|_| { ahead::frame([0, 0, 0], true); RING.push(&[0.0; FRAME], &[0.0; FRAME]) });
        latency::reset(0.0);
        assert!(all.iter().flatten().all(|x| x.abs() < 1.0));
        (all, generated)
    }

    /// Level that is felt in a hand over 25 ms (dB), for each ms.
    fn db(of: &[[f32; 2]], hand: usize) -> Vec<f32> {
        felt::levels(&of.iter().map(|x| x[hand]).collect::<Vec<_>>(), 25)
    }

    fn most(of: &[f32], from: f32, to: f32) -> f32 {
        of[(1000.0 * from) as usize..((1000.0 * to) as usize).min(of.len())].iter().copied().fold(f32::MIN, f32::max)
    }

    /// From when to when it is felt: more than 20 dB (s).
    fn lasts(of: &[f32]) -> [f32; 2] {
        [of.iter().position(|db| *db > 20.0), of.iter().rposition(|db| *db > 20.0)].map(|at| at.unwrap_or(0) as f32 / 1000.0)
    }

    #[test]
    fn a_boat_that_goes_is_not_felt() {
        let sounds = wash(2.4).into_iter().chain(wave(0.8)).chain(wave(1.6)).collect();
        assert!(felt_of(2.4, sounds, 1.0, &[], |_| None).0.iter().all(|x| *x == [0.0; 2]));
    }

    /// Only the sounds that begin around the event, and for a limited time. The bigger the wave, the stronger.
    #[test]
    fn a_wave_is_felt_by_its_sounds() {
        for (class, range) in [(0, 24.0..28.0), (1, 27.0..30.5), (2, 30.0..34.0)] {
            let of = |strong: f32| felt_of(2.2, wash(2.2).into_iter().chain(wave(0.95)).collect(), strong, &[(0.9, Event::Meets(class, 0.0))], |_| None);
            let (all, generated) = of(1.0);
            let level = db(&all, 0);
            let ([begins, ends], top) = (lasts(&level), most(&level, 0.9, 1.6));
            println!("a wave {class}: {top:.1} dB, from {:.0} ms after its sound begins, for {:.0} ms", 1000.0 * (begins - 0.95), 1000.0 * (ends - begins));
            assert!(range.contains(&top) && (0.95..1.01).contains(&begins) && (0.10..0.60).contains(&(ends - begins)) && most(&level, 1.75, 2.2) < 8.0 && generated.is_empty(), "{class}: {top} {begins} {ends}");
            let half = most(&db(&of(0.5).0, 0), 0.9, 1.6);
            assert!((5.0..7.0).contains(&(top - half)), "{top} {half}");
        }
        // The sounds of a hop are also given to the controller, unlike those of a wave.
        let hop = [(0.95, WATER, 273, noise(95, 0.7, |t| 1.5 * (-t / 0.15).exp()), 0.35, true)];
        let hop = most(&db(&felt_of(1.8, wash(1.8).into_iter().chain(hop).collect(), 1.0, &[(0.9, Event::Meets(2, 0.0))], |_| None).0, 0), 0.9, 1.6);
        assert!((28.0..34.0).contains(&hop), "{hop}");
        // It is stronger in the hand from whose side it comes. Its sound can already have begun.
        let all = felt_of(2.0, wash(2.0).into_iter().chain(wave(0.80)).collect(), 1.0, &[(0.9, Event::Meets(2, 1.0))], |_| None).0;
        let [left, right] = [0, 1].map(|hand| most(&db(&all, hand), 0.9, 1.4));
        assert!(right > 27.0 && right > left + 3.0, "{left} {right}");
    }

    #[test]
    fn a_fall_ends_in_a_splash() {
        let felt = [0.0, 1.0].map(|share| {
            let level = db(&felt_of(2.2, fall(0.45).into(), 1.0, &[(0.40, Event::Falls(share))], |_| None).0, 0);
            let ([begins, ends], top) = (lasts(&level), most(&level, 0.4, 2.0));
            println!("a splash: {top:.1} dB, from {:.0} ms after its sound begins, for {:.0} ms; 0.2 s later {:.1} dB", 1000.0 * (begins - 0.45), 1000.0 * (ends - begins), most(&level, begins + 0.2, begins + 0.4));
            assert!((0.45..0.51).contains(&begins) && (0.3..0.8).contains(&(ends - begins)) && most(&level, begins + 0.2, begins + 0.4) > top - 11.0 && most(&level, 1.7, 2.2) < 5.0, "{begins} {ends}");
            top
        });
        assert!((32.5..35.0).contains(&felt[0]) && (34.5..37.0).contains(&felt[1]) && felt[1] > felt[0] + 1.5, "{felt:?}");
    }

    /// The wash of the own hull, for as long as it slides, stronger on the outer side; the faster it slides, the stronger.
    #[test]
    fn a_sharp_turn_is_felt_by_the_wash() {
        let of = |strong: f32, share: f32| felt_of(3.4, wash(3.4), strong, &[], move |t| (0.7..2.5).contains(&t).then_some((OUTWARDS, share)));
        let middle = |of: &[[f32; 2]], hand: usize| { let mut of = db(of, hand)[1000..2400].to_vec(); of.sort_by(f32::total_cmp); [of[100], of[700], of[1390]] };
        let (all, generated) = of(1.0, 1.0);
        let [outer, inner] = [middle(&all, 1), middle(&all, 0)];
        let level = db(&all, 1);
        println!("a sharp turn: {outer:.1?} dB, the other hand {inner:.1?}; it ends {:.0} ms after the slide", 1000.0 * (lasts(&level)[1] - 2.5));
        assert!((24.0..28.0).contains(&outer[1]) && outer[2] < 31.0 && outer[1] > inner[1] + 4.0 && generated.is_empty(), "{outer:?} {inner:?}");
        assert!(all[..33_600].iter().all(|x| *x == [0.0; 2]) && most(&level, 2.85, 3.3) < 10.0 && (0.70..0.85).contains(&lasts(&level)[0]), "{:?}", lasts(&level));
        let (slow, half) = (middle(&of(1.0, 0.0).0, 1)[1], middle(&of(0.5, 1.0).0, 1)[1]);
        assert!((3.5..7.0).contains(&(outer[1] - slow)) && (5.0..7.0).contains(&(outer[1] - half)), "{outer:?} {slow} {half}");
    }

    /// Without sounds of the hull each wave is generated at once. If there are any, a wave without one is not felt, until that is the rule.
    #[test]
    fn without_its_sounds_the_water_is_generated() {
        let waves: Vec<_> = (0..5).map(|i| (0.5 + 0.5 * i as f32, Event::Meets(i % 3, 0.1))).collect();
        let (all, generated) = felt_of(3.0, vec![], 1.0, &waves, |t| (1.0..2.0).contains(&t).then_some((OUTWARDS, 1.0)));
        assert!(generated == waves && all.iter().all(|x| *x == [0.0; 2]));
        let (all, generated) = felt_of(3.0, wash(3.0), 1.0, &waves, |_| None);
        assert!(generated.len() == 3 && generated.iter().zip(&waves[2..]).all(|(is, due)| is.1 == due.1 && (0.19..0.23).contains(&(is.0 - due.0))), "{generated:?}");
        assert!(most(&db(&all, 0), 0.0, 2.9) < 15.0);
        // Switched off: nothing is analysed.
        let sounds = wash(1.5).into_iter().chain(wave(0.5)).chain(fall(0.9)).collect();
        let (all, _) = felt_of(1.5, sounds, 0.0, &[(0.45, waves[2].1), (0.85, Event::Falls(1.0))], |_| Some((OUTWARDS, 1.0)));
        assert!(all.iter().all(|x| *x == [0.0; 2]));
    }
}
