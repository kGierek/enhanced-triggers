//! The vehicle workshop: each part that is bought is felt as it is fitted. src/shop.rs reports the purchases ([`bought`]).
//!
//! The title plays one voice of bank 455 per purchase, 48 to 53 ms after its script has started the sound, and sends nothing to
//! the controller. Each kind of part has a pattern of a few contacts in both hands ([`PATTERNS`]) that fits the length of its
//! sound, 0.5 to 1.9 s. Paint has one contact at the start and one at the end: a continuous signal is perceived as a hum.
//!
//! A pattern follows its sound. It starts where the voice becomes audible, and each further beat is played with the next contact
//! in the voice (things.rs), or at its latest time if there is none. The voice is read up to 100 ms ahead (ahead.rs), so these
//! contacts are known before they are due.
//!
//! A part that is removed has the beats in reverse order and at a lower level. A purchase ends the pattern of the previous one,
//! as it also ends its sound.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::{Acquire, Relaxed, Release}};

use super::grain::{Grains, Shape::{self, *}};
use super::heard::What;
use super::listen::number;
use super::rain::RATE;
use super::things::{Sort, Things};
use super::{LOUDER, RING, ahead, measure, scenes};

/// Kinds of parts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Part {
    /// Unspecified.
    Other,
    Paint,
    /// Material and finish of a surface.
    Finish,
    Decal,
    /// Bumpers, skirts, spoilers, grilles, bonnets.
    Panel,
    /// Several panels at once.
    Kit,
    /// Engine, gearbox, brakes, exhaust.
    Engine,
    Wheel,
    Suspension,
    Lights,
    Plate,
    Armour,
}
use Part::*;
const PARTS: [Part; 12] = [Other, Paint, Finish, Decal, Panel, Kit, Engine, Wheel, Suspension, Lights, Plate, Armour];

/// The bank from which the script of the workshop plays its sounds; its name is not known.
const BANK: u32 = 0xF50B_C596;
/// The sounds of purchases, by the hash of their name.
static SOUNDS: [(u32, Part); 8] = [
    (number("PURCHASE_DEFAULT", None), Other),
    (number("PURCHASE_RESPRAY", None), Paint),
    (number("PURCHASE_MATERIAL", None), Finish),
    (number("PURCHASE_DECAL", None), Decal),
    (number("PURCHASE_BODYWORK", None), Panel),
    (number("PURCHASE_FULL_KIT", None), Kit),
    (number("PURCHASE_PERFORMANCE_UPGRADE", None), Engine),
    (number("PURCHASE_TIRE_STYLE", None), Wheel),
];
/// Slots of a vehicle, by the hash of their name, that specify the kind of part more precisely than the sound. None: a part
/// without an effect. A name that the title does not use matches nothing.
static SLOTS: [(u32, Option<Part>); 10] = [
    (number("suspension", None), Some(Suspension)),
    (number("headlights", None), Some(Lights)),
    (number("lights", None), Some(Lights)),
    (number("neon", None), Some(Lights)),
    (number("plate", None), Some(Plate)),
    (number("license_plate", None), Some(Plate)),
    (number("number_plate", None), Some(Plate)),
    (number("armour", None), Some(Armour)),
    (number("armor", None), Some(Armour)),
    (number("horn", None), None),
];

/// The kind of part that the script's sound `name` of the bank `of` stands for; None: not a purchase in the workshop. A sound that
/// starts while the previous one with the same name is still playing has no bank (0) in the title's list.
pub(crate) fn part(name: u32, of: u32) -> Option<Part> {
    let known = SOUNDS.iter().find(|s| s.0 == name).map(|s| s.1);
    match of {
        BANK => known.or(Some(Other)),
        0 => known,
        _ => None,
    }
}

/// The kind of a part with the sound's kind `part` that is fitted into `slot`; None: no effect. Sounds of a specific kind take
/// precedence over the slot.
pub(crate) fn in_slot(part: Part, slot: u32) -> Option<Part> {
    match SLOTS.iter().find(|s| s.0 == slot) {
        Some((_, is)) if matches!(part, Other | Panel | Engine) => *is,
        _ => Some(part),
    }
}

/// The voices of these sounds.
const VOICES: What = What::Bank(455);

/// One contact.
struct Hit {
    /// Time after its beat (s).
    after: f32,
    /// Frequency (Hz) and level of the edge.
    edge: (f32, f32),
    /// Frequency (Hz), waveform and level of the body, which starts [`BODY`] later. Level 0: none.
    body: (f32, Shape, f32),
    /// Position between the left (-1) and the right hand (1).
    side: f32,
}
const fn hit(after: f32, edge: (f32, f32), body: (f32, Shape, f32), side: f32) -> Hit {
    Hit { after, edge, body, side }
}
const BODY: f32 = 0.003;

/// Contacts with fixed distances to each other.
struct Beat {
    /// Latest time after the start of the sound (s), and how much earlier a contact in the voice can trigger the beat (s).
    at: f32,
    sooner: f32,
    hits: &'static [Hit],
}
const fn beat(at: f32, sooner: f32, hits: &'static [Hit]) -> Beat {
    Beat { at, sooner, hits }
}

/// An impact wrench: strokes at 34 per second that become higher as the nut is tightened.
static WRENCH: [Hit; 5] = [
    hit(0.000, (150.0, 0.30), (92.0, Crisp, 0.24), 0.0),
    hit(0.029, (157.0, 0.31), (94.0, Crisp, 0.24), 0.0),
    hit(0.058, (165.0, 0.33), (96.0, Crisp, 0.25), 0.0),
    hit(0.087, (174.0, 0.35), (98.0, Crisp, 0.26), 0.0),
    hit(0.116, (184.0, 0.38), (100.0, Crisp, 0.27), 0.0),
];
/// Two clicks of a ratchet, 24 ms apart.
static RATCHET: [Hit; 2] = [hit(0.0, (196.0, 0.42), (114.0, Crisp, 0.28), 0.25), hit(0.026, (218.0, 0.48), (122.0, Crisp, 0.32), 0.25)];
/// A clip that engages, on the left and on the right side.
static CLIPS: [[Hit; 1]; 2] = [[hit(0.0, (212.0, 0.54), (120.0, Crisp, 0.34), -0.40)], [hit(0.0, (228.0, 0.55), (127.0, Crisp, 0.35), 0.40)]];

/// The patterns, in the order of [`PARTS`]. In both hands the main contacts are 31 to 36 dB above the perception threshold
/// (felt.rs), the strokes of the wrench 27 dB or more.
static PATTERNS: [&[Beat]; PARTS.len()] = [
    // One firm click: pressed and released.
    &[beat(0.0, 0.0, &[hit(0.0, (186.0, 0.44), (108.0, Crisp, 0.30), 0.0), hit(0.046, (222.0, 0.26), (134.0, Crisp, 0.14), 0.0)])],
    // The trigger of a spray gun, and a light tap.
    &[beat(0.0, 0.0, &[hit(0.0, (208.0, 0.50), (124.0, Crisp, 0.33), 0.20)]), beat(1.70, 0.25, &[hit(0.0, (134.0, 0.24), (76.0, Thud, 0.22), 0.0)])],
    &[beat(0.0, 0.0, &[hit(0.0, (192.0, 0.46), (114.0, Crisp, 0.30), -0.20)]), beat(0.40, 0.18, &[hit(0.0, (146.0, 0.24), (82.0, Thud, 0.24), 0.0)])],
    // Pressed on with one hand and then with the other.
    &[beat(0.0, 0.0, &[hit(0.0, (122.0, 0.24), (72.0, Thud, 0.24), -0.40)]), beat(0.24, 0.13, &[hit(0.0, (134.0, 0.26), (78.0, Thud, 0.27), 0.40)])],
    // A panel that is pushed home, and its clips.
    &[beat(0.0, 0.0, &[hit(0.0, (132.0, 0.30), (61.0, Heavy, 0.30), 0.0)]), beat(0.28, 0.16, &CLIPS[0]), beat(0.45, 0.15, &CLIPS[1])],
    &[
        beat(0.0, 0.0, &[hit(0.0, (128.0, 0.30), (58.0, Heavy, 0.29), 0.0)]),
        beat(0.24, 0.12, &CLIPS[0]),
        beat(0.64, 0.25, &[hit(0.0, (141.0, 0.32), (66.0, Heavy, 0.30), 0.0)]),
        beat(0.88, 0.12, &CLIPS[1]),
        beat(1.32, 0.30, &[hit(0.0, (134.0, 0.32), (62.0, Heavy, 0.31), 0.0)]),
    ],
    // Metal on metal: two frequencies without a common fundamental. Then a ratchet.
    &[beat(0.0, 0.0, &[hit(0.0, (236.0, 0.40), (59.0, Heavy, 0.34), 0.0), hit(0.009, (171.0, 0.34), (0.0, Crisp, 0.0), 0.0)]), beat(0.46, 0.30, &RATCHET), beat(0.72, 0.18, &RATCHET)],
    // Three nuts, and the wheel is seated.
    &[beat(0.0, 0.0, &WRENCH), beat(0.185, 0.02, &WRENCH), beat(0.370, 0.02, &WRENCH), beat(0.575, 0.05, &[hit(0.0, (126.0, 0.30), (59.0, Heavy, 0.32), 0.0)])],
    // The body drops onto its springs and rebounds.
    &[beat(0.0, 0.0, &[hit(0.0, (84.0, 0.16), (56.0, Heavy, 0.32), 0.0)]), beat(0.24, 0.04, &[hit(0.0, (92.0, 0.10), (64.0, Thud, 0.17), 0.0)])],
    // A switch: pressed and released.
    &[beat(0.0, 0.0, &[hit(0.0, (214.0, 0.44), (136.0, Crisp, 0.26), 0.0), hit(0.038, (240.0, 0.30), (150.0, Crisp, 0.16), 0.0)])],
    // Two screws.
    &[beat(0.0, 0.0, &SCREW[0]), beat(0.25, 0.06, &SCREW[1])],
    // A heavy plate that settles.
    &[beat(0.0, 0.0, &[hit(0.0, (116.0, 0.36), (55.0, Heavy, 0.40), 0.0)]), beat(0.20, 0.05, &[hit(0.0, (152.0, 0.24), (66.0, Thud, 0.22), 0.0)])],
];
/// A screw: three turns, and it is tight.
static SCREW: [[Hit; 4]; 2] = [
    [
        hit(0.000, (168.0, 0.24), (104.0, Crisp, 0.14), -0.35),
        hit(0.032, (180.0, 0.24), (108.0, Crisp, 0.14), -0.35),
        hit(0.064, (194.0, 0.25), (112.0, Crisp, 0.14), -0.35),
        hit(0.098, (152.0, 0.42), (96.0, Crisp, 0.32), -0.25),
    ],
    [
        hit(0.000, (174.0, 0.24), (106.0, Crisp, 0.14), 0.35),
        hit(0.032, (187.0, 0.24), (110.0, Crisp, 0.14), 0.35),
        hit(0.064, (201.0, 0.25), (115.0, Crisp, 0.14), 0.35),
        hit(0.098, (158.0, 0.42), (99.0, Crisp, 0.32), 0.25),
    ],
];

/// Level of a part that is removed, as a share of the level of the same one that is fitted (-3.5 dB).
const LIGHTER: f32 = 0.67;
/// Random variation of frequency and level: per beat, and per contact.
const UNLIKE: [[f32; 2]; 2] = [[0.05, 0.08], [0.02, 0.05]];

/// Beat `n` of a pattern: the range of its time after the start (s), and its contacts.
fn nth(part: Part, removed: bool, n: usize) -> Option<([f32; 2], &'static [Hit])> {
    let pattern = PATTERNS[part as usize];
    if !removed {
        return pattern.get(n).map(|b| ([b.at - b.sooner, b.at], b.hits));
    }
    let b = &pattern[pattern.len().checked_sub(n + 1)?];
    let at = pattern[pattern.len() - 1].at - b.at;
    Some(([(at - b.sooner).max(0.0), at], b.hits))
}

// Times in frames of the title's mixer (48 kHz).
/// The voice starts at most this long after the script has started the sound, and possibly shortly before that was detected.
const LATEST: u64 = 5760;
const BEFORE: u64 = 960;
/// Without a voice, a pattern starts this long after the script's sound (65 ms); with one that remains silent, this long after
/// the start of the voice (120 ms).
const NO_VOICE: u64 = 3120;
const SILENT: u64 = 5760;
/// Level from which on the voice is audible, and lowest level of a contact in it (highest point in the title's mix).
const AUDIBLE: f32 = 0.012;
const CONTACT: f32 = 0.016;
/// A contact in the voice triggers a beat if it has at least this share of the level of the loudest one so far. A beat is delayed
/// for one that follows its latest time within this time (40 ms).
const SHARE: f32 = 0.35;
const LATER: u64 = 1920;
/// Shortest pause between two beats (45 ms).
const PAUSE: u64 = 2160;
/// A purchase is over after this time even if its voice is not (3 s).
const LONGEST: u64 = 144_000;

/// Purchases passed from the script: the ring position at that time; and the hash of the sound's name, the kind of part (from
/// bit 32 on) and whether a part was removed (bit 40).
static BOUGHT: [[AtomicU64; 2]; 4] = [const { [const { AtomicU64::new(0) }; 2] }; 4];
static COUNT: AtomicU64 = AtomicU64::new(0);
/// Whether the voices of the workshop are analyzed now (scenes.rs, ahead.rs).
static LISTENS: AtomicBool = AtomicBool::new(false);

/// Whether the effect is enabled and has an output.
pub(crate) fn wanted() -> bool {
    super::plays() && super::is_new() && crate::settings::haptics_tuning() > 0.0
}

/// Called by the script when it starts the sound `name` of a purchase.
pub(crate) fn bought(name: u32, part: Part, removed: bool) {
    let n = COUNT.load(Relaxed);
    let what = u64::from(name) | (part as u64) << 32 | u64::from(removed) << 40;
    BOUGHT[n as usize % BOUGHT.len()].iter().zip([RING.got(), what]).for_each(|(to, x)| to.store(x, Relaxed));
    COUNT.store(n + 1, Release);
    // Before the voice starts, as the start of a voice is known only if the analysis is already active.
    LISTENS.store(true, Relaxed);
}

pub(super) fn listens() -> bool {
    LISTENS.load(Relaxed)
}

/// For ahead.rs and things.rs: contacts are searched for in the voices of purchases only.
pub(super) fn sort(what: What) -> Option<Sort> {
    (what == VOICES).then_some(Sort::Thing)
}

/// The voice of a purchase: its source, when it began, and the number of its wave.
#[derive(Clone, Copy)]
struct Voice {
    id: u16,
    run: u16,
    began: u64,
    wave: u16,
}

/// A contact in the voice: when it is heard, its level in the title's mix, and its frequency (Hz).
#[derive(Clone, Copy, Default)]
struct Struck {
    at: u64,
    loud: f32,
    hz: f32,
}
const STRUCK: usize = 32;

/// The current purchase.
struct Purchase {
    /// When the script started the sound.
    at: u64,
    name: u32,
    part: Part,
    removed: bool,
    voice: Option<Voice>,
    /// Where the voice becomes audible, and the last audible part of it so far.
    start: Option<u64>,
    end: u64,
    struck: [Struck; STRUCK],
    many: usize,
    /// The next beat, and the end of the last one.
    next: usize,
    last: u64,
    /// For the log: when each beat was played (s after the start), and whether a contact in the voice triggered it.
    given: [(f32, bool); 8],
}

impl Purchase {
    /// The first contact in the voice from `from` on until shortly after `latest` that can trigger a beat.
    fn next_contact(&self, from: u64, latest: u64) -> Option<u64> {
        let struck = &self.struck[..self.many];
        let least = SHARE * struck.iter().fold(0.0f32, |top, s| top.max(s.loud));
        let range = from.max(self.last + PAUSE)..latest + LATER;
        struck.iter().filter(|s| range.contains(&s.at) && s.loud >= least).map(|s| s.at).min()
    }
}

/// Source of the effect, used on the audio thread.
pub(super) struct Shop {
    grains: Grains,
    /// Purchases read so far.
    read: u64,
    sounds: ahead::Reader,
    things: Things,
    now: Option<Purchase>,
    /// For the log: purchases per kind.
    count: [u32; PARTS.len()],
    lines: u32,
}

impl Shop {
    pub(super) fn new(seed: u64) -> Self {
        LISTENS.store(false, Relaxed);
        Self { grains: Grains::new(seed), read: COUNT.load(Acquire), sounds: ahead::Reader::new(), things: Things::of(sort, [CONTACT; 2]), now: None, count: [0; PARTS.len()], lines: 0 }
    }

    /// Called before each block of `frames` frames, which contains the title's mix from the ring position `from` on. `strong`:
    /// the configured strength, 0 if disabled.
    pub(super) fn hears(&mut self, from: u64, frames: usize, strong: f32) {
        let count = COUNT.load(Acquire);
        if !(strong > 0.0) {
            (self.read, self.now) = (count, None);
            LISTENS.store(false, Relaxed);
            return;
        }
        if self.read < count {
            self.read = count;
            self.begins(BOUGHT[(count - 1) as usize % BOUGHT.len()].each_ref().map(|x| x.load(Relaxed)));
        }
        if self.now.is_some() {
            self.listen();
            self.beats(from, frames, strong);
            self.ends(from);
        }
    }

    fn begins(&mut self, [at, what]: [u64; 2]) {
        let Some(&part) = PARTS.get((what >> 32 & 0xFF) as usize) else { return };
        self.log();
        self.grains.call_off();
        self.things.forget();
        self.sounds = ahead::Reader::new();
        self.count[part as usize] += 1;
        self.now = Some(Purchase {
            at, name: what as u32, part, removed: what >> 40 & 1 != 0, voice: None, start: None, end: 0, struck: [Struck::default(); STRUCK], many: 0, next: 0, last: 0,
            given: [(0.0, false); 8],
        });
    }

    /// Reads what is known of the voice: where it becomes audible, and its contacts.
    fn listen(&mut self) {
        let Some(now) = &mut self.now else { return };
        for told in self.sounds.by_ref().filter(|told| told.what == VOICES && told.began != 0) {
            if now.voice.is_none() && (now.at.saturating_sub(BEFORE)..now.at + LATEST).contains(&told.began) {
                now.voice = Some(Voice { id: told.id, run: told.run, began: told.began, wave: told.wave });
            }
            if now.voice.is_none_or(|v| (v.id, v.run) != (told.id, told.run)) {
                continue;
            }
            let gain = ahead::gains(told.id, told.run, told.at).map_or(0.0, |[left, right]| left.max(right));
            for (i, look) in told.looks[..told.n.min(told.looks.len())].iter().enumerate() {
                if gain * look.top >= AUDIBLE {
                    now.end = told.at + (i as f32 * told.step) as u64;
                    now.start.get_or_insert(now.end);
                }
            }
        }
        self.things.looks();
        while let Some(thing) = self.things.next(u64::MAX) {
            if now.voice.is_some_and(|v| thing.at >= v.began) && now.many < STRUCK {
                now.struck[now.many] = Struck { at: thing.at, loud: thing.loud[0].max(thing.loud[1]), hz: thing.hz };
                now.many += 1;
            }
        }
    }

    /// Schedules the beats that are due in this block.
    fn beats(&mut self, from: u64, frames: usize, strong: f32) {
        let Some(now) = &mut self.now else { return };
        let sooner = scenes::sooner();
        let until = from + frames as u64 + sooner;
        let latest = now.voice.map_or(now.at + NO_VOICE, |v| v.began + SILENT);
        // By the time of the mixer: a voice can start until then.
        if now.start.is_none() && latest >= from + frames as u64 {
            return;
        }
        let start = *now.start.get_or_insert(latest);
        while let Some((range, hits)) = nth(now.part, now.removed, now.next) {
            let [earliest, latest] = range.map(|at| start + (at * RATE) as u64);
            let contact = if now.next > 0 { now.next_contact(earliest, latest) } else { None };
            let is = contact.unwrap_or(latest);
            if is >= until {
                return;
            }
            now.last = is + hits.last().map_or(0, |h| (h.after * RATE) as u64);
            if let Some(given) = now.given.get_mut(now.next) {
                *given = ((is - start) as f32 / RATE, contact.is_some());
            }
            now.next += 1;
            let after = is.saturating_sub(from + sooner) as f32 / RATE;
            let g = &mut self.grains;
            let [pitch, level] = UNLIKE[0].map(|by| g.unlike(by));
            let level = level * strong * if now.removed { LIGHTER } else { 1.0 };
            for h in hits {
                let [hz, loud] = UNLIKE[1].map(|by| g.unlike(by));
                let (hz, loud) = (hz * pitch, loud * level);
                g.strike(after + h.after, (h.edge.0 * hz, Crisp, h.edge.1 * loud), (h.body.0 * hz, h.body.1, h.body.2 * loud), BODY, h.side);
            }
        }
    }

    /// The purchase is over once its contacts and its voice have ended.
    fn ends(&mut self, from: u64) {
        let Some(now) = &self.now else { return };
        let beats = nth(now.part, now.removed, now.next).is_some();
        let voice = now.voice.is_some_and(|v| ahead::gains(v.id, v.run, from).is_some());
        if !beats && !voice && self.grains.rests() || from > now.at + LONGEST {
            self.log();
            self.now = None;
            LISTENS.store(false, Relaxed);
        }
    }

    /// Adds the contacts to a piece of the block and returns their level in the near future (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        let soon = self.grains.soon(super::order::AHEAD).min(1.0) / LOUDER;
        self.grains.blend(to);
        soon
    }

    /// Text for the log about the time since the last call. None: no purchase.
    pub(super) fn told(&mut self) -> Option<String> {
        let count = std::mem::take(&mut self.count);
        let each: Vec<String> = count.iter().zip(PARTS).filter(|(n, _)| **n > 0).map(|(n, part)| format!("{part:?} {n}x")).collect();
        (!each.is_empty()).then(|| format!("workshop: {}", each.join(", ")))
    }

    /// Diagnostic builds: one line per purchase, with the length of its sound, the contacts in it and the beats that were played.
    fn log(&mut self) {
        let Some(now) = self.now.as_ref().filter(|_| measure::ON && self.lines < 300) else { return };
        self.lines += 1;
        let start = now.start.unwrap_or(now.at);
        let ms = |at: u64, from: u64| (at as i64 - from as i64) as f32 / 48.0;
        let voice = now.voice.map_or("no voice".into(), |v| {
            format!("wave {} {:+.0} ms after the script, audible {:+.0} ms after its start and for {:.2} s", v.wave, ms(v.began, now.at), ms(start, v.began), ms(now.end, start) / 1000.0)
        });
        let struck: Vec<String> = now.struck[..now.many].iter().map(|s| format!("{:.3} s {:.3} at {:.0} Hz", ms(s.at, start) / 1000.0, s.loud, s.hz)).collect();
        let given: Vec<String> = now.given[..now.next.min(now.given.len())].iter().map(|(at, contact)| format!("{at:.3} s{}", if *contact { " (contact)" } else { "" })).collect();
        let left = PATTERNS[now.part as usize].len() - now.next;
        tracing::info!(
            "workshop: {:08X} {:?}{}: {voice}; contacts in the sound: {}; beats: {}{}",
            now.name,
            now.part,
            if now.removed { " removed" } else { "" },
            if struck.is_empty() { "none".into() } else { struck.join(", ") },
            if given.is_empty() { "none".into() } else { given.join(", ") },
            if left > 0 { format!(", {left} left out") } else { String::new() }
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::tests::{Player, title};
    use super::super::things::tests::{THINGS, sound};
    use super::super::{FRAME, felt, latency};
    use super::*;

    /// Source number of the voice; no other test uses it.
    const ID: u16 = 60;
    /// Frames by which the output lags behind the mixer.
    const LAG: usize = 432;

    /// Plays one purchase: the script starts the sound at 0.2 s and its voice follows 50 ms later. Returns the effect from the
    /// start of the voice on, at 100% and as at the actuators, and the times of the beats after the audible start (s).
    fn plays(part: Part, removed: bool, wave: Vec<f32>, strong: f32) -> (Vec<[f32; 2]>, Vec<(f32, bool)>) {
        delayed(part, removed, wave, strong, 0.0)
    }

    /// The same with an output that is delayed by so many ms.
    fn delayed(part: Part, removed: bool, wave: Vec<f32>, strong: f32, delay: f32) -> (Vec<[f32; 2]>, Vec<(f32, bool)>) {
        let _title = title();
        latency::reset(delay);
        let mut shop = Shop::new(11);
        for _ in 0..40 {
            ahead::frame([0; 3], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
        }
        let mut player = (!wave.is_empty()).then(|| Player::one(ID, VOICES, wave));
        let (first, mut fed, mut all, mut given) = (RING.got(), RING.got(), vec![], vec![]);
        for n in 0..720usize {
            if n == 38 {
                bought(0xBEA9_036D, part, removed);
            }
            if n >= 48 {
                let _ = player.as_mut().is_some_and(|p| p.frame([0.19; 2]));
            }
            ahead::frame([usize::from(listens()), 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            while fed + (480 + LAG) as u64 <= RING.got() {
                let mut block = [[0.0; 2]; 480];
                shop.hears(fed, 480, strong);
                if let Some(now) = &shop.now {
                    given = now.given[..now.next.min(8)].to_vec();
                }
                block.chunks_mut(128).for_each(|piece| _ = shop.add(piece));
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
                fed += 480;
            }
        }
        assert!(shop.now.is_none() && !listens(), "{part:?}: not over");
        assert_eq!(fed - first, all.len() as u64);
        (all[48 * FRAME..].to_vec(), given)
    }

    /// The levels in both hands (dB above the threshold) around a time after the start of the voice (s).
    fn level(of: &[[f32; 2]], at: f32, long: f32) -> [f32; 2] {
        let [from, to] = [at - 0.004, at + long].map(|t| ((t * RATE).max(0.0) as usize).min(of.len()));
        [0, 1].map(|hand| felt::over(&of[from..to].iter().map(|x| x[hand]).collect::<Vec<_>>()))
    }

    /// A sound of so many seconds that is constantly audible, without contacts after its start.
    fn even(seconds: f32) -> Vec<f32> {
        (0..(seconds * RATE) as usize).map(|i| 0.4 * (i as f32 * 0.21).sin()).collect()
    }

    #[test]
    fn each_purchase_has_a_pattern_in_both_hands() {
        for part in PARTS {
            for removed in [false, true] {
                let (of, given) = plays(part, removed, even(1.9), 1.0);
                assert_eq!(given.len(), PATTERNS[part as usize].len(), "{part:?}");
                let mut best = [f32::MIN; 2];
                for (n, (at, contact)) in given.iter().enumerate() {
                    let hits = nth(part, removed, n).unwrap().1;
                    let each = level(&of, *at, hits.last().unwrap().after + 0.090);
                    println!("{part:?}{} beat {n} at {at:.3} s: {:.1} and {:.1} dB", if removed { " removed" } else { "" }, each[0], each[1]);
                    assert!(!contact && each.iter().all(|l| *l > 21.0), "{part:?}: {each:?}");
                    best = [0, 1].map(|hand| best[hand].max(each[hand]));
                }
                let range = if removed { 27.0..34.0 } else { 30.0..36.5 };
                assert!(best.iter().all(|l| range.contains(l)), "{part:?} {removed}: {best:?}");
            }
        }
    }

    /// The strokes of the wrench are separate: the level falls by at least 4 dB between two of them.
    #[test]
    fn the_wrench_is_a_row_of_strokes_and_not_a_hum() {
        let (of, given) = plays(Wheel, false, even(0.7), 1.0);
        let by_ms = felt::levels(&of.iter().map(|x| x[0]).collect::<Vec<_>>(), 3);
        for (at, _) in &given[..3] {
            let ms = |after: f32| ((at + after) * 1000.0) as usize;
            let tops: Vec<f32> = WRENCH.iter().map(|h| by_ms[ms(h.after)..ms(h.after) + 16].iter().copied().fold(f32::MIN, f32::max)).collect();
            let gaps: Vec<f32> = WRENCH[1..].iter().map(|h| by_ms[ms(h.after) - 10..ms(h.after) + 3].iter().copied().fold(f32::MAX, f32::min)).collect();
            println!("at {at:.3} s: strokes {tops:.1?} dB, between them {gaps:.1?} dB");
            assert!(tops.iter().all(|l| *l > 26.0) && gaps.iter().zip(&tops).all(|(gap, top)| gap + 4.0 < *top), "{tops:?} {gaps:?}");
        }
    }

    /// The first beat is at the point where the voice becomes audible, the others at the contacts in it.
    #[test]
    fn a_pattern_follows_its_sound() {
        // 24 ms of silence, a contact, and two more at times other than those of the pattern.
        let mut wave = vec![0.0; (0.024 * RATE) as usize];
        for (from, seconds) in [(1usize, 0.17f32), (2, 0.26), (1, 0.43)] {
            let one = sound(0.25, THINGS[from].1);
            let long = (seconds * RATE) as usize;
            wave.extend((0..long).map(|i| one.get(i).copied().unwrap_or(0.0)));
        }
        let (of, given) = plays(Panel, false, wave, 1.0);
        println!("beats {given:.3?}");
        assert!(given[0].0.abs() < 0.002 && given[1].1 && (given[1].0 - 0.17).abs() < 0.012 && given[2].1 && (given[2].0 - 0.43).abs() < 0.012, "{given:?}");
        let first = of.iter().position(|x| x[0].abs() > 0.01).unwrap() as f32 / RATE;
        assert!((0.018..0.040).contains(&first), "the first contact {first:.3} s after the start of the voice");
    }

    /// An output with a higher latency than the title's sound gets the pattern earlier by the difference, as far as it is known ahead.
    #[test]
    fn the_latency_of_the_output_is_compensated() {
        let first = |of: &[[f32; 2]], from: f32| of[(from * RATE) as usize..].iter().position(|x| x[0].abs() > 0.01).unwrap() as f32 / RATE + from;
        let [direct, shared] = [20.0, 60.0].map(|delay| delayed(Decal, false, even(0.6), 1.0, delay).0);
        let [(a, b), (c, d)] = [&direct, &shared].map(|of| (first(of, 0.0), first(of, 0.1)));
        println!("starts {a:.3} and {b:.3} s, {c:.3} and {d:.3} s");
        assert!((0.0..0.003).contains(&a) && (b - d - 0.040).abs() < 0.002 && c <= a, "{a} {b} {c} {d}");
    }

    /// Without a voice the pattern starts 65 ms after the script's sound.
    #[test]
    fn a_purchase_without_a_voice_is_still_felt() {
        let (of, given) = plays(Lights, false, vec![], 1.0);
        let first = of.iter().position(|x| x[0].abs() > 0.01).unwrap() as f32 / RATE;
        assert!(given.len() == 1 && first < 0.030, "{given:?} {first}");
    }

    #[test]
    fn a_removed_part_is_reversed_and_lighter() {
        for part in PARTS {
            let whole = PATTERNS[part as usize];
            let times: Vec<f32> = (0..whole.len()).map(|n| nth(part, true, n).unwrap().0[1]).collect();
            assert!(times[0] == 0.0 && times.windows(2).all(|w| w[0] < w[1]) && nth(part, true, whole.len()).is_none(), "{part:?}: {times:?}");
            assert_eq!(times.last().copied(), whole.last().map(|b| b.at));
        }
        let [fitted, removed] = [false, true].map(|removed| {
            let (of, given) = plays(Armour, removed, even(1.0), 1.0);
            (given[1].0, (0..2).map(|n| level(&of, given[n].0, 0.09)[0]).collect::<Vec<_>>())
        });
        assert!((fitted.0 - removed.0).abs() < 0.002 && (2.0..5.5).contains(&(fitted.1[0] - removed.1[1])) && fitted.1[0] > fitted.1[1] && removed.1[1] > removed.1[0], "{fitted:?} {removed:?}");
    }

    /// The names are matched by their hash, as the title stores them.
    #[test]
    fn sounds_and_slots_state_the_kind() {
        for (name, is) in [
            (0xF856_6D64, Other), (0x34D2_1098, Paint), (0xDC2C_0C2F, Finish), (0x5C0A_9109, Decal), (0xBEA9_036D, Panel), (0x0EC9_E333, Kit), (0x1BEE_ECC9, Engine), (0x0976_0A81, Wheel),
        ] {
            assert_eq!((part(name, BANK), part(name, 0), part(name, 0x7B00_2D09)), (Some(is), Some(is), None), "{name:08X}");
        }
        assert_eq!((part(1, BANK), part(1, 0)), (Some(Other), None));
        let [springs, horn, engine] = ["suspension", "horn", "engine"].map(|name| number(name, None));
        assert_eq!([in_slot(Engine, springs), in_slot(Paint, springs), in_slot(Other, horn), in_slot(Engine, engine)], [Some(Suspension), Some(Paint), None, Some(Engine)]);
        assert!(PARTS.iter().enumerate().all(|(i, part)| *part as usize == i));
    }

    /// A purchase ends the pattern of the previous one; at 0% there is nothing.
    #[test]
    fn a_new_purchase_replaces_the_last_one() {
        let _title = title();
        let mut shop = Shop::new(3);
        let turn = |shop: &mut Shop, blocks: usize, strong: f32| {
            let mut all = vec![];
            for _ in 0..blocks {
                RING.push(&[0.0; FRAME], &[0.0; FRAME]);
                let mut block = [[0.0; 2]; FRAME];
                shop.hears(RING.got() - FRAME as u64, FRAME, strong);
                shop.add(&mut block);
                all.extend(block);
            }
            all
        };
        bought(1, Kit, false);
        turn(&mut shop, 60, 1.0);
        assert!(shop.now.as_ref().is_some_and(|now| now.part == Kit && now.next == 2));
        bought(2, Decal, false);
        turn(&mut shop, 1, 1.0);
        assert!(shop.now.as_ref().is_some_and(|now| now.part == Decal && now.next == 0));
        turn(&mut shop, 200, 1.0);
        assert_eq!((shop.now.is_none(), listens(), shop.told().as_deref()), (true, false, Some("workshop: Decal 1x, Kit 1x")));
        bought(3, Panel, false);
        assert!(listens() && turn(&mut shop, 100, 0.0).iter().all(|x| *x == [0.0; 2]) && !listens() && shop.told().is_none());
    }
}
