//! Clicks for interface sounds of the title's scripts that have no haptics of their own: apps on the phone, the
//! character selection, menus of shops and mini games.
//!
//! The title plays most of its interface sounds together with a haptic piece, but not all of them. src/phone.rs reads
//! the title's lists of the sounds that scripts play, once per frame, and passes each new one to [`played`]. Its voice
//! starts in the mixer 35 to 70 ms later. A sound belongs to a menu if it is in the title's set for menus or has one of
//! the usual names ([`NAMED`]), and if that voice is from bank 451, which contains the title's interface sounds. All
//! other sounds are ignored: those of the world (doors, alarms, music, the character switch itself), but also messages
//! on the screen and exercises in the gym, which have sets of their own. No click is added where the title has a haptic
//! click of its own at the same moment.
//!
//! Sounds with the name of a keypad, a lock or an amount of cash are passed on to breakin.rs.
//!
//! The title's haptic piece for the phone and the weapon wheel is a tone of 270 to 470 Hz: 16 to 25 dB above the perception
//! threshold, and a step in the phone the least of all. It is replaced by the same clicks, by its frequency.
//!
//! What is heard and what is felt are one: a sound that clicks only some time after its beginning ([`LATE`]) has its click then. In the
//! weapon wheel the title starts the piece for a step 11 to 16 ms before the sound, which clicks 34 ms after its beginning, and the one for
//! another weapon in the same slot 16 ms after the sound, which begins with its click ([`FLIPS`]).
//!
//! The radio of a room is switched with the radio wheel, which has two sounds in that bank and no haptic piece: one as it opens,
//! which is when the title changes the radio, and one as it closes. The first one gets the click of a switch, the second one a
//! lighter one. src/switches.rs reports the wheel.
//!
//! A step to the left or right in the title's own menus (a value, an amount at a cash machine, a horizontal list) has a
//! haptic piece of the title that is not noticeable: 12 to 19 dB above the perception threshold and in that hand only,
//! or 10 dB in both hands. A step in both hands is added to it, 6 dB stronger on that side.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::{Acquire, Relaxed, Release}};

use super::breakin::{BreakIn, Does};
use super::grain::{Grains, Shape::*};
use super::heard::{self, What};
use super::kinds::{KINDS, Kind};
use super::listen::{Begun, Part, Tap, Wants, number};
use super::map::{Hands, Map};
use super::rain::RATE;
use super::swiped::Swiped;
use super::{LOUDER, RING, level};
use crate::pad::L1;

/// The bank of the title's interface sounds, and the haptic pieces that it plays with some of them.
pub(super) const INTERFACE: u32 = 451;
pub(super) const OWN: [u32; 2] = [0x2601_4BE2, 0x0E15_D162];
/// The bank of the sounds of a cash machine.
const MACHINE: u32 = 500;
/// The piece for a step to one side, and its lowest level (peak in the title's mix; 0.036 to 0.23 for a step). It
/// starts together with an interface sound or with one of a cash machine.
const SIDEWAYS: u32 = 0x31FF_1BC8;
const AS_STEP: f32 = 0.03;
/// Position between the hands of the step that is added to it: 6 dB less in the other hand.
const ASIDE: f32 = 0.625;
/// The waveform of [`INTERFACE`] for a step in a list. In lists of the title itself, such as the clothes in a wardrobe, no
/// script reports it, and the title mostly has no haptics for it. [`Waiting::name`] of such a step.
const BROWSES: u16 = 180;
const UNNAMED: u32 = 0;
/// The waveforms of [`INTERFACE`] as the radio wheel opens and as it closes, 0.3 s and 0.8 s after it was called up (measured).
const WHEEL: [u16; 2] = [464, 333];
/// When the wheel was last reported open on foot, and when it last clicked (frames of the ring, plus 1; 0: never). The report
/// counts for `STAYS` (frames): the second sound can come just after the wheel is gone.
static OPEN: AtomicU64 = AtomicU64::new(0);
static CLICKED: AtomicU64 = AtomicU64::new(0);
const STAYS: u64 = 12_000;

/// Called by the script while the radio wheel is open and the player is on foot.
pub(crate) fn wheel_is_open() {
    OPEN.store(RING.got() + 1, Relaxed);
}

/// Time since the wheel opened with a click (s).
pub(crate) fn wheel_clicked() -> f32 {
    match CLICKED.load(Relaxed) {
        0 => f32::MAX,
        at => (RING.got() + 1).saturating_sub(at) as f32 / RATE,
    }
}
/// The waveforms of [`INTERFACE`] that do not begin with their click, and its time (ms, measured): a step from one slot of the weapon wheel
/// to the next one, another page of the wheel, and a step and a selection in lists of scripts.
const LATE: [(u16, u64); 4] = [(438, 34), (96, 18), (56, 25), (360, 30)];
/// The waveform for another weapon in the same slot of the weapon wheel.
const FLIPS: u16 = 144;

/// Time from the beginning of an interface sound to its click (frames).
fn late(wave: u16) -> u64 {
    LATE.iter().find(|late| late.0 == wave).map_or(0, |late| 48 * late.1)
}
/// Frequency in the first frame of the piece [`OWN`]`[1]` (Hz) from which on it is a step (390 to 472); below it something is
/// selected, opened or closed (269 to 294).
const HIGH: f32 = 340.0;
/// Whether clicks from here replace that piece now.
static REPLACES: AtomicBool = AtomicBool::new(false);
static VOICES: Wants = Wants(&[What::Bank(INTERFACE), What::Bank(MACHINE), What::Piece(OWN[0]), What::Piece(OWN[1])]);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Click {
    /// One entry further in a list.
    Step,
    /// Confirmed, opened or started.
    Select,
    /// Closed, or one level back.
    Back,
    /// The scanner app points at a vehicle that it knows, or leaves one before the scan has ended.
    Known,
    /// The phone takes a picture: the shutter opens and closes.
    Shutter,
    /// A process finished successfully: two clicks, the second one stronger.
    Success,
    /// Not part of a menu: a contact of breakin.rs.
    Contact(Does),
}
use Click::*;

struct Named {
    name: &'static str,
    /// None: not an interface sound, or a continuous one.
    click: Option<Click>,
    /// The title has no noticeable haptics for it, or its voice is not from bank 451: the click does not depend on the
    /// voice being found.
    alone: bool,
}
const fn named(name: &'static str, click: Option<Click>, alone: bool) -> Named {
    Named { name, click, alone }
}
/// Sounds by name (joaat hashes in the title). UP_DOWN, ENTER, BACK, TOGGLE_CHARACTER, HEALTH_*, SCAN_* and AMOUNT_*
/// occur in the title; the others are the usual names of such sounds.
static NAMED: [Named; 31] = [
    named("UP_DOWN", Some(Step), false),
    named("LEFT_RIGHT", Some(Step), false),
    named("NAV_UP_DOWN", Some(Step), false),
    named("NAV_LEFT_RIGHT", Some(Step), false),
    named("ENTER", Some(Select), false),
    named("SELECT", Some(Select), false),
    named("CONFIRM", Some(Select), false),
    named("ACCEPT", Some(Select), false),
    named("PURCHASE", Some(Select), false),
    named("BACK", Some(Back), false),
    named("EXIT", Some(Back), false),
    named("CANCEL", Some(Back), false),
    named("QUIT", Some(Back), false),
    named("CLOSE", Some(Back), false),
    // Character selection: the title has a click of 10 dB above the perception threshold, which is not noticeable.
    named("TOGGLE_CHARACTER", Some(Step), true),
    named("HEALTH_INCREMENT", None, false),
    named("HEALTH_FULL_NOTIFICATION", None, false),
    // The camera of the phone, and its app that identifies vehicles.
    named("ZOOM_STEP", Some(Step), true),
    named("TAKE_PICTURE", Some(Shutter), true),
    named("SCAN_START", Some(Select), true),
    named("SCAN_LOOP", None, false),
    named("SCAN_SUCCESS", Some(Success), true),
    named("SCAN_STOP", Some(Known), true),
    named("SCAN_STATS", Some(Step), true),
    // The amount of cash on the screen rises: first a notification, one second later the amount itself.
    named("AMOUNT_INCREASE_NOTIFICATION", Some(Contact(Does::Notes)), true),
    named("AMOUNT_INCREASE", Some(Contact(Does::Booked)), true),
    // A keypad, and the dial of a safe with its pins, by the names used in the preceding title of the series.
    named("PIN_BUTTON", Some(Contact(Does::Key)), true),
    named("TUMBLER_TURN", Some(Contact(Does::Detent)), true),
    named("TUMBLER_PIN_FALL", Some(Contact(Does::Pin)), true),
    named("TUMBLER_PIN_FALL_FINAL", Some(Contact(Does::Opens)), true),
    named("TUMBLER_RESET", Some(Contact(Does::Slips)), true),
];
/// The hashes of these names, in the same order.
static HASHES: [u32; NAMED.len()] = {
    let (mut all, mut i) = ([0; NAMED.len()], 0);
    while i < all.len() {
        all[i] = number(NAMED[i].name, None);
        i += 1;
    }
    all
};
/// The title's set for menus: its other sounds are steps.
const MENU: u32 = number("FRONTEND_MENU_SOUNDS", None);
/// The set of the phone's camera; its name is not known.
const SCANNER: u32 = 0xD2C5_BFBD;
/// The set for the cash that the player carries. The one for the bank account is BANK_CASH_SOUNDS.
const WALLET: u32 = number("WALLET_CASH_SOUNDS", None);

fn known(name: u32) -> Option<&'static Named> {
    HASHES.iter().position(|hash| *hash == name).map(|i| &NAMED[i])
}

// Times in frames of the title's mixer (48 kHz).
/// The voice of a sound starts at most this long after the script event, and possibly shortly before it was seen.
const LATEST: u64 = 5760;
const BEFORE: u64 = 960;
/// Usual delay (48 ms), for sounds whose voice is not found.
const USUAL: u64 = 2304;
/// A haptic piece of the title within this distance belongs to the same sound. In the weapon wheel, the click of a piece waits for a sound
/// for `FOLLOWS`.
const SAME: u64 = 960;
const FOLLOWS: u64 = 1200;
/// Cash is counted by hand if an amount rises at most this long after a click of a menu: at a cash machine, the one at the
/// bank 0.25 s after the selection, and the one in the wallet as the notes have been taken. A transfer has no such click. Nor
/// has cash that is picked up or taken out of a register: it is not counted, and its amount changes on the screen up to two
/// seconds after the hand has taken it.
const PAID_IN: u64 = 48_000;
const PAID_OUT: u64 = 192_000;
/// The amount itself follows within this time.
const BOOKED: u64 = 144_000;

/// Of a step, a selection and a way back: frequency of the edge and of the body (Hz), level of the body relative to the
/// edge, and level of the edge (share of the actuators' range at 100 %). Above the perception threshold (felt.rs): 29.5
/// dB for a step, 32.5 dB for a selection, which is a single event, 30.5 dB for the way back, and
/// 31.5 dB for [`Known`].
const FEELS: [([f32; 2], f32, f32); 4] = [([200.0, 125.0], 0.30, 0.32), ([185.0, 112.0], 0.55, 0.45), ([165.0, 104.0], 0.50, 0.34), ([172.0, 108.0], 0.50, 0.38)];
/// The body starts this much later than the edge (s).
const BODY: f32 = 0.003;
/// Factors for a step and for a selection in the phone, 32 and 34 dB, and for a step of the zoom of its camera. These are single events,
/// and the hand is less sensitive for a while after gunfire.
const PHONE: [f32; 2] = [1.35, 1.20];
const ZOOM: f32 = 1.25;
/// Factor for the clicks of the phone while a finger on the touchpad moves its selection (thumb.rs).
const UNDER: f32 = 1.25;
/// [`Success`]: relative level of the first click, and the distance of the second one (s).
const FIRST: f32 = 0.60;
const SECOND: f32 = 0.095;
/// [`Shutter`]: levels of a selection and of a step, and the time between the two (s): 36.5 dB.
const SHUTTER: ([f32; 2], f32) = ([1.55, 1.70], 0.042);
/// Random variation of frequency and level.
const VARIATION: [f32; 2] = [0.03, 0.05];

/// Sounds passed from the script thread: the ring position at that time, the name and the set or bank (upper half).
static EVENTS: [[AtomicU64; 2]; 16] = [const { [const { AtomicU64::new(0) }; 2] }; 16];
static COUNT: AtomicU64 = AtomicU64::new(0);

/// Called by the script only: a script has started the sound `name` of the set or bank `of`.
pub(crate) fn played(name: u32, of: u32) {
    let n = COUNT.load(Relaxed);
    EVENTS[n as usize % EVENTS.len()].iter().zip([RING.got(), u64::from(name) | u64::from(of) << 32]).for_each(|(to, x)| to.store(x, Relaxed));
    COUNT.store(n + 1, Release);
}

/// Whether clicks from here replace this sound of the title (level.rs). The tones of the metal detector have the same piece.
pub(super) fn instead(what: What) -> bool {
    what == What::Piece(OWN[1]) && REPLACES.load(Relaxed) && !super::small::toned(what)
}

/// Whether the clicks are enabled and have an output.
pub(crate) fn wanted() -> bool {
    let shares = crate::settings::haptics_shares();
    super::plays() && super::is_new() && (shares[Kind::Menus as usize] > 0.0 || shares[Kind::Phone as usize] > 0.0 || crate::settings::haptics_things() > 0.0)
}

/// A sound whose voice has not been found yet, or is not due yet.
#[derive(Clone, Copy)]
struct Waiting {
    name: u32,
    of: u32,
    at: u64,
    /// The beginning of its voice, and the time from there to its click (frames).
    voice: Option<u64>,
    late: u64,
}

impl Waiting {
    /// Ring position of its beginning; None: not known yet.
    fn begins(&self) -> Option<u64> {
        self.voice.or(known(self.name).filter(|k| k.alone).map(|_| self.at + USUAL))
    }

    /// Ring position of the click; None: not known yet.
    fn due(&self) -> Option<u64> {
        Some(self.begins()? + self.late)
    }

    /// The click for it; None: none.
    fn click(&self) -> Option<Click> {
        match known(self.name) {
            Some(known) => known.click,
            None => self.voice.filter(|_| self.of == MENU || self.name == UNNAMED).map(|_| Step),
        }
    }
}

/// The click for a haptic piece of the title in the weapon wheel, whose sound has not begun yet: start of the piece, the click, and its
/// strength.
type Early = (u64, Click, f32);

pub(super) struct Menus {
    grains: Grains,
    tap: Option<Tap>,
    waiting: [Option<Waiting>; 8],
    read: u64,
    /// Start of the title's last haptic clicks, and of its last interface sounds, plus 1 (0: none), and the waveforms of these.
    own: [u64; 4],
    sounds: [(u64, u16); 4],
    /// Clicks that wait for their sound; and the start of the last sound for another weapon that has been rendered, plus 1 (0: none).
    early: [Option<Early>; 4],
    flipped: u64,
    /// Haptic sounds of the title: steps to one side whose level is not known yet, and the start of the last click of a
    /// menu, plus 1 (0: none).
    heard: heard::Reader,
    sideways: [Option<heard::Begun>; 4],
    /// Start of the last steps to one side that were rendered, plus 1 (0: none).
    aside: [u64; 4],
    /// Start of the last piece of a menu or the like, and of the last click ([`OWN`]), plus 1 (0: none).
    menu: u64,
    click: u64,
    /// When cash was counted last, plus 1 (0: never, or the amount has changed since).
    counted: u64,
    pub(super) breakin: BreakIn,
    /// The large map, which has the same sounds.
    pub(super) map: Map,
    swiped: Swiped,
    /// For the log: clicks made, and sounds left to the title's own click.
    made: u32,
    left: u32,
    log: log::Log,
}

impl Menus {
    pub(super) fn new(seed: u64) -> Self {
        Self {
            grains: Grains::new(seed),
            tap: None,
            waiting: [None; 8],
            read: COUNT.load(Acquire),
            own: [0; 4],
            sounds: [(0, 0); 4],
            early: [None; 4],
            flipped: 0,
            heard: heard::Reader::new(),
            sideways: [None; 4],
            aside: [0; 4],
            menu: 0,
            click: 0,
            counted: 0,
            breakin: BreakIn::new(seed ^ 0x5AFE),
            map: Map::new(seed ^ 0x3A9),
            swiped: Swiped::new(seed ^ 0x77),
            made: 0,
            left: 0,
            log: log::Log::default(),
        }
    }

    /// Called before each block, which contains the title's mix from ring position `from` on. `shares`: the configured
    /// strengths of all kinds, and of things in the hand; None: no clicks (another feel, or a cutscene).
    pub(super) fn hears(&mut self, from: u64, frames: usize, shares: Option<([f32; KINDS], f32)>) {
        self.breakin.hears(from, frames, shares.map_or(0.0, |s| s.1));
        self.swiped.turn(shares.filter(|_| crate::settings::swipe_felt()).map_or(0.0, |(s, _)| s[Kind::Menus as usize]));
        let Some((shares, things)) = shares.filter(|(s, things)| s[Kind::Menus as usize] > 0.0 || s[Kind::Phone as usize] > 0.0 || *things > 0.0) else {
            (self.tap, self.waiting, self.read) = (None, [None; 8], COUNT.load(Acquire));
            (self.heard, self.sideways, self.early) = (heard::Reader::new(), [None; 4], [None; 4]);
            REPLACES.store(false, Relaxed);
            return self.map.rests();
        };
        REPLACES.store(shares[Kind::Phone as usize] > 0.0, Relaxed);
        let paused = crate::paused();
        let count = COUNT.load(Acquire);
        for n in self.read.max(count.saturating_sub(EVENTS.len() as u64))..count {
            let [at, what] = EVENTS[n as usize % EVENTS.len()].each_ref().map(|e| e.load(Relaxed));
            if let Some(to) = self.waiting.iter_mut().find(|w| w.is_none()) {
                *to = Some(Waiting { name: what as u32, of: (what >> 32) as u32, at, voice: None, late: 0 });
            }
        }
        self.read = count;
        while let Some(voice) = self.tap.get_or_insert_with(|| Tap::new(&VOICES)).next() {
            self.map.hears(&voice, paused);
            self.turns(&voice, from, things);
            self.finds(&voice);
            self.wheels(&voice, from, shares[Kind::Phone as usize]);
        }
        self.map.turn(from, frames, shares[Kind::Menus as usize], paused, Hands::now());
        self.steps_aside(from, frames, shares[Kind::Menus as usize], shares[Kind::Phone as usize]);
        self.log.listens();
        for i in 0..self.waiting.len() {
            let Some(w) = self.waiting[i] else { continue };
            match w.due() {
                Some(due) if due < from + frames as u64 => {
                    self.waiting[i] = None;
                    self.decides(&w, w.begins().unwrap_or(due), from, &shares);
                }
                None if w.at + LATEST < from => {
                    self.waiting[i] = None;
                    self.log.tells(&w, "no interface sound");
                }
                _ => {}
            }
        }
    }

    /// Steps to one side in the title's own menus, with the strength `share`; and the title's piece for the phone and the weapon
    /// wheel, with the strength `phone`.
    fn steps_aside(&mut self, from: u64, frames: usize, share: f32, phone: f32) {
        while let Some(b) = self.heard.next() {
            if matches!(b.what, What::Piece(_)) && matches!(b.kind, Kind::Menus | Kind::Phone | Kind::Other) {
                self.menu = b.at + 1;
            }
            if b.what == What::Piece(OWN[0]) {
                self.click = b.at + 1;
            }
            if instead(b.what) {
                let (click, gain) = if b.hz > HIGH { (Step, level::row_gain(b.at)) } else { level::row_starts(b.at); (Select, 1.0) };
                self.log.phone(click == Step);
                // Stronger while a finger on the touchpad moves the selection, as it feels only the shell.
                let gain = phone * gain * if wheel() { 1.0 } else { PHONE[usize::from(click == Select)] } * if crate::thumb::touches() { UNDER } else { 1.0 };
                let sound = self.sounds.iter().find(|sound| sound.0 != 0 && (sound.0 - 1).abs_diff(b.at) <= SAME);
                match sound {
                    Some((begins, _)) if *begins == self.flipped => {}
                    Some((begins, wave)) => self.clicks((begins - 1 + late(*wave)).max(b.at), from, click, gain),
                    None if wheel() && let Some(free) = self.early.iter_mut().find(|early| early.is_none()) => *free = Some((b.at, click, gain)),
                    None => self.clicks(b.at, from, click, gain),
                }
            }
            if b.what == What::Piece(SIDEWAYS)
                && let Some(free) = self.sideways.iter_mut().find(|s| s.is_none())
            {
                *free = Some(b);
            }
        }
        for i in 0..self.early.len() {
            if let Some((at, click, gain)) = self.early[i]
                && from > at + FOLLOWS
            {
                self.early[i] = None;
                self.clicks(at, from, click, gain);
            }
        }
        for slot in &mut self.sideways {
            let Some(b) = *slot else { continue };
            let ([left, right], struck) = (b.loud(), b.struck());
            if struck.is_none_or(|at| at >= from + frames as u64) && from < b.at + LATEST {
                continue;
            }
            *slot = None;
            let with_sound = self.sounds.iter().any(|sound| sound.0 != 0 && (sound.0 - 1).abs_diff(b.at) <= SAME);
            let Some(at) = struck.filter(|_| with_sound && left.max(right) > AS_STEP) else { continue };
            let gain = share * level::row_gain(at);
            if gain > 0.0 {
                self.made += 1;
                self.aside.rotate_right(1);
                self.aside[0] = b.at + 1;
                let side = if left.min(right) > 0.5 * left.max(right) { 0.0 } else { ASIDE.copysign(right - left) };
                strikes(&mut self.grains, Step, at.saturating_sub(from) as f32 / RATE, gain, side);
            }
        }
    }

    /// One click at this ring position.
    fn clicks(&mut self, at: u64, from: u64, click: Click, gain: f32) {
        if gain > 0.0 {
            self.made += 1;
            strikes(&mut self.grains, click, at.saturating_sub(from) as f32 / RATE, gain, 0.0);
        }
    }

    /// The sounds of the weapon wheel: the click of a piece that has waited for this sound; and another weapon in the same slot, whose piece
    /// begins later. `share`: strength of the phone and the wheel.
    fn wheels(&mut self, voice: &Begun, from: u64, share: f32) {
        if voice.what != What::Bank(INTERFACE) || voice.already || voice.group.part() == Part::Pad {
            return;
        }
        for i in 0..self.early.len() {
            if let Some((at, click, gain)) = self.early[i]
                && voice.at + SAME >= at
                && voice.at <= at + FOLLOWS
            {
                self.early[i] = None;
                self.clicks(voice.at + late(voice.wave), from, click, gain);
            }
        }
        if voice.wave == FLIPS && share > 0.0 && wheel() {
            self.flipped = voice.at + 1;
            level::row_starts(voice.at);
            self.clicks(voice.at, from, Select, share);
        }
    }

    /// The radio wheel opens or closes, with the strength `share` of the things in the hand, as for any other radio.
    fn turns(&mut self, voice: &Begun, from: u64, share: f32) {
        let of = |is: u16| voice.what == What::Bank(INTERFACE) && voice.wave == is && !voice.already && voice.group.part() != Part::Pad;
        let open = OPEN.load(Relaxed);
        let Some(click) = [Select, Step].into_iter().zip(WHEEL).find_map(|(click, wave)| of(wave).then_some(click)) else { return };
        if open == 0 || voice.at > open + STAYS || !(share > 0.0) {
            return;
        }
        if click == Select {
            CLICKED.store(voice.at + 1, Relaxed);
        }
        self.made += 1;
        if super::measure::ON {
            tracing::info!("interface: the radio wheel {}", if click == Select { "opens" } else { "closes" });
        }
        strikes(&mut self.grains, click, voice.at.saturating_sub(from) as f32 / RATE, share, 0.0);
    }

    /// Assigns a voice of the title to the oldest sound that waits for one.
    fn finds(&mut self, voice: &Begun) {
        if matches!(voice.what, What::Bank(INTERFACE | MACHINE)) {
            self.sounds.rotate_right(1);
            self.sounds[0] = (voice.at + 1, voice.wave);
        }
        // Interface sounds that the title sends to the actuators as well have a click in clicks.rs.
        if voice.pad {
            self.own.rotate_right(1);
            self.own[0] = voice.at + 1;
        }
        if matches!(voice.what, What::Piece(_) | What::Bank(MACHINE)) || voice.group.part() == Part::Pad || voice.already {
            return;
        }
        let fits = |w: &&mut Waiting| w.voice.is_none() && (w.at.saturating_sub(BEFORE)..w.at + LATEST).contains(&voice.at);
        if let Some(w) = self.waiting.iter_mut().flatten().filter(fits).min_by_key(|w| w.at) {
            (w.voice, w.late) = (Some(voice.at), late(voice.wave));
        } else if voice.what == What::Bank(INTERFACE)
            && voice.wave == BROWSES
            && let Some(to) = self.waiting.iter_mut().find(|w| w.is_none())
        {
            *to = Some(Waiting { name: UNNAMED, of: 0, at: voice.at, voice: Some(voice.at), late: 0 });
        }
    }

    /// Whether a sound of [`WALLET`] or of the bank account means that cash is counted by hand, or that the amount of such cash
    /// changes.
    fn cash(&mut self, what: Does, of: u32, due: u64) -> bool {
        let since = |then: u64| if then == 0 { u64::MAX } else { (due + 1).saturating_sub(then) };
        let counts = match what {
            Does::Notes if of == WALLET => since(self.click) < PAID_OUT,
            Does::Notes => since(self.menu) < PAID_IN,
            _ => since(self.counted) < BOOKED,
        };
        self.counted = if counts && what == Does::Notes { due + 1 } else if counts { 0 } else { self.counted };
        counts
    }

    /// A sound whose voice starts at `due`; the next block starts at `from`.
    fn decides(&mut self, w: &Waiting, due: u64, from: u64, shares: &[f32; KINDS]) {
        let after = (due + w.late).saturating_sub(from) as f32 / RATE;
        let Some(click) = w.click() else { return self.log.tells(w, "no click") };
        if let Contact(what @ (Does::Notes | Does::Booked)) = click
            && !self.cash(what, w.of, due)
        {
            return self.log.tells(w, "no click");
        }
        if self.own.iter().any(|own| *own != 0 && (own - 1).abs_diff(due) <= SAME) {
            self.left += 1;
            return self.log.tells(w, "the title's own click");
        }
        // A step to one side has been rendered by `steps_aside`.
        if w.name == UNNAMED && self.aside.iter().any(|at| *at != 0 && (at - 1).abs_diff(due) <= SAME) {
            return;
        }
        if let Contact(what) = click {
            self.breakin.plays(what, due, from);
            return self.log.tells(w, "contact");
        }
        // The phone's option includes its apps.
        let share = shares[if w.of == SCANNER { Kind::Phone } else { Kind::Menus } as usize];
        let gain = if click == Step { level::row_gain(due) } else { level::row_starts(due); 1.0 };
        let gain = if known(w.name).is_some_and(|known| known.name == "ZOOM_STEP") { ZOOM * gain } else { gain };
        if !(share * gain > 0.0) {
            return;
        }
        self.made += 1;
        self.log.tells(w, match click { Step => "step", Select => "select", Back => "back", Known => "known", Shutter => "shutter", _ => "success" });
        match click {
            Success => {
                strikes(&mut self.grains, Step, after, share * FIRST, 0.0);
                strikes(&mut self.grains, Select, after + SECOND, share, 0.0);
            }
            Shutter => {
                let (levels, apart) = SHUTTER;
                strikes(&mut self.grains, Select, after, share * levels[0], 0.0);
                strikes(&mut self.grains, Step, after + apart, share * levels[1], 0.0);
            }
            _ => strikes(&mut self.grains, click, after, share * gain, 0.0),
        }
    }

    /// Adds the clicks to a block; returns their level in the near future (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.grains.add(to, 1.0 / LOUDER);
        (self.grains.soon(super::order::AHEAD) / LOUDER).max(self.breakin.add(to)).max(self.map.add(to)).max(self.swiped.add(to))
    }

    /// For the log: counts since the last call. None: nothing happened.
    pub(super) fn told(&mut self) -> Option<String> {
        let (made, left) = (std::mem::take(&mut self.made), std::mem::take(&mut self.left));
        (made + left > 0).then(|| format!("interface sounds of scripts: {made} clicks added, {left} with a click of the title"))
    }
}

/// Whether the weapon wheel is open: its button is held.
fn wheel() -> bool {
    #[cfg(test)]
    if tests::HELD.load(Relaxed) {
        return true;
    }
    Hands::now().is_some_and(|hands| hands.held & L1 != 0)
}

/// Generates a step, a selection or a way back, `after` seconds from the start of the next block.
fn strikes(grains: &mut Grains, click: Click, after: f32, gain: f32, side: f32) {
    let (hz, body, edge) = FEELS[match click { Select => 1, Back => 2, Known => 3, _ => 0 }];
    let (pitch, edge) = (grains.unlike(VARIATION[0]), edge * gain * grains.unlike(VARIATION[1]));
    grains.strike(after, (hz[0] * pitch, Crisp, edge), (hz[1] * pitch, Crisp, edge * body), BODY, side);
}

/// Diagnostic builds: one line per sound, with the voices that started at that time, to identify interface sounds that
/// are not covered yet.
mod log {
    use super::*;
    use crate::haptics::measure::ON;

    /// Maximum number of lines, and of voices per line; and the level below which a voice is not listed.
    const LINES: u32 = 120;
    const LISTED: usize = 5;
    const FAINT: f32 = 0.01;

    #[derive(Default)]
    pub(super) struct Log {
        tap: Option<Tap>,
        voices: Vec<Begun>,
        lines: u32,
        pieces: u32,
    }

    impl Log {
        pub(super) fn listens(&mut self) {
            if !ON || self.lines >= LINES {
                self.tap = None;
                return;
            }
            self.voices.extend(self.tap.get_or_insert_with(Tap::all).filter(|v| !v.already));
            let from = RING.got().saturating_sub(4 * LATEST);
            self.voices.retain(|v| v.at >= from);
        }

        /// The title's piece for a step or a selection in the phone or the weapon wheel, and the state of the controller: which input it
        /// follows.
        pub(super) fn phone(&mut self, step: bool) {
            if ON && self.pieces < LINES {
                self.pieces += 1;
                let hands = Hands::now().map(|h| format!("buttons {:x}, pulls {:?}, sticks {:?}", h.held, h.pulls, h.sticks)).unwrap_or_default();
                tracing::info!("TEST phone or wheel: a {} of the title; {hands}{}", if step { "step" } else { "selection" }, if crate::thumb::touches() { ", by a finger" } else { "" });
            }
        }

        pub(super) fn tells(&mut self, w: &Waiting, result: &str) {
            if !ON || self.lines >= LINES {
                return;
            }
            self.lines += 1;
            let mut near: Vec<_> = self.voices.iter().filter(|v| (w.at.saturating_sub(BEFORE)..w.at + LATEST).contains(&v.at) && v.loud() > FAINT).collect();
            near.sort_by(|a, b| b.loud().total_cmp(&a.loud()));
            let near: Vec<_> = near.iter().take(LISTED).map(|v| format!("{:+} ms {v}", (v.at as i64 - w.at as i64) / 48)).collect();
            let name = known(w.name).map_or_else(|| format!("{:08X}", w.name), |k| k.name.into());
            tracing::info!("interface: {name} of {:08X}: {result}; voices: {}", w.of, if near.is_empty() { "none".into() } else { near.join("; ") });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{FRAME, felt, listen};
    use super::*;

    const ID: u16 = 3400;
    /// The waveform of a step in the phone.
    const STEPS: u32 = 8512;
    /// Whether the weapon wheel is open.
    pub(super) static HELD: AtomicBool = AtomicBool::new(false);

    /// Plays script sounds and voices at given times (ms). Returns the signal of the left actuator at 100 %, and how
    /// many sounds were left to the title.
    fn plays(strength: f32, sounds: &[(u64, u32, u32)], voices: &[(u64, What, u32, bool)]) -> (Vec<f32>, u32) {
        let ([left, _], own) = in_both(strength, sounds, voices);
        (left, own)
    }

    /// The same for both hands. Voices with `true` are haptic pieces of the title: in both hands, but a step to one
    /// side only in that one (waveform 0: left, 1: right, 2: in both, at a lower level).
    fn in_both(strength: f32, sounds: &[(u64, u32, u32)], voices: &[(u64, What, u32, bool)]) -> ([Vec<f32>; 2], u32) {
        (EVENTS.as_flattened().iter()).for_each(|e| e.store(0, Relaxed));
        level::row_ends();
        let (mut menus, mut out) = (Menus::new(7), [vec![], vec![]]);
        let start = RING.got();
        let mut shares = [0.0; KINDS];
        (shares[Kind::Menus as usize], shares[Kind::Phone as usize]) = (strength, strength);
        for n in 0..600u64 {
            let ms = |ms: u64| ms * 48 / FRAME as u64 == n;
            sounds.iter().filter(|s| ms(s.0)).for_each(|s| played(s.1, s.2));
            // The game is never silent: the start of a voice is only known if the frame before it had voices, too.
            listen::heard_in_tests(ID + 99, What::Bank(1), 0, 0.0001, RING.got());
            for (i, v) in voices.iter().enumerate().filter(|(_, v)| ms(v.0)) {
                let (to, id) = (if v.3 { listen::pad_in_tests } else { listen::heard_in_tests }, ID + i as u16);
                to(id, v.1, v.2, 0.1, RING.got());
                if v.3 {
                    let hands = if v.1 == What::Piece(SIDEWAYS) { [[0.15, 0.0], [0.0, 0.15], [0.036; 2]][v.2 as usize] } else { [0.1; 2] };
                    heard::plays(id, v.1, v.2, hands, RING.got(), || (Kind::Phone, if v.2 == STEPS { 472.0 } else { 270.0 }));
                    heard::strikes(id, RING.got());
                }
            }
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            listen::frame();
            // The output runs two frames behind the mixer.
            if n >= 2 {
                let from = start + (n - 2) * FRAME as u64;
                menus.hears(from, FRAME, Some((shares, strength)));
                let mut block = [[0.0; 2]; FRAME];
                menus.add(&mut block);
                out.iter_mut().enumerate().for_each(|(hand, out)| out.extend(block.iter().map(|x| x[hand] * LOUDER)));
            }
        }
        (out, menus.left)
    }

    /// Start of each click (ms) and its level in dB above the perception threshold.
    fn clicks(of: &[f32]) -> Vec<(f32, f32)> {
        let (mut all, mut last): (Vec<usize>, usize) = (vec![], 0);
        for (i, x) in of.iter().enumerate().filter(|(_, x)| x.abs() > 0.004) {
            if all.is_empty() || i > last + 960 {
                all.push(i);
            }
            last = if x.abs() > 0.004 { i } else { last };
        }
        all.iter().map(|&i| (i as f32 / 48.0, felt::over(&of[i.saturating_sub(48)..(i + 2400).min(of.len())]))).collect()
    }

    fn hash(name: &str) -> u32 {
        number(name, None)
    }

    #[test]
    fn known_names_have_the_measured_hashes() {
        let recorded = [("UP_DOWN", 0xA360_48B4), ("ENTER", 0xB180_82D7), ("BACK", 0x3741_8674), ("TOGGLE_CHARACTER", 0x0D10_9C91), ("HEALTH_INCREMENT", 0x643F_918E), ("HEALTH_FULL_NOTIFICATION", 0xB8AC_B047), ("SCAN_START", 0xC9C5_3F37), ("SCAN_LOOP", 0x0EE9_683A), ("SCAN_STOP", 0x3C15_1817), ("ZOOM_STEP", 0xF007_C90C), ("TAKE_PICTURE", 0x5BF8_F4CF), ("SCAN_SUCCESS", 0xEE16_C308), ("SCAN_STATS", 0x4538_386B)];
        for (name, is) in recorded {
            assert_eq!(hash(name), is, "{name}");
            assert!(known(is).is_some_and(|k| k.name == name));
        }
        assert_eq!(MENU, 0xC39B_8368);
    }

    #[test]
    fn the_scanner_app_clicks_with_its_sounds() {
        let _one = super::super::tests::one();
        // The voices start 40 to 70 ms after the script events. The voice of SCAN_STATS is not found.
        let sounds = [(100, "SCAN_START"), (600, "SCAN_LOOP"), (1000, "SCAN_SUCCESS"), (1500, "SCAN_STATS"), (2000, "SCAN_STATS"), (2500, "SCAN_STOP")].map(|(ms, name)| (ms, hash(name), SCANNER));
        let voices = [(155, 277), (667, 191), (1041, 223)].map(|(ms, wave)| (ms, What::Bank(INTERFACE), wave, false));
        let (out, left) = plays(1.0, &sounds, &voices);
        let is = clicks(&out);
        println!("{is:.1?}");
        let at = [154.0, 1040.0, 1135.0, 1547.0, 2047.0, 2547.0];
        assert!(left == 0 && is.len() == at.len() && is.iter().zip(at).all(|(is, at)| (is.0 - at).abs() < 7.0), "{is:?}");
        // The start and the success are single events, the statistics are steps; the second click of a success is the
        // stronger one.
        assert!([0, 2].iter().all(|&i| (31.0..34.0).contains(&is[i].1)) && [3, 4].iter().all(|&i| (28.0..31.0).contains(&is[i].1)) && (23.0..27.0).contains(&is[1].1) && (30.0..33.0).contains(&is[5].1), "{is:?}");
        assert!(plays(0.0, &sounds, &voices).0.iter().all(|x| *x == 0.0), "strength 0");
    }

    /// The radio wheel on foot: the click of a switch as it opens and a lighter one as it closes, in time with the title's sounds;
    /// nothing if the script has not reported the wheel, or no longer.
    #[test]
    fn the_radio_wheel_clicks_as_it_opens_and_closes() {
        let _one = super::super::tests::one();
        let voices = [(300, WHEEL[0]), (840, WHEEL[1]), (1740, WHEEL[0]), (2280, WHEEL[1])].map(|(ms, wave)| (ms, What::Bank(INTERFACE), wave.into(), false));
        let runs = |open: Option<u64>| {
            CLICKED.store(0, Relaxed);
            OPEN.store(open.map_or(0, |ms| RING.got() + 1 + 48 * ms), Relaxed);
            clicks(&plays(1.0, &[], &voices).0)
        };
        let is = runs(Some(3000));
        println!("{is:.1?}");
        assert!(is.len() == 4 && is.iter().zip([300.0, 840.0, 1740.0, 2280.0]).all(|(is, at)| (is.0 - at).abs() < 7.0), "{is:?}");
        assert!([0, 2].iter().all(|&i| (31.0..34.0).contains(&is[i].1) && (28.0..31.0).contains(&is[i + 1].1)), "{is:?}");
        assert!((0.9..1.6).contains(&wheel_clicked()), "{}", wheel_clicked());
        // Reported until 0.7 s: the second sound still belongs to it, the later ones do not.
        assert!(runs(None).is_empty() && wheel_clicked() == f32::MAX && runs(Some(700)).len() == 2);
        OPEN.store(0, Relaxed);
        CLICKED.store(0, Relaxed);
    }

    #[test]
    fn a_fast_row_gets_weaker_and_recovers() {
        let _one = super::super::tests::one();
        // Up to seven steps per second.
        let sounds = [100, 300, 480, 690, 860, 2000].map(|ms| (ms, hash("TOGGLE_CHARACTER"), MENU));
        let is = clicks(&plays(1.0, &sounds, &[]).0);
        println!("{is:.1?}");
        assert!(is.len() == 6 && is[0].1 > 25.0 && is[1].1 < is[0].1 - 1.0 && is[2..5].iter().all(|c| (21.0..is[0].1 - 2.0).contains(&c.1)) && is[5].1 > 25.0, "{is:?}");
    }

    #[test]
    fn the_titles_own_clicks_and_other_sounds_are_left_alone() {
        let _one = super::super::tests::one();
        let own = |piece: u32| What::Piece(piece);
        // A menu with haptics of the title: step, select, back.
        let sounds = [(100, "UP_DOWN"), (500, "ENTER"), (900, "BACK")].map(|(ms, name)| (ms, hash(name), MENU));
        let voices = [(146, What::Bank(INTERFACE), 180, false), (146, own(OWN[0]), 0, true), (536, What::Bank(INTERFACE), 478, false), (536, own(OWN[0]), 0, true), (950, What::Bank(INTERFACE), 9, false), (955, own(OWN[1]), 0, true)];
        let (out, left) = plays(1.0, &sounds, &voices);
        // The piece of the last one is replaced by a click at the same time.
        assert!(left == 3 && clicks(&out).len() == 1 && (clicks(&out)[0].0 - 955.0).abs() < 8.0, "{left} {:?}", clicks(&out));
        // The same menu without them, and an unknown sound of the menu set.
        let sounds = [(100, hash("UP_DOWN"), MENU), (500, hash("ENTER"), MENU), (900, hash("BACK"), MENU), (1300, 0x1234_5678, MENU)];
        let voices = [(146, 180), (536, 478), (950, 9), (1350, 77)].map(|(ms, wave)| (ms, What::Bank(INTERFACE), wave, false));
        let is = clicks(&plays(1.0, &sounds, &voices).0);
        println!("step, select, back, unknown: {is:.1?}");
        assert!(is.len() == 4 && is[0].1 > 26.0 && is[2].1 > is[0].1 + 0.5 && is[1].1 > is[2].1 + 1.0 && is[3].1 > 26.0, "{is:?}");
        // Interface voices of other sets: a message on the screen, an exercise in the gym, the metal detector.
        let sounds = [(100, 0x61C5_E079, 0x7B00_2D09), (1100, 0xC6B9_80D9, 0x7B00_2D09), (1600, 0xED8C_B141, 0xC5F3_5965), (2100, 0xA2D6_2A1D, 0xA967_8DB9)];
        let voices = [(150, 11), (1150, 12), (1650, 13), (2150, 14)].map(|(ms, wave)| (ms, What::Bank(INTERFACE), wave, false));
        assert!(plays(1.0, &sounds, &voices).0.iter().all(|x| *x == 0.0));
        // Sounds of the world, a continuous sound, health; an interface sound that no script played.
        let sounds = [(100, 0xB3B4_C6B9, 0x8393_E544), (500, hash("SCAN_LOOP"), SCANNER), (900, hash("HEALTH_INCREMENT"), MENU)];
        let voices = [(150, What::Bank(1234), 5, false), (560, What::Bank(INTERFACE), 191, false), (950, What::Bank(INTERFACE), 63, false), (1500, What::Bank(INTERFACE), 279, false)];
        assert!(plays(1.0, &sounds, &voices).0.iter().all(|x| *x == 0.0));
    }

    /// Steps and a selection in the phone, whose haptic pieces are tones that are hardly felt; and its camera.
    #[test]
    fn the_phone_clicks() {
        let _one = super::super::tests::one();
        let piece = |ms: u64, wave: u32| [(ms, What::Piece(OWN[1]), wave, true), (ms, What::Bank(INTERFACE), 304, false)];
        let (out, _) = plays(1.0, &[], &[piece(100, STEPS), piece(700, STEPS), piece(1300, 5051)].concat());
        let is = clicks(&out);
        println!("{is:.1?}");
        assert!(is.len() == 3 && is.iter().zip([100.0, 700.0, 1300.0]).all(|(c, at)| (c.0 - at).abs() < 8.0), "{is:?}");
        assert!(is[..2].iter().all(|c| (30.5..33.0).contains(&c.1)) && (33.0..35.5).contains(&is[2].1), "{is:?}");
        assert!(instead(What::Piece(OWN[1])) && !instead(What::Piece(OWN[0])));
        assert!(plays(0.0, &[], &piece(100, STEPS)).0.iter().all(|x| *x == 0.0) && !instead(What::Piece(OWN[1])));
        let sounds = [(100, "ZOOM_STEP"), (400, "ZOOM_STEP"), (1200, "TAKE_PICTURE")].map(|(ms, name)| (ms, hash(name), SCANNER));
        let is = clicks(&plays(1.0, &sounds, &[]).0);
        println!("{is:.1?}");
        assert!(is.len() == 4 && is[..2].iter().all(|c| (29.5..33.0).contains(&c.1)) && (35.0..38.0).contains(&is[2].1) && (35.0..50.0).contains(&(is[3].0 - is[2].0)), "{is:?}");
    }

    /// The weapon wheel: one click for each piece, when its sound clicks.
    #[test]
    fn the_weapon_wheel_clicks_as_it_is_heard() {
        let _one = super::super::tests::one();
        let is = |wheel: bool, voices: &[(u64, What, u32, bool)]| {
            HELD.store(wheel, Relaxed);
            let is = clicks(&plays(1.0, &[], voices).0);
            HELD.store(false, Relaxed);
            println!("{is:.1?}");
            is
        };
        let sound = |ms: u64, wave: u32| (ms, What::Bank(INTERFACE), wave, false);
        let piece = |ms: u64, wave: u32| (ms, What::Piece(OWN[1]), wave, true);
        // A step, whose piece comes 11 or 16 ms before the sound; another page; another weapon, whose piece comes 16 ms after it.
        let voices = [piece(100, STEPS), sound(111, 438), piece(684, STEPS), sound(700, 438), sound(1300, 96), piece(1300, STEPS), sound(1900, 144), piece(1916, 5051), piece(2500, STEPS)];
        let all = is(true, &voices);
        assert!(all.len() == 5 && all.iter().zip([145.0, 734.0, 1318.0, 1900.0, 2525.0]).all(|(c, at)| (c.0 - at).abs() < 7.0), "{all:?}");
        assert!([0, 1, 2].iter().all(|&i| (27.0..31.0).contains(&all[i].1)) && (31.0..34.0).contains(&all[3].1), "{all:?}");
        // If the button is not known to be held: a sound that begins after its piece is not waited for.
        let all = is(false, &voices);
        assert!(all.len() == 5 && all.iter().zip([100.0, 684.0, 1318.0, 1916.0, 2500.0]).all(|(c, at)| (c.0 - at).abs() < 7.0), "{all:?}");
        // Lists of scripts: 25 and 30 ms after the beginning of the sound.
        let sounds = [(100, hash("UP_DOWN"), MENU), (700, hash("ENTER"), MENU)];
        let all = clicks(&plays(1.0, &sounds, &[sound(150, 56), sound(750, 360)]).0);
        assert!(all.len() == 2 && all.iter().zip([175.0, 780.0]).all(|(c, at)| (c.0 - at).abs() < 7.0), "{all:?}");
        // The title's own click with the same sound replaces them.
        assert!(clicks(&plays(1.0, &sounds, &[sound(150, 56), (150, What::Piece(OWN[0]), 0, true), sound(750, 360), (750, What::Piece(OWN[0]), 0, true)]).0).is_empty());
    }

    #[test]
    fn a_step_to_one_side_is_in_both_hands_and_stronger_there() {
        let _one = super::super::tests::one();
        let aside = |ms: u64, side: u32| [(ms, What::Piece(SIDEWAYS), side, true), (ms, What::Bank(INTERFACE), 180, false)];
        let ([left, right], _) = in_both(1.0, &[], &[aside(100, 1), aside(700, 0), aside(1300, 1), aside(1450, 1), aside(1600, 1)].concat());
        let is = [clicks(&left), clicks(&right)];
        println!("left {:.1?}, right {:.1?}", is[0], is[1]);
        assert!(is.iter().all(|hand| hand.len() == 5 && hand.iter().zip([96.0, 698.0, 1296.0, 1450.0, 1600.0]).all(|(c, at)| (c.0 - at).abs() < 7.0)), "{is:?}");
        let apart = |i: usize| is[1][i].1 - is[0][i].1;
        assert!((4.5..7.5).contains(&apart(0)) && (-7.5..-4.5).contains(&apart(1)) && is[1][0].1 > 26.0 && is[0][1].1 > 26.0, "{is:?}");
        // A row is attenuated like that of a list.
        assert!(is[1][4].1 < is[1][2].1 - 2.0 && is[1][4].1 > 21.0, "{is:?}");
        // Lists of the title itself: the interface sound alone. With a click of the title, no other one is added.
        let alone = |ms: u64| (ms, What::Bank(INTERFACE), 180, false);
        let (out, _) = plays(1.0, &[], &[alone(100), alone(700)]);
        assert!(clicks(&out).len() == 2 && clicks(&out)[0].1 > 26.0, "{:?}", clicks(&out));
        assert!(plays(1.0, &[], &[alone(100), (100, What::Piece(OWN[0]), 0, true)]).0.iter().all(|x| *x == 0.0));
        // The same at a cash machine, whose sounds are in another bank.
        let machine = |ms: u64| [(ms, What::Piece(SIDEWAYS), 2, true), (ms, What::Bank(MACHINE), 7, false), (ms, What::Bank(MACHINE), 6, false)];
        let ([left, right], _) = in_both(1.0, &[], &[machine(100), machine(700)].concat());
        assert!(left == right && clicks(&left).len() == 2 && clicks(&left)[0].1 > 26.0, "{:?}", clicks(&left));
        assert!(plays(1.0, &[], &machine(100)[1..]).0.iter().all(|x| *x == 0.0));
        // The piece in both hands is a step without a side.
        let ([left, right], _) = in_both(1.0, &[], &aside(100, 2));
        assert!(left == right && clicks(&left).len() == 1 && clicks(&left)[0].1 > 26.0);
        let silent = |strength: f32, voices: &[_]| in_both(strength, &[], voices).0.iter().flatten().all(|x| *x == 0.0);
        assert!(silent(0.0, &aside(100, 1)) && silent(1.0, &aside(100, 1)[..1]), "strength 0, and without an interface sound");
    }

    #[test]
    fn cash_is_counted_when_it_changes_hands() {
        let _one = super::super::tests::one();
        const BANK: u32 = 0x7B00_2D09;
        assert_eq!((WALLET, number("BANK_CASH_SOUNDS", None)), (0x5043_C51E, BANK));
        assert_eq!((hash("AMOUNT_INCREASE_NOTIFICATION"), hash("AMOUNT_INCREASE")), (0x61C5_E079, 0xC6B9_80D9));
        let rises = |ms: u64, of: u32| [(ms, hash("AMOUNT_INCREASE_NOTIFICATION"), of), (ms + 1000, hash("AMOUNT_INCREASE"), of)];
        let voices = [(145, 11), (1148, 12)].map(|(ms, wave)| (ms, What::Bank(INTERFACE), wave, false));
        let counts = |sounds: &[(u64, u32, u32)], voices: &[(u64, What, u32, bool)]| clicks(&plays(1.0, sounds, voices).0);
        // Withdrawn: four notes, then the amount, a click in two parts.
        let selection = (20, What::Piece(OWN[0]), 0, true);
        let is = counts(&rises(100, WALLET), &[&voices[..], &[selection]].concat());
        println!("withdrawn: {is:.1?}");
        assert!(is.len() == 6 && is[3].0 - is[0].0 < 230.0 && is[..4].iter().all(|c| (20.0..29.0).contains(&c.1)) && (1130.0..1160.0).contains(&is[4].0) && is[4].1 > 28.0, "{is:?}");
        // Picked up, or taken out of a register.
        assert!(counts(&rises(100, WALLET), &voices).is_empty());
        // Paid in: only the amount at the bank rises, after a selection. A transfer to the account has none.
        assert_eq!(counts(&rises(100, BANK), &[&voices[..], &[selection]].concat()).len(), 6);
        assert!(counts(&rises(100, BANK), &voices).is_empty());
        // The amount without notes before it.
        assert!(counts(&rises(100, WALLET)[1..], &voices[1..]).is_empty());
    }

    #[test]
    fn names_of_a_keypad_and_of_a_lock_are_contacts() {
        let _one = super::super::tests::one();
        let sounds = [(100, "PIN_BUTTON"), (600, "TUMBLER_TURN"), (1100, "TUMBLER_PIN_FALL"), (1600, "TUMBLER_PIN_FALL_FINAL"), (2100, "TUMBLER_RESET")].map(|(ms, name)| (ms, hash(name), 0x1234_5678));
        let ([_, right], _) = in_both(1.0, &sounds, &[]);
        let is: Vec<_> = clicks(&right).into_iter().map(|c| ((c.0 / 100.0).round() as u32, c.1)).collect();
        println!("{is:.1?}");
        let at: Vec<u32> = is.iter().map(|c| c.0).collect();
        assert!([1, 6, 11, 16, 21].iter().all(|t| at.contains(t)), "{is:?}");
    }
}
