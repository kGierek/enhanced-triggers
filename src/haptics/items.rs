//! Objects that the player handles on foot: a bag of chips, a bottle or a can that is opened, an apple, pills, the nozzle of a petrol pump, the
//! switch of a radio or of a light, the button of a shutter, the drawer of a cash register. The title gives the pad at most a faint copy
//! of their sounds (4 to 22 dB above the perception threshold), and none of a switch or a button.
//!
//! These sounds are in banks of their own ([`uses`]). ahead.rs analyses them up to 100 ms before they are heard. Of food and drinks only
//! the moment is felt in which they are opened, and the bites into an apple (opening.rs); the title's own copies of the other sounds are
//! not played either (level.rs). In the sounds of the nozzle, things.rs finds the impacts, and one contact per impact is generated here, with the pitch of
//! the sound and in time with it. A sound counts if the title also gives it to the pad, which it does only for the player.
//!
//! Pills have light taps in the rhythm of their rattle, until they are in the mouth. Swallowing them and putting the bottle
//! away have none.
//!
//! src/items.rs reports when an item is opened, and src/switches.rs what was switched.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use super::grain::{Grains, Shape::{Crisp, Round}};
use super::fuel::{self, PUMP};
use super::heard::{self, What};
use super::kinds::Kind;
use super::kitchen::Kitchen;
use super::listen::{Begun, Part, Tap};
use super::rain::{RATE, mix};
use super::scenes::{self, FELT_AT, LOWER, sharp};
use super::opening::{Item, Opening};
use super::pried::Pried;
use super::tattoo::Tattoo;
use super::push::{Push, Pushes};
use super::things::{PROPS, Sort, Thing, Things};
use super::vial::Vial;
use super::{LOUDER, RING, ahead, measure};

/// How the sounds of a bank are used.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Use {
    /// Food, drinks and other props: nothing.
    Consumed,
    /// The same, and it can be opened ([`Opening`]).
    Opened(Item),
    /// Each distinct contact.
    Handled,
    /// The drawer of a cash register ([`Till`]).
    Drawn,
    /// Taps in the rhythm of the sound ([`Rattle`]).
    Pills,
    /// Two clicks, for the press and the release, if the player uses an object at that time.
    Pressed,
}
use Use::*;

/// The banks: a bag of chips, an apple, bottles and pills, which are among the props ([`PROPS`], with 1428, 1449 and 1450 for food); a can;
/// and the button on the wall that opens a shutter.
const BAG: u32 = 1434;
const APPLE: u32 = 1431;
const BOTTLES: [u32; 2] = [1445, 1447];
const PILLS: u32 = 1455;
const CAN: u32 = 547;
const BUTTON: u32 = 1615;

/// A cash register, one of the props. Its sounds have a course of their own ([`Till`]).
const REGISTER: u32 = 1425;

/// None: the sound is not one of these.
fn uses(what: What) -> Option<Use> {
    let What::Bank(bank) = what else { return None };
    match bank {
        PILLS => Some(Pills),
        PUMP => Some(Handled),
        BUTTON => Some(Pressed),
        REGISTER => Some(Drawn),
        CAN => Some(Opened(Item::Can)),
        BAG => Some(Opened(Item::Bag)),
        APPLE => Some(Opened(Item::Apple)),
        _ if BOTTLES.contains(&bank) => Some(Opened(Item::Bottle)),
        _ if PROPS.contains(&bank) => Some(Consumed),
        _ => None,
    }
}

/// For ahead.rs: the sounds that are analysed.
pub(super) fn sort(what: What) -> Option<Sort> {
    uses(what).map(|_| Sort::Thing)
}

/// For things.rs: the sounds in which impacts are looked for.
fn has_impacts(what: What) -> Option<Sort> {
    uses(what).filter(|is| matches!(is, Handled | Drawn | Pressed)).map(|_| Sort::Thing)
}

/// Whether the sounds are analysed now: on foot, not in a cutscene, with the option on.
static LISTENS: AtomicBool = AtomicBool::new(false);

pub(crate) fn listens() -> bool {
    LISTENS.load(Relaxed)
}

/// Whether contacts from here replace the title's own copy of that sound on the pad (level.rs).
pub(super) fn instead(what: What) -> bool {
    listens() && uses(what).is_some()
}

// ---- From the script -------------------------------------------------------

/// The state of the interaction with an item, by the hash of its name (0: none), and the number of interactions so far.
static STATE: AtomicU32 = AtomicU32::new(0);
static RUN: AtomicU32 = AtomicU32::new(0);

pub(crate) fn state(hash: u32) {
    if STATE.swap(hash, Relaxed) == 0 && hash != 0 {
        RUN.fetch_add(1, Relaxed);
        super::opening::begins();
    }
}

/// Whether the player has an item in the hand or consumes it.
pub(super) fn holds() -> bool {
    STATE.load(Relaxed) != 0
}

/// What the player does with a cash register, by the hashes of the title's names for these states of an interaction.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Till {
    /// A blow with the fist opens it (melee.rs). The drawer comes out and hits its end stop.
    Opens,
    /// The notes are taken out: light sounds of paper and of the clips, which have no effect.
    Emptied,
    /// The drawer is pushed in, and its lock engages.
    Shuts,
}
/// The title uses different names for the same states, depending on who opens the register and from where.
const TILLS: [(u32, Till); 7] = [
    (0xF6CE_8BDA, Till::Opens),
    (0x746D_CC65, Till::Opens),
    (0xA356_EB0C, Till::Emptied),
    (0x3D28_8FC6, Till::Emptied),
    (0x618A_FCF5, Till::Emptied),
    (0x91FB_4BA9, Till::Shuts),
    (0xF71F_8EC8, Till::Shuts),
];

/// The current state of an interaction with an object: the hash of its name (0: none), when it began (frames of the ring), and the
/// model of the object (0: not known).
static USE: (AtomicU32, AtomicU64, AtomicU64) = (AtomicU32::new(0), AtomicU64::new(0), AtomicU64::new(0));

/// Called by src/switches.rs when the state of an interaction with an object has changed.
pub(crate) fn uses_as(hash: u32, model: u64) {
    USE.1.store(RING.got(), Relaxed);
    USE.2.store(model, Relaxed);
    USE.0.store(hash, Relaxed);
}

/// The current one, and when it began. An old one no longer counts, as the script may have stopped.
fn till() -> Option<(Till, u64)> {
    let (is, began) = (USE.0.load(Relaxed), USE.1.load(Relaxed));
    let (_, till) = TILLS.iter().find(|t| t.0 == is)?;
    Some((*till, began)).filter(|_| RING.got().saturating_sub(began) < TILL_LASTS)
}

/// Whether the title runs an interaction of the player with an object (src/switches.rs).
static USED: AtomicBool = AtomicBool::new(false);

pub(crate) fn used(is: bool) {
    USED.store(is, Relaxed);
}

pub(crate) fn in_use() -> bool {
    USED.load(Relaxed)
}

/// What was switched.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Switched {
    On,
    Off,
    /// A radio that is on: another station.
    Tuned,
}
const SWITCHED: [Switched; 3] = [Switched::On, Switched::Off, Switched::Tuned];

/// The hand that switches. `Dash`: both, the right one a little stronger, as it reaches for the dashboard of a vehicle.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Hand {
    Left,
    Right,
    Dash,
}
/// In this order: the side of the contact ([`super::grain::hands`]).
const HANDS: [f32; 3] = [-SIDE, SIDE, 0.22];

/// The next switch to be generated: its index in [`SWITCHED`] plus 1, and the hand from bit 8 on.
static SWITCH: AtomicU32 = AtomicU32::new(0);

pub(crate) fn switched(what: Switched, hand: Hand) {
    SWITCH.store(what as u32 + 1 | (hand as u32) << 8, Relaxed);
}

// ---- The drawer of a cash register ------------------------------------------

/// The longest time of one state (frames of the ring).
const TILL_LASTS: u64 = 480_000;
/// Lowest level of the blow in the title's sound. If the state is not known, a blow is the first sound of an interaction, within
/// `AT_ONCE` frames, with at least the level `BLOW`.
const STRUCK: f32 = 0.30;
const BLOW: f32 = 0.42;
const AT_ONCE: u64 = 4800;
/// Time from the blow until the drawer moves (s). The first sound after `PUSHED` in [`Till::Shuts`] is the drawer that starts to
/// move. `TRAVELS`: time from either start until its end, 0.12 to 0.14 s in the title's sounds.
const MOVES: f32 = 0.37;
const PUSHED: f32 = 0.40;
const TRAVELS: f32 = 0.13;
/// The rollers of the drawer, three ticks: their interval (s), frequency (Hz) and level (22 to 25 dB), both at the beginning and at
/// the end.
const ROLLS: (f32, [f32; 2], [f32; 2]) = (0.042, [170.0, 206.0], [0.15, 0.21]);
/// The end stop and the lock: level of the push (backwards; forwards), and frequency (Hz), level and delay (s) of two clicks.
type End = (f32, [(f32, f32, f32); 2]);
const COMES_OUT: End = (0.56, [(176.0, 0.40, 0.0), (138.0, 0.22, 0.010)]);
const GOES_IN: End = (-0.60, [(186.0, 0.42, 0.0), (228.0, 0.40, 0.017)]);

/// The drawer that moves: the times (frames of the ring) at which it began and at which it meets its end, whether that end has
/// already been scheduled, and how many ticks there have been.
#[derive(Clone, Copy)]
struct Drawer {
    till: Till,
    since: u64,
    ends: u64,
    ended: bool,
    ticks: u32,
}

// ---- Contacts ---------------------------------------------------------------

// Times in frames of the ring.
/// Without a state of the interaction: after a pause of this length, the next sound belongs to another one.
const PAUSE: u64 = 192_000;
/// An object makes several sounds as it is handled. After a contact there is no other one for `RESTS` unless it is
/// `LOUDER_BY` times as loud; and none below this part of the loudest one so far.
const RESTS: u64 = 14_400;
const LOUDER_BY: f32 = 1.5;
const PART: f32 = 0.5;

/// Minimum loudness of an impact in the sound, as mixed (peak): in general, and if it comes later in the sound than a second.
const FOUND: [f32; 2] = [0.016, 0.045];
/// Minimum loudness of a contact, and of one that the pad does not get.
const LEAST: f32 = 0.022;
const LEAST_AFTER: f32 = 0.050;
/// Level of a contact at 100% for a loudness of 0.1; the exponent by which it grows with the loudness, and the range of
/// loudness in which it does. A single event is noticed from about 34 dB above the perception threshold on, if it is in
/// both hands and lasts for at least 25 ms: the player presses a button at the same time.
const LEVEL: (f32, f32, [f32; 2]) = (0.50, 0.14, [0.02, 0.6]);
/// Factor for the level of the highest contacts, as the hand is less sensitive to them. Level of the low-frequency pulse
/// behind a contact as a share of it, for the lowest and for the highest one.
const HIGHER: f32 = 1.55;
const BELOW: [f32; 2] = [0.32, 0.42];
/// Second part of each contact, as an object settles: delay (s), pitch and level as shares of the first one.
const SECOND: (f32, f32, f32) = (0.036, 0.80, 0.55);
/// Maximum side of a contact: the other hand gets at least 0.6 of the level (-4.4 dB).
const SIDE: f32 = 0.5;
/// Random variation of pitch and level, and of the time between two parts.
const UNLIKE: f32 = 0.05;
const UNEVEN: f32 = 0.15;

/// One contact of a switch: frequency of the click and of the low-frequency pulse behind it (Hz), level of the click, and
/// level of the pulse as a share of it.
type Contact = ([f32; 2], f32, f32);
/// A switch, by [`SWITCHED`]: press and release, and the time between them (s). 35.5, 34.5 and 33 dB, mostly in the hand
/// that presses it.
const SWITCHES: [([Contact; 2], f32); 3] = [
    ([([196.0, 104.0], 0.580, 0.50), ([148.0, 84.0], 0.45, 0.55)], 0.040),
    ([([158.0, 88.0], 0.450, 0.50), ([204.0, 126.0], 0.36, 0.45)], 0.036),
    ([([218.0, 138.0], 0.490, 0.40), ([176.0, 112.0], 0.34, 0.40)], 0.028),
];
/// The radio of a vehicle can have a click of the title, as its menu is used. A click of ours waits for this long (60 ms, in frames)
/// and is omitted if one of the title's has begun up to this long before it or in the meantime, with at least this level.
const TITLES: u64 = 2880;
const CLICKS: f32 = 0.02;
/// Models of the panels of an alarm system. The player opens one and switches the alarm off, which takes 2.5 s; its keys can have the
/// sounds of [`BUTTON`]. One click in both hands is the end: this long after the begin, or as the interaction is over if that comes
/// first, but not if it was shorter than `PANEL.0` (frames).
const PANELS: [u64; 1] = [0x032B_C48A_0B94_7B13];
const PANEL: (u64, u64) = (57_600, 112_800);
const DISARMED: Contact = ([188.0, 116.0], 0.50, 0.44);
/// Delay of the low-frequency pulse after a click (s).
const PULSE_AFTER: f32 = 0.0035;
/// Time from the press of a button until its release (frames): they are the two sounds of [`BUTTON`], usually 90 ms apart.
const RELEASED: std::ops::Range<u64> = 1440..19_200;

/// An interaction, by the sounds that the pad gets.
#[derive(Clone, Copy)]
struct Session {
    /// Its number ([`RUN`]).
    run: u32,
    /// Begin of the first sound, and the latest time at which there was one (frames of the ring).
    since: u64,
    latest: u64,
    /// Loudness of the loudest contact.
    loudest: f32,
}

// ---- Pills ------------------------------------------------------------------

/// Length of the rattle from the first sound on: 0.69 s. The player has the pills in the mouth after 0.45 to 0.6 s, and the
/// sounds of swallowing and of the bottle that is put away begin after 0.72 to 0.83 s. The rattle is divided into slots of
/// 2.7 ms.
const RATTLES: u64 = 33_280;
const SLOT: u64 = 128;
const SLOTS: usize = (RATTLES / SLOT) as usize;
/// After a pause of this length, the next sound belongs to other pills.
const OTHERS: u64 = 31_200;
/// A tap is generated at each peak of the rattle: a slot louder than those up to `PEAK` slots away, `OVER` times as loud
/// as the quietest one of the `VALLEY` slots before it, and at least `APART` slots after the previous tap (37 ms).
const PEAK: usize = 4;
const VALLEY: usize = 8;
const OVER: f32 = 1.6;
const APART: usize = 14;
/// Minimum loudness of a peak, and its minimum as a share of the loudest one so far, which counts as no louder than
/// `CAP`: the cap of the bottle is up to six times as loud as the pills.
const FAINT: [f32; 2] = [0.014, 0.30];
const CAP: f32 = 0.25;
/// Maximum number of taps at the beginning, the time after which another one is allowed (107 ms), and the maximum of all:
/// a continuous rattle becomes evenly spaced taps.
const FREE: u64 = 2;
const ONE_MORE: u64 = 5120;
const TAPS: u64 = 6;
/// Delay of all taps relative to the sound (30 ms). A sound is not known before it begins, and its first peak cannot be
/// earlier than this at the actuators; without the delay, the later ones would be, and the rhythm would be distorted.
const LATER: u64 = 1440;
/// Level (30.5 dB) and frequency (Hz) of the first tap; and the level of the others as a share of it, for a faint and for a
/// loud peak (-5 to -2 dB).
const TAP: (f32, f32) = (0.385, 230.0);
const LESS: [f32; 2] = [0.56, 0.79];

/// The rattle of pills while the player takes them.
struct Rattle {
    /// Begin of the first and of the latest sound (frames of the ring). 0: none yet.
    since: u64,
    latest: u64,
    /// Whether the pad gets one of the sounds, so that they are the player's.
    players: bool,
    /// Loudness in each slot, and the index of the next slot to be examined.
    levels: [f32; SLOTS],
    next: usize,
    /// Number of taps, slot of the last one, and loudness of the loudest one.
    taps: u64,
    last: usize,
    loudest: f32,
}

impl Rattle {
    const NEW: Self = Self { since: 0, latest: 0, players: false, levels: [0.0; SLOTS], next: 0, taps: 0, last: 0, loudest: 0.0 };

    /// Some looks at one of the sounds, which is played with this gain.
    fn takes(&mut self, told: &ahead::Told, gain: f32) {
        let began = if told.began == 0 { told.at } else { told.began }.max(1);
        if self.since == 0 || began > self.latest + OTHERS {
            *self = Self { since: began, ..Self::NEW };
        }
        self.latest = self.latest.max(began);
        self.players |= ahead::is_players(told.id, told.run);
        for (i, look) in told.looks[..told.n.min(told.looks.len())].iter().enumerate() {
            let after = (told.at + (i as f32 * told.step) as u64).checked_sub(self.since);
            if let Some(level) = after.and_then(|after| self.levels.get_mut((after / SLOT) as usize)) {
                *level = level.max(gain * look.top);
            }
        }
    }

    /// The next tap that is due before `until`: its time (frames of the ring), and its level as a share of the first
    /// one's.
    fn next(&mut self, until: u64) -> Option<(u64, f32)> {
        while self.since != 0 && self.next < SLOTS {
            let (i, at) = (self.next, self.since + self.next as u64 * SLOT + LATER);
            if at >= until {
                break;
            }
            self.next += 1;
            let (loud, levels) = (self.levels[i], &self.levels);
            let top = |from: usize, to: usize| levels[from..to.min(SLOTS)].iter().fold(0.0f32, |top, x| top.max(*x));
            let low = levels[i.saturating_sub(VALLEY)..i].iter().fold(f32::MAX, |low, x| low.min(*x));
            let is_peak = loud > top(i.saturating_sub(PEAK), i) && loud >= top(i + 1, i + 1 + PEAK) && LOUDER_BY * loud >= top(i + 1, i + APART);
            let is_new = (i < VALLEY || loud >= OVER * low) && (self.taps == 0 || i >= self.last + APART);
            let allowed = TAPS.min(FREE + i as u64 * SLOT / ONE_MORE);
            if self.players && is_peak && is_new && loud >= FAINT[0].max(FAINT[1] * self.loudest.min(CAP)) && self.taps < allowed {
                let share = if self.taps == 0 { 1.0 } else { mix(LESS, (loud / self.loudest).min(1.0)) };
                (self.taps, self.last, self.loudest) = (self.taps + 1, i, self.loudest.max(loud));
                return Some((at, share));
            }
        }
        None
    }

    /// For the log: the loudness every 10.7 ms, in hundredths.
    fn course(&self) -> String {
        self.levels.chunks(4).map(|slots| format!("{:.0}", 100.0 * slots.iter().fold(0.0f32, |top, x| top.max(*x)))).collect::<Vec<_>>().join(" ")
    }
}

// ---- What is generated ------------------------------------------------------

/// Statistics: contacts of an object in the hand, items that were opened, taps of pills, switches; and the omitted
/// contacts: too faint, belonging to another one, of another ped.
#[derive(Default)]
struct Counts {
    made: [u32; 4],
    left: [u32; 3],
}
const MADE: [&str; 4] = ["contacts of things in the hand", "opened", "taps of pills", "switches"];
const NOT_MADE: [&str; 3] = ["too faint", "part of another one", "not the player's"];

/// Generates the haptics. Used on the sound thread.
pub(super) struct Items {
    things: Things,
    /// All analysed sounds, for the session and the rattle.
    sounds: ahead::Reader,
    grains: Grains,
    session: Option<Session>,
    rattle: Rattle,
    /// An item that is opened; and for the present block: the time at which its next frame is heard (frames of the ring), and the
    /// strength.
    opening: Opening,
    due: (u64, f32),
    /// The drawer of a cash register, and its pushes; and when the state began in which it last moved.
    pushes: Pushes,
    drawer: Option<Drawer>,
    till: u64,
    /// Time and loudness of the last contact.
    last: (u64, f32),
    /// When the player began to use a panel (frames of the ring), and whether its click has been given.
    panel: Option<(u64, bool)>,
    /// When a button was last pressed (0: never), and whether it has been released.
    pressed: (u64, bool),
    /// A switch that waits: what, its side, when it was reported, and for how long it waits (frames). The title's haptic sounds,
    /// and the last one of a menu.
    waits: Option<(Switched, f32, u64, u64)>,
    clicks: heard::Reader,
    click: Option<heard::Begun>,
    counts: Counts,
    log: Log,
    /// The contacts while cocaine is taken, those of a tattoo machine, those of a tool at a lock, and those of a kitchen. Each has its own timing.
    pub(super) vial: Vial,
    pub(super) pried: Pried,
    pub(super) tattoo: Tattoo,
    pub(super) kitchen: Kitchen,
}

impl Items {
    pub(super) fn new(seed: u64) -> Self {
        LISTENS.store(false, Relaxed);
        Self { things: Things::of(has_impacts, FOUND), sounds: ahead::Reader::new(), grains: Grains::new(seed), session: None, rattle: Rattle::NEW, opening: Opening::new(seed ^ 0x9E37_79B9), due: (0, 0.0), pushes: Pushes::new(), drawer: None, till: 0, last: (0, 0.0), panel: None, pressed: (0, false), waits: None, clicks: heard::Reader::new(), click: None, counts: Counts::default(), log: Log::new(), vial: Vial::new(seed.rotate_left(17)), pried: Pried::new(seed.rotate_left(41)), tattoo: Tattoo::new(seed.rotate_left(31)), kitchen: Kitchen::new(seed.rotate_left(23)) }
    }

    /// Called before each block, whose first sample is frame `from` of the title's mixer and which has `frames` frames.
    /// `strong`: the configured strength; 0 if the option is off, in a cutscene and in a vehicle.
    pub(super) fn hears(&mut self, from: u64, frames: usize, strong: f32) {
        let on = strong > 0.0;
        self.due = (from + scenes::sooner(), strong);
        if LISTENS.swap(on, Relaxed) != on || !on {
            if on || self.session.is_some() || self.rattle.since != 0 {
                self.things.forget();
                (self.sounds, self.session, self.rattle, self.drawer, self.panel) = (ahead::Reader::new(), None, Rattle::NEW, None, None);
            }
            if !on {
                return;
            }
        }
        let sooner = scenes::sooner();
        let (until, after) = (from + frames as u64 + sooner, |at: u64| at.saturating_sub(from + sooner) as f32 / RATE);
        while let Some(told) = self.sounds.next() {
            self.sound(&told);
        }
        self.things.looks();
        while let Some(t) = self.things.next(until) {
            match t.what {
                What::Bank(REGISTER) => self.register(&t, from + sooner),
                What::Bank(BUTTON) => self.button(&t, after(t.at), strong),
                _ => self.contact(&t, after(t.at), strong),
            }
        }
        self.drawer(from + sooner, until, strong);
        self.panel(strong);
        let was = self.rattle.next;
        while let Some((at, share)) = self.rattle.next(until) {
            let hz = TAP.1 * self.grains.unlike(UNLIKE);
            self.grains.hit(after(at), hz, Crisp, TAP.0 * share * strong, 0.0);
            self.counts.made[2] += 1;
            if measure::ON {
                self.log.line(format_args!("a tap of {share:.2}, {:.0} ms after the first sound of the pills", (at - LATER - self.rattle.since) as f32 / 48.0));
            }
        }
        if measure::ON && was < SLOTS && self.rattle.next == SLOTS {
            self.log.line(format_args!("the pills, every 10.7 ms: {}", self.rattle.course()));
        }
        if measure::ON {
            self.log.sounds(self.session.map_or(0, |s| s.since), self.rattle.since);
            self.log.effects();
        }
    }

    /// Called before each block of `frames` frames, also in a vehicle: a radio or a light that has been switched. `strong`: 0 if the
    /// option is off and in a cutscene.
    pub(super) fn switches(&mut self, frames: usize, strong: f32) {
        for sound in self.clicks.by_ref().filter(|sound| matches!(sound.kind, Kind::Menus | Kind::Phone)) {
            self.click = Some(sound);
        }
        let switch = SWITCH.swap(0, Relaxed);
        if let (Some(what), Some(side)) = (SWITCHED.get((switch as usize & 0xFF).wrapping_sub(1)), HANDS.get(switch as usize >> 8)) {
            let waits = if switch >> 8 == Hand::Dash as u32 { TITLES } else { 0 };
            self.waits = Some((*what, *side, RING.got(), waits)).filter(|_| strong > 0.0);
        }
        let now = RING.got() + frames as u64;
        if let Some((what, side, at, waited)) = self.waits.take_if(|w| w.2 + w.3 < now) {
            let own = waited > 0 && self.click.as_ref().is_some_and(|c| c.at + TITLES >= at && c.loud().into_iter().fold(0.0, f32::max) >= CLICKS);
            if !own && strong > 0.0 {
                self.switch(what, side, strong);
            }
        }
    }

    /// Some looks at one sound: it belongs to the rattle of pills, or it opens or continues a session.
    fn sound(&mut self, told: &ahead::Told) {
        match uses(told.what) {
            Some(Pills) => {
                if let Some(gains) = ahead::gains(told.id, told.run, told.at) {
                    self.rattle.takes(told, gains[0].max(gains[1]));
                }
            }
            Some(Opened(item)) => {
                if let Some(gains) = ahead::gains(told.id, told.run, told.at) {
                    self.opening.takes(item, told, gains);
                }
            }
            Some(_) if ahead::is_players(told.id, told.run) => {
                let (began, run) = (if told.began == 0 { told.at } else { told.began }, RUN.load(Relaxed));
                match &mut self.session {
                    Some(s) if s.run == run && (STATE.load(Relaxed) != 0 || began < s.latest + PAUSE) => s.latest = s.latest.max(told.at),
                    session => *session = Some(Session { run, since: began, latest: told.at, loudest: 0.0 }),
                }
            }
            _ => {}
        }
    }

    /// An impact in the sounds of a cash register. `now`: the frame of the ring that is generated next.
    fn register(&mut self, t: &Thing, now: u64) {
        let (loud, known, frames) = (t.loud[0].max(t.loud[1]), till(), |s: f32| (s * RATE) as u64);
        let first = t.players && self.session.is_some_and(|s| s.loudest == 0.0 && t.at < s.since + AT_ONCE);
        if let Some(s) = &mut self.session {
            s.loudest = s.loudest.max(loud);
        }
        // The drawer moves once in each state.
        let moves = match known {
            Some((_, began)) if self.till == began => None,
            Some((Till::Opens, _)) => (loud >= STRUCK).then_some(Till::Opens),
            Some((Till::Shuts, began)) => (t.at >= began + frames(PUSHED)).then_some(Till::Shuts),
            Some((Till::Emptied, _)) => None,
            None => (first && loud >= BLOW).then_some(Till::Opens),
        };
        if let Some(till) = moves {
            if till == Till::Opens && crate::settings::haptics_small()[1] > 0.0 {
                super::melee::lands(t.at.saturating_sub(scenes::sooner()));
            }
            let since = t.at + if till == Till::Opens { frames(MOVES) } else { 0 };
            self.till = known.map_or(0, |k| k.1);
            // The sound of the drawer is known only as it begins.
            self.drawer = Some(Drawer { till, since: since.max(now), ends: (since + frames(TRAVELS)).max(now), ended: false, ticks: 0 });
        }
        if measure::ON {
            let since = known.map_or(0.0, |k| t.at.saturating_sub(k.1) as f32 / RATE);
            self.log.line(format_args!("a cash register, {:?}, {since:.2} s: no {}, {loud:.3}: {moves:?}", known.map(|k| k.0), t.wave));
        }
    }

    /// The moving drawer in the block that covers the frames `from..until` of the ring.
    fn drawer(&mut self, from: u64, until: u64, strong: f32) {
        let Some(d) = &mut self.drawer else { return };
        let after = |at: u64| at.saturating_sub(from) as f32 / RATE;
        let (every, hz, level) = ROLLS;
        // The end is scheduled as early as its push has to begin.
        let lead = Push::Sharp.lead() as u64;
        loop {
            let at = d.since + (d.ticks as f32 * every * RATE) as u64;
            if at >= until || at + lead / 2 >= d.ends {
                break;
            }
            let part = ((at - d.since) as f32 / (d.ends - d.since).max(1) as f32).min(1.0);
            // Pulled by its spring, it becomes faster; pushed by the hand, it does as well.
            let (hz, level) = (mix(hz, part) * self.grains.unlike(0.06), mix(level, part) * self.grains.unlike(0.12) * strong);
            self.grains.hit(after(at), hz, Crisp, level, 0.0);
            d.ticks += 1;
        }
        if !d.ended && d.ends < until + lead {
            d.ended = true;
            let (push, clicks) = if d.till == Till::Opens { COMES_OUT } else { GOES_IN };
            let peak = after(d.ends).max(lead as f32 / RATE);
            self.pushes.put(Push::Sharp, (peak * RATE) as i32, [push * strong; 2]);
            for (hz, level, later) in clicks {
                self.grains.click(peak - 0.001 + later, hz, level * strong, 0.0, push > 0.0);
            }
            self.counts.made[0] += 1;
        }
        if d.ends < from {
            self.drawer = None;
        }
    }

    /// An impact in a sound, which is due in `after` seconds.
    fn contact(&mut self, t: &Thing, after: f32, strong: f32) {
        let loud = t.loud[0].max(t.loud[1]);
        let since = self.session.map_or(0, |s| t.at.saturating_sub(s.since));
        // The pad does not get the contacts of the nozzle with the car.
        let refuels = self.session.is_some_and(|s| t.at < s.latest + PAUSE);
        let loudest = self.session.map_or(0.0, |s| s.loudest);
        // While the fuel flows, and as the valve closes, there are effects of its own (fuel.rs).
        let not = if fuel::covers(t.at) {
            Some(1)
        } else if !t.players && !refuels {
            Some(2)
        } else if loud < if t.players { LEAST } else { LEAST_AFTER } {
            Some(0)
        } else if t.at.abs_diff(self.last.0) < RESTS && loud < LOUDER_BY * self.last.1 || loud < PART * loudest {
            Some(1)
        } else {
            None
        };
        let mut is = 0.0;
        match not {
            Some(why) => self.counts.left[why] += 1,
            None => {
                self.last = (t.at, loud);
                self.counts.made[0] += 1;
                if let Some(s) = &mut self.session {
                    s.loudest = s.loudest.max(loud);
                }
                is = self.strikes(t, loud, after, strong);
            }
        }
        if measure::ON {
            self.log.contact(t, loud, since, not.map(|why| NOT_MADE[why]), is);
        }
    }

    /// Schedules a contact with the pitch of the sound and its second part. Returns its level.
    fn strikes(&mut self, t: &Thing, loud: f32, after: f32, strong: f32) -> f32 {
        let (g, sharp) = (&mut self.grains, sharp(t.hz));
        let (level, grows, [least, most]) = LEVEL;
        let is = level * (10.0 * loud.clamp(least, most)).powf(grows) * g.unlike(UNLIKE) * mix([1.0, HIGHER], sharp) * strong;
        let side = (3.0 * (t.loud[1] - t.loud[0]) / (t.loud[0] + t.loud[1] + 1e-6)).clamp(-SIDE, SIDE);
        let (hz, shape) = (mix(FELT_AT, sharp) * g.unlike(UNLIKE), if sharp > 0.4 { Crisp } else { Round });
        let second = SECOND.0 * g.unlike(UNEVEN);
        for (at, hz, is) in [(after, hz, is.min(1.0)), (after + second, SECOND.1 * hz, SECOND.2 * is.min(1.0))] {
            g.strike(at, (hz, shape, is), (LOWER * hz, Round, mix(BELOW, sharp) * is), 0.003, side);
        }
        is
    }

    /// The panel of an alarm system: the click as the alarm is off.
    fn panel(&mut self, strong: f32) {
        let now = RING.got();
        let in_use = PANELS.contains(&USE.2.load(Relaxed));
        let Some((began, given)) = self.panel else {
            self.panel = in_use.then(|| (USE.1.load(Relaxed), false));
            return;
        };
        let lasted = now.saturating_sub(began);
        let over = if in_use { lasted >= PANEL.1 } else { lasted >= PANEL.0 };
        if over && !given {
            let ([click, pulse], level, part) = DISARMED;
            self.grains.strike(0.0, (click, Crisp, level * strong), (pulse, Crisp, part * level * strong), PULSE_AFTER, 0.0);
            self.counts.made[3] += 1;
        }
        self.panel = in_use.then_some((began, given || over));
    }

    /// An impact in the sounds of a button, in the hand that presses it: the contacts of a switch.
    fn button(&mut self, t: &Thing, after: f32, strong: f32) {
        let (at, released) = self.pressed;
        let since = t.at.saturating_sub(at);
        let release = at != 0 && since < RELEASED.end;
        if release && (released || since < RELEASED.start) || !release && !USED.load(Relaxed) {
            return;
        }
        self.pressed = if release { (at, true) } else { (t.at, false) };
        let ([click, pulse], level, part) = SWITCHES[Switched::On as usize].0[usize::from(release)];
        self.grains.strike(after, (click, Crisp, level * strong), (pulse, Round, part * level * strong), PULSE_AFTER, SIDE);
        self.counts.made[3] += u32::from(!release);
    }

    /// Schedules the press and the release of a switch.
    fn switch(&mut self, what: Switched, side: f32, strong: f32) {
        let (contacts, apart) = SWITCHES[what as usize];
        for (at, ([click, pulse], level, part)) in [0.0, apart].into_iter().zip(contacts) {
            let level = level * strong;
            self.grains.strike(at, (click, Crisp, level), (pulse, Round, part * level), PULSE_AFTER, side);
        }
        self.counts.made[3] += 1;
    }

    /// Adds the haptics to a part of the block and returns the highest level that is due soon (order.rs), at the scale of
    /// the title's mix.
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        let (at, strong) = self.due;
        self.due.0 += to.len() as u64;
        // Levels are shares of the actuators' range there.
        let (noise, gives) = self.opening.add(at, to, strong / LOUDER, strong, &mut self.grains);
        if let Some((item, level)) = gives {
            self.counts.made[1] += 1;
            if measure::ON {
                self.log.line(format_args!("opened: {item:?}, a blow of {level:.2}"));
            }
        }
        super::canopy::blend(&mut self.pushes, &mut self.grains, to).max(self.vial.add(to)).max(self.tattoo.add(to)).max(self.pried.add(to)).max(self.kitchen.add(to)).max(noise)
    }

    /// Statistics since the last call. None: nothing was generated or omitted.
    pub(super) fn told(&mut self) -> Option<String> {
        let Counts { made, left } = std::mem::take(&mut self.counts);
        let others = [self.vial.told(), self.tattoo.told(), self.pried.told(), self.kitchen.told()].into_iter().flatten().collect::<Vec<_>>().join("; ");
        if made == [0; 4] && left == [0; 3] {
            return (!others.is_empty()).then_some(others);
        }
        let list = |counts: &[u32], names: &[&str]| counts.iter().zip(names).filter(|(n, _)| **n > 0).map(|(n, name)| format!("{n} {name}")).collect::<Vec<_>>().join(", ");
        Some(format!("items: {}; left out: {}{}{others}", list(&made, &MADE), list(&left, &NOT_MADE), if others.is_empty() { "" } else { "; " }))
    }
}

/// Diagnostic builds: reports the sounds of items that the pad gets, and each contact, to identify the waves and the states.
struct Log {
    pad: heard::Reader,
    waits: Vec<heard::Begun>,
    lines: u32,
    /// All effects of the title while an interaction with an object runs, and the end of the observation (frames of the
    /// ring): the pad does not get the sound of a switch.
    all: Option<(Tap, u64)>,
    begun: Vec<Begun>,
    /// The latest states of these interactions, with their begin, newest last; and the states that have been observed, with their
    /// number of lines.
    states: [(u32, u64); 4],
    shares: Vec<(u32, u32)>,
}
/// Time after which a sound is reported (frames), as its loudness is known by then.
const KNOWN: u64 = 9600;
const LINES: u32 = 600;
/// Time for which the effects are observed after the interaction (frames), their minimum loudness, and the banks that are left out:
/// the ground, clothes, shoes. Maximum number of states, and of lines for each.
const STILL: u64 = 48_000;
const AUDIBLE: f32 = 0.02;
const COMMON: [What; 3] = [What::Bank(35), What::Bank(61), What::Bank(1571)];
const STATES: usize = 20;
const EACH: u32 = 25;

impl Log {
    fn new() -> Self {
        Self { pad: heard::Reader::new(), waits: Vec::new(), lines: 0, all: None, begun: Vec::new(), states: [(0, 0); 4], shares: Vec::new() }
    }

    fn line(&mut self, what: std::fmt::Arguments) {
        self.lines += 1;
        if self.lines <= LINES {
            tracing::info!("items: {what}");
        }
    }

    /// The sounds that the pad gets, each with the time since the first one of the interaction and since that of the pills.
    fn sounds(&mut self, session: u64, pills: u64) {
        self.waits.extend(self.pad.by_ref().filter(|b| uses(b.what).is_some()));
        let now = RING.got();
        for i in (0..self.waits.len()).rev() {
            if now.saturating_sub(self.waits[i].at) >= KNOWN {
                let b = self.waits.swap_remove(i);
                let loud = b.loud().into_iter().fold(0.0, f32::max);
                let since = if uses(b.what) == Some(Pills) { pills } else { session };
                let after = (b.at as i64 - since as i64) as f32 / RATE;
                self.line(format_args!("on the pad: {:?} no {}, {loud:.4}, {:.0} Hz at first, {after:+.2} s, state {:08X}{}", b.what, b.wave, b.hz, STATE.load(Relaxed), b.struck().map_or(String::new(), |at| format!(", highest after {} ms", at.saturating_sub(b.at) / 48))));
            }
        }
    }

    /// The title's effects while an object is used.
    fn effects(&mut self) {
        let now = RING.got();
        let state = (USE.0.load(Relaxed), USE.1.load(Relaxed));
        if state.0 != 0 && self.states[3] != state {
            self.states.rotate_left(1);
            self.states[3] = state;
        }
        if USED.load(Relaxed) {
            self.all.get_or_insert_with(|| (Tap::all(), 0)).1 = now + STILL;
        }
        let Some((tap, until)) = &mut self.all else { return };
        self.begun.extend(tap.by_ref().filter(|b| b.group.part() == Part::Effects && !b.already));
        let over = now > *until;
        for i in (0..self.begun.len()).rev() {
            if over || now.saturating_sub(self.begun[i].at) >= KNOWN {
                let b = self.begun.swap_remove(i);
                if b.loud() < AUDIBLE || COMMON.contains(&b.what) {
                    continue;
                }
                // The state in which it began. After the last one, the time goes on.
                let (state, began) = self.states.iter().rev().find(|s| s.1 <= b.at).copied().unwrap_or((0, b.at));
                let place = self.shares.iter().position(|s| s.0 == state).or_else(|| {
                    (self.shares.len() < STATES).then(|| { self.shares.push((state, 0)); self.shares.len() - 1 })
                });
                if let Some((_, lines)) = place.map(|i| &mut self.shares[i]).filter(|s| s.1 < EACH) {
                    *lines += 1;
                    tracing::info!("items: heard in the state {state:08X}, {:+.2} s: {b}", (b.at - began) as f32 / RATE);
                }
            }
        }
        if over {
            self.all = None;
        }
    }

    fn contact(&mut self, t: &Thing, loud: f32, since: u64, not: Option<&str>, is: f32) {
        let what = not.map_or(format!("contact {is:.3} at {:.0} Hz", mix(FELT_AT, sharp(t.hz))), |why| format!("no contact ({why})"));
        self.line(format_args!("{what}: {:?} no {}, {loud:.3} at {:.0} Hz, {:.2} s after the first sound, state {:08X}{}", t.what, t.wave, t.hz, since as f32 / RATE, STATE.load(Relaxed), if t.players { "" } else { ", not on the pad" }));
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::tests::{Player, title};
    use super::super::felt::{best, levels};
    use super::super::things::tests::{THINGS, sound};
    use super::super::{FRAME, latency};
    use super::*;

    const BEER: u32 = 1445;
    const BOTTLE: usize = 3;
    const CRACK: usize = 6;

    /// One sound: when it begins (s), its bank, its wave, its gain, and whether the title gives it to the pad as well.
    type Plays = (f32, u32, Vec<f32>, f32, bool);

    /// The generated signal while these sounds play for so many seconds; `also` is called before each frame of the mixer (s).
    fn plays(sounds: Vec<Plays>, seconds: f32, strong: f32, mut also: impl FnMut(f32)) -> (Vec<[f32; 2]>, Counts) {
        let _title = title();
        latency::reset(60.0);
        [&STATE, &SWITCH].iter().for_each(|x| x.store(0, Relaxed));
        uses_as(0, 0);
        let mut items = Items::new(7);
        // A gap longer than an analysis reaches, and the change of the selection.
        for _ in 0..40 {
            ahead::frame([0, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
        }
        let mut sounds: Vec<_> = sounds.into_iter().enumerate().map(|(i, (at, bank, wave, gain, pad))| (at, Player::one(20 + i as u16, What::Bank(bank), wave), gain, pad)).collect();
        let (from, mut fed, mut all) = (RING.got(), RING.got(), Vec::new());
        while RING.got() < from + (seconds * RATE) as u64 {
            let at = RING.got();
            let t = (at - from) as f32 / RATE;
            also(t);
            for (i, (begins, player, gain, pad)) in sounds.iter_mut().enumerate() {
                if t >= *begins && player.frame([*gain, 0.6 * *gain]) && *pad {
                    ahead::on_pad(20 + i as u16);
                }
            }
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            // The sound's thread is 9 ms behind the mixer.
            while fed + 480 + 432 <= at + FRAME as u64 {
                let mut block = [[0.0; 2]; 480];
                items.hears(fed, 480, strong);
                items.switches(480, strong);
                items.add(&mut block);
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
                fed += 480;
            }
        }
        ahead::frame([0, 0, 0], true);
        items.hears(fed, 480, 0.0);
        assert!(!listens() && !instead(What::Bank(BEER)));
        (all, std::mem::take(&mut items.counts))
    }

    /// A wave with a contact of that kind at each of these times (s), and next to nothing in between.
    fn struck(at: &[f32], kind: usize, long: f32) -> Vec<f32> {
        sound(long, |t, d| at.iter().filter(|at| t >= **at).map(|at| THINGS[kind].1(t - at, d)).sum::<f32>() + 0.002 * THINGS[0].1(t % 0.3, d))
    }

    /// The level of the strongest part (dB over the threshold of perception), when it begins to be felt (s), and for how long it is
    /// within 12 dB of the strongest (ms).
    fn click(all: &[[f32; 2]]) -> (f32, f32, f32) {
        let felt = levels(&all.iter().map(|x| x[0].abs().max(x[1].abs()) * x[0].signum()).collect::<Vec<_>>(), 3);
        let top = felt.iter().copied().fold(f32::MIN, f32::max);
        let there: Vec<usize> = (0..felt.len()).filter(|i| felt[*i] > top - 12.0).collect();
        (best(all), there[0] as f32 / 1000.0, (there[there.len() - 1] + 1 - there[0]) as f32)
    }

    #[test]
    fn each_contact_is_one_click_in_time() {
        // Different contacts at low and high levels: 33.5 to 38.5 dB in one hand and at least 0.6 of it in the other one, two parts within
        // 65 ms, and 40 ms before the sound is mixed, as the signal takes longer to the hands than to the ears.
        for (bank, kind) in [(PUMP, CRACK), (PUMP, BOTTLE), (PUMP, 1)] {
            let mut last = 0.0;
            for (loud, over) in [(0.03, 33.6..35.8), (0.08, 34.8..37.1), (0.15, 35.5..37.8), (0.30, 36.3..38.6)] {
                let (all, counts) = plays(vec![(0.05, bank, struck(&[0.2], kind, 0.6), loud, true)], 1.0, 1.0, |_| {});
                let (level, from, long) = click(&all);
                assert!(counts.made == [1, 0, 0, 0] && over.contains(&level) && level > last, "bank {bank}, {loud}: {level} dB, {:?} {:?}", counts.made, counts.left);
                assert!((-0.046..-0.025).contains(&(from - 0.25)) && (30.0..65.0).contains(&long), "bank {bank}, {loud}: at {from} s for {long} ms");
                let [left, right] = [0, 1].map(|side| all.iter().fold(0.0f32, |top, x| top.max(x[side].abs())));
                assert!((0.55..1.0).contains(&(right / left)), "{left} {right}");
                last = level;
            }
        }
        // Half as strong at 50%, nothing at all at 0.
        let [whole, half] = [1.0, 0.5].map(|strong| best(&plays(vec![(0.05, PUMP, struck(&[0.2], BOTTLE, 0.6), 0.1, true)], 1.0, strong, |_| {}).0));
        assert!((4.0..8.5).contains(&(whole - half)), "{whole} {half}");
        assert!(plays(vec![(0.05, PUMP, struck(&[0.2], BOTTLE, 0.6), 0.1, true)], 1.0, 0.0, |_| {}).0.iter().all(|x| *x == [0.0; 2]));
        // Another bank is not analysed.
        assert_eq!(plays(vec![(0.05, 448, struck(&[0.2], BOTTLE, 0.6), 0.3, true)], 1.0, 1.0, |_| {}).1.made, [0; 4]);
    }

    /// Runs an interaction in which the model of the item is replaced at each of these times (s).
    fn opens(sounds: Vec<Plays>, seconds: f32, strong: f32, at: &[f32]) -> (Vec<[f32; 2]>, Counts) {
        let mut n = 0;
        plays(sounds, seconds, strong, |t| {
            state(u32::from(t > 0.02 && t < seconds - 0.05));
            while at.get(n).is_some_and(|at| t >= *at) {
                n += 1;
                super::super::opening::opened();
            }
        })
    }

    /// Blows: when each begins (s) and its level (dB above the perception threshold); and how long anything is felt (s).
    fn blows(all: &[[f32; 2]]) -> (Vec<(f32, f32)>, f32) {
        let db = levels(&all.iter().map(|x| x[0]).collect::<Vec<_>>(), 3);
        let felt: Vec<usize> = (0..db.len()).filter(|i| db[*i] > 15.0).collect();
        let mut is: Vec<(f32, f32)> = vec![];
        for i in 0..db.len() {
            if db[i] > 26.0 && db[i] >= db[i.saturating_sub(25)..(i + 25).min(db.len())].iter().copied().fold(f32::MIN, f32::max) && is.last().is_none_or(|last| i as f32 / 1000.0 - last.0 > 0.04) {
                is.push((i as f32 / 1000.0, db[i]));
            }
        }
        (is, felt.last().map_or(0.0, |last| (last - felt[0]) as f32 / 1000.0))
    }

    /// Noise of this level between two times (s), with single peaks of twenty times that every 40 ms; and a dense part.
    fn rustles(long: f32, [from, to]: [f32; 2], torn: [f32; 2]) -> Vec<f32> {
        let mut dice = 1u32;
        (0..(long * RATE) as usize).map(|i| {
            let t = i as f32 / RATE;
            dice = dice.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let noise = (dice >> 16) as f32 / 32768.0 - 1.0;
            let peaks = if !(from..to).contains(&t) { 0.0 } else if t % 0.04 < 0.001 { 0.3 } else { 0.04 };
            let torn = if (torn[0]..torn[1]).contains(&t) { if (t - torn[0] - 0.06).abs() < 0.001 { 1.0 } else { 0.45 } } else { 0.0 };
            noise * f32::max(peaks, torn)
        }).collect()
    }

    /// A can: a small blow as the tab clicks and a strong one as the lid gives way, 0.14 s later. A bottle: one, as its cap comes off.
    /// Both within a quarter of a second, in both hands, with the sound (40 ms before it is mixed, as in the other tests).
    #[test]
    fn a_can_and_a_bottle_are_felt_as_they_are_opened() {
        let clicks = |at: &[(f32, f32)], long: f32| {
            let at = at.to_vec();
            sound(long, move |t, d| at.iter().filter(|(at, _)| t >= *at && t < at + 0.10).map(|(at, loud)| loud * THINGS[CRACK].1(t - at, d) + 0.25 * loud * THINGS[CRACK].1((t - at) % 0.02, d)).sum::<f32>())
        };
        let (all, counts) = opens(vec![(1.0, CAN, clicks(&[(0.0, 0.45), (0.138, 1.0)], 0.4), 0.31, true)], 2.0, 1.0, &[1.0]);
        let (is, long) = blows(&all);
        println!("a can: {is:.3?}, {long:.2} s");
        assert_eq!((counts.made, counts.left), ([0, 2, 0, 0], [0; 3]));
        // The script reports it only as it is heard: at this latency the first one is late.
        assert!(is.len() == 2 && (0.96..1.02).contains(&is[0].0) && (1.08..1.13).contains(&is[1].0), "{is:?}");
        assert!((27.0..32.0).contains(&is[0].1) && (34.0..37.0).contains(&is[1].1) && long < 0.32, "{is:?} {long}");
        let (all, counts) = opens(vec![(1.14, BEER, clicks(&[(0.0, 1.0), (0.33, 0.7)], 0.5), 0.20, true)], 2.2, 1.0, &[1.0]);
        let (is, long) = blows(&all);
        println!("a bottle: {is:.3?}, {long:.2} s");
        assert!(counts.made == [0, 1, 0, 0] && is.len() == 1 && (1.08..1.16).contains(&is[0].0) && (33.0..36.0).contains(&is[0].1) && long < 0.18, "{is:?} {long}");
        assert!(all.iter().flatten().all(|x| x.abs() <= 1.0));
        // Weaker at 50%, and nothing at 0.
        let half = opens(vec![(1.14, BEER, clicks(&[(0.0, 1.0)], 0.4), 0.20, true)], 2.0, 0.5, &[1.0]).0;
        assert!((4.0..8.0).contains(&(is[0].1 - best(&half))));
    }

    /// A bag: nothing as it is taken and as it rustles, one blow in a tear of a quarter of a second at most, and nothing as it is eaten
    /// from, although its model is replaced once more then.
    #[test]
    fn a_bag_is_felt_as_it_tears() {
        let taken = (0.1, BAG, rustles(1.2, [0.0, 1.2], [0.0; 2]), 0.2, true);
        // Its model is replaced at 1.5 s; the tear begins 0.70 s later.
        let torn = (1.6, BAG, rustles(1.6, [0.0, 1.5], [0.60, 0.75]), 0.27, true);
        let eaten = |at: f32| (at, BAG, rustles(1.0, [0.0, 1.0], [0.1, 0.25]), 0.27, true);
        let (all, counts) = opens(vec![taken, torn, eaten(4.4), eaten(6.0)], 7.5, 1.0, &[1.5, 4.3]);
        let (is, long) = blows(&all);
        println!("a bag: {is:.3?}, {long:.2} s");
        assert_eq!((counts.made, counts.left), ([0, 1, 0, 0], [0; 3]));
        assert!((2.17..2.28).contains(&is.iter().fold((0.0, 0.0), |top: (f32, f32), is| if is.1 > top.1 { *is } else { top }).0) && (32.0..36.0).contains(&best(&all)) && long < 0.30, "{is:?} {long}");
        assert!(all[..(2.1 * RATE) as usize].iter().chain(&all[(2.55 * RATE) as usize..]).all(|x| *x == [0.0; 2]));
        assert!(all.iter().flatten().all(|x| x.abs() <= 1.0));
    }

    /// An apple: a crack and a smaller one for each bite, each bite weaker than the one before it, and nothing as it is taken and chewed. It is felt in
    /// the right hand, which holds it, and hardly in the left one.
    #[test]
    fn an_apple_is_felt_at_each_bite() {
        let bite = |at: f32| (at, APPLE, sound(0.5, |t, d| [(0.0, 1.0), (0.13, 0.7), (0.33, 0.8)].iter().filter(|(then, _)| t >= *then).map(|(then, loud)| loud * THINGS[CRACK].1(t - then, d)).sum::<f32>()), 0.35, true);
        let chews = |at: f32| (at, APPLE, sound(0.9, |t, d| THINGS[CRACK].1(t % 0.2, d)), 0.07, true);
        // It is taken from 0.1 s on, before the interaction begins.
        let sounds = vec![(0.1, APPLE, struck(&[0.0, 0.2], CRACK, 0.5), 0.35, true), bite(1.0), chews(1.7), bite(3.0), chews(3.7), bite(5.0), bite(5.9), chews(6.6)];
        let (all, counts) = plays(sounds, 8.0, 1.0, |t| state(u32::from(t > 0.7 && t < 7.8)));
        let (is, _) = blows(&all);
        println!("an apple: {is:.3?}");
        assert_eq!((counts.made, counts.left), ([0, 8, 0, 0], [0; 3]));
        assert!(all[..(0.9 * RATE) as usize].iter().all(|x| *x == [0.0; 2]));
        let at = |at: f32| ((at - 0.05) * RATE) as usize..((at + 0.05) * RATE) as usize;
        let of = |second: f32| best(&all[at(second)]);
        for second in [1.0, 3.0, 5.0, 5.9] {
            let [left, right] = [0, 1].map(|hand| all[at(second)].iter().fold(0.0f32, |top, x| top.max(x[hand].abs())));
            assert!(left > 0.0 && left < 0.3 * right, "{left} {right}");
        }
        let all = [1.0, 3.0, 5.0, 5.9].map(of);
        assert!((33.0..38.0).contains(&all[0]) && all.windows(2).all(|two| (0.7..3.5).contains(&(two[0] - two[1]))) && all[3] > 26.0, "{all:?}");
        assert!([1.0, 3.0, 5.0, 5.9].iter().all(|at| of(at + 0.13) < of(*at) - 3.0 && of(at + 0.40) < 15.0));
    }

    /// Food and drinks without an opening, with an item that is not opened at that time, and other props: nothing, and the title's own
    /// copies are not played.
    #[test]
    fn eating_and_drinking_give_nothing() {
        let sips = |bank: u32| (0..6).map(move |n| (0.3 + n as f32, bank, struck(&[0.1, 0.4], BOTTLE, 0.8), 0.3, true)).collect::<Vec<_>>();
        for bank in [BEER, CAN, BAG, 1428, 1447, 1449, 1450] {
            // The contacts of these sounds are 0.5 and 0.8 s after the replacement of the model, when a bag tears.
            for at in [&[][..], &[2.9]].into_iter().take(if bank == BAG { 1 } else { 2 }) {
                let (all, counts) = opens(sips(bank), 7.0, 1.0, at);
                assert!(all.iter().all(|x| *x == [0.0; 2]) && counts.made == [0; 4], "{bank} {at:?}: {:?}", counts.made);
            }
        }
        LISTENS.store(true, Relaxed);
        assert!([BEER, CAN, BAG, 1428, 1450].iter().all(|bank| instead(What::Bank(*bank))) && !instead(What::Bank(448)));
        LISTENS.store(false, Relaxed);
    }

    /// The times (s) at which something begins, each after a pause of at least 24 ms.
    fn begins(all: &[[f32; 2]]) -> Vec<f32> {
        let on = all.iter().enumerate().filter(|(_, x)| x[0].abs() > 0.02).map(|(i, _)| i as f32 / RATE);
        let mut last = f32::MIN;
        on.filter(|at| at - std::mem::replace(&mut last, *at) > 0.024).collect()
    }

    /// A cash register without a known state of the interaction: a loud first sound is the blow that opens it, and the drawer
    /// follows. All other sounds have no effect.
    #[test]
    fn a_register_opens_with_a_blow() {
        let opens = |loud: f32| {
            let was = super::super::melee::last();
            let (all, counts) = plays(vec![(0.1, REGISTER, struck(&[0.02], CRACK, 0.4), loud, true), (1.2, REGISTER, struck(&[0.05], CRACK, 0.4), 0.55 * loud, true)], 1.8, 1.0, |_| {});
            (super::super::melee::last() != was, begins(&all), counts.made[0])
        };
        let (blow, at, made) = opens(0.9);
        assert!(blow && made == 1 && (0.40..0.50).contains(&at[0]) && (0.52..0.66).contains(&at[at.len() - 1]), "{at:.2?}");
        assert_eq!(opens(0.3), (false, vec![], 0));
    }

    /// With a known state of the interaction, the drawer of a register comes out after the blow and hits its end stop, nothing
    /// is felt as the notes are taken out, and the drawer is pushed in and locks.
    #[test]
    fn the_drawer_of_a_register_comes_out_and_goes_in() {
        use super::super::push::tests::{played, side, ways};
        // The state begins at 0 s; the sounds follow it.
        let does = |name: u32, sounds: &[(f32, f32)]| {
            let was = super::super::melee::last();
            let sounds = sounds.iter().map(|(at, loud)| (*at, REGISTER, struck(&[0.01], CRACK, 0.3), *loud, true)).collect();
            let mut told = false;
            let (all, _) = plays(sounds, 2.0, 1.0, |t| if t > 0.02 && !std::mem::replace(&mut told, true) { uses_as(name, 0) });
            uses_as(0, 0);
            (all, super::super::melee::last() != was)
        };
        let push = |all: &[[f32; 2]], from: f32, to: f32| ways(&played(&side(&all[(from * RATE) as usize..(to * RATE) as usize], 0)));
        for (name, till) in TILLS {
            match till {
                // The blow is that of melee.rs. Then the rollers and the end stop, whatever its sound is like.
                Till::Opens => {
                    let (all, blow) = does(name, &[(0.60, 0.9), (0.70, 0.3), (0.97, 0.3), (1.10, 0.8)]);
                    let at = begins(&all);
                    println!("opened: {at:.2?}, {:.1} dB, stop {:.1} dB, {:.1?} m/s²", best(&all[..(1.03 * RATE) as usize]), best(&all), push(&all, 1.0, 1.4));
                    assert!(blow && at.len() == 3 && (0.90..1.00).contains(&at[0]) && (1.00..1.08).contains(at.last().unwrap()));
                    assert!((21.0..26.0).contains(&best(&all[..(1.03 * RATE) as usize])));
                    assert!(push(&all, 1.0, 1.4)[0] > 1.8 * push(&all, 1.0, 1.4)[1] && push(&all, 1.0, 1.4)[0] > 3.5);
                    // A sound before the blow does not count.
                    assert!(!does(name, &[(0.60, 0.1)]).1);
                }
                Till::Emptied => {
                    let (all, blow) = does(name, &[(0.3, 0.5), (0.7, 0.9), (1.2, 0.4)]);
                    assert!(!blow && all.iter().all(|x| *x == [0.0; 2]));
                }
                // The drawer starts with the first sound, and is shut with the second one.
                Till::Shuts => {
                    let (all, blow) = does(name, &[(0.56, 0.3), (0.69, 0.4), (1.10, 0.3)]);
                    let at = begins(&all);
                    println!("shut: {at:.2?}, {:.1} dB, lock {:.1} dB, {:.1?} m/s²", best(&all[..(0.62 * RATE) as usize]), best(&all), push(&all, 0.5, 1.0));
                    assert!(!blow && (2..=4).contains(&at.len()) && (0.52..0.62).contains(&at[0]) && (0.60..0.72).contains(at.last().unwrap()) && push(&all, 0.5, 1.0)[1] > 3.5);
                }
            }
        }
    }

    /// The radio of a vehicle: a click of the title within 60 ms of the contact takes its place, if it is loud enough.
    #[test]
    fn a_click_of_the_title_takes_the_place_of_a_radios() {
        let made = |title: Option<(f32, f32)>| {
            let (mut told, mut clicked) = (false, false);
            let (_, counts) = plays(vec![], 0.6, 1.0, |t| {
                if title.is_some_and(|c| t >= c.0) && !std::mem::replace(&mut clicked, true) {
                    heard::plays(3290, What::Piece(0x2601_4BE2), 0, [title.unwrap().1; 2], RING.got(), || (Kind::Phone, 330.0));
                }
                if t > 0.2 && !std::mem::replace(&mut told, true) { switched(Switched::On, Hand::Dash) }
            });
            counts.made[3]
        };
        assert_eq!([None, Some((0.17, 0.08)), Some((0.23, 0.08)), Some((0.10, 0.08)), Some((0.20, 0.004))].map(made), [1, 0, 0, 1, 1]);
    }

    /// The panel of an alarm system: one click in both hands as the alarm is off, and none if the player leaves at once.
    #[test]
    fn an_alarm_is_switched_off_with_a_click() {
        let is = |long: f32| {
            let mut now = 0;
            let (all, _) = plays(vec![], 3.4, 1.0, |t| {
                let next = if t < 0.2 { 0 } else if t < 0.2 + long { 1 } else { 2 };
                if next != now {
                    now = next;
                    uses_as(if next == 1 { 0xF676_F385 } else { 0 }, if next == 1 { PANELS[0] } else { 0 });
                }
            });
            uses_as(0, 0);
            (begins(&all), if all.iter().any(|x| *x != [0.0; 2]) { best(&all) } else { 0.0 }, all.iter().all(|x| x[0] == x[1]))
        };
        for (long, at) in [(2.5, 2.55), (1.8, 2.0)] {
            let (when, level, even) = is(long);
            println!("an alarm: {when:.2?}, {level:.1} dB");
            assert!(when.len() == 1 && (when[0] - at).abs() < 0.05 && (33.8..36.3).contains(&level) && even, "{when:?} {level}");
        }
        assert_eq!(is(0.8).0, vec![]);
    }

    /// The button on a wall: a click as it is pressed and one as it is released, each with its sound, and only while the player uses
    /// an object. The title does not give these sounds to the controller.
    #[test]
    fn a_button_is_pressed_and_released() {
        let is = |uses: bool| {
            let sounds = [0.5, 0.59, 0.80].map(|at| (at, BUTTON, struck(&[0.004], CRACK, 0.1), 0.06, false)).to_vec();
            let (all, counts) = plays(sounds, 1.2, 1.0, |_| used(uses));
            used(false);
            (begins(&all), if uses { best(&all) } else { 0.0 }, counts.made[3])
        };
        let (at, level, many) = is(true);
        println!("a button: {at:.3?}, {level:.1} dB");
        assert!(at.len() == 2 && many == 1 && (0.46..0.54).contains(&at[0]) && (0.07..0.11).contains(&(at[1] - at[0])) && (33.5..37.0).contains(&level), "{at:?} {level}");
        assert_eq!(is(false), (vec![], 0.0, 0));
    }

    /// The sounds of one use of pills: the time (s) of each since the first one, its loudness, and the times of its grains.
    /// The pills rattle in the first four; then they are swallowed, and the bottle is put away.
    const PILLS_ARE: [(f32, f32, &[f32]); 6] = [
        (0.0, 0.16, &[0.004]), (0.13, 0.60, &[0.010, 0.055]), (0.33, 0.15, &[0.058]), (0.49, 0.17, &[0.012, 0.117]), (0.83, 0.29, &[0.080]), (1.24, 0.14, &[0.032, 0.190])];

    fn pills(at: f32, pad: bool) -> impl Iterator<Item = Plays> {
        PILLS_ARE.into_iter().map(move |(after, loud, grains)| (at + after, PILLS, struck(grains, CRACK, 0.35), loud, pad))
    }

    /// Start of each tap (s).
    fn taps(all: &[[f32; 2]]) -> Vec<f32> {
        let mut begins: Vec<usize> = Vec::new();
        for i in (0..all.len()).filter(|i| all[*i] != [0.0; 2]) {
            if begins.last().is_none_or(|_| all[i.saturating_sub(96)..i].iter().all(|x| *x == [0.0; 2])) {
                begins.push(i);
            }
        }
        begins.into_iter().map(|i| i as f32 / RATE).collect()
    }

    /// Pills: one light tap in both hands per peak of their rattle, in its rhythm, and nothing after it.
    #[test]
    fn pills_are_taps_in_the_rhythm_of_their_rattle() {
        let (all, counts) = plays(pills(0.1, true).collect(), 2.4, 1.0, |_| {});
        let is = taps(&all);
        let grains: Vec<f32> = PILLS_ARE[..4].iter().flat_map(|(after, _, grains)| grains.iter().map(move |at| 0.1 + after + at)).collect();
        assert!(counts.made == [0, 0, 6, 0] && is.len() == 6 && grains.len() == 6, "{is:.3?} {grains:.3?} {:?}", counts.made);
        // Less than 45 ms after the grain that is heard, and less than 25 ms of distortion.
        let late: Vec<f32> = is.iter().zip(&grains).map(|(is, grain)| 1000.0 * (is - grain)).collect();
        let [least, most] = [late.iter().copied().fold(f32::MAX, f32::min), late.iter().copied().fold(f32::MIN, f32::max)];
        assert!(least > -30.0 && most < 45.0 && most - least < 25.0, "{late:.0?}");
        let felt: Vec<f32> = is.iter().map(|at| best(&all[(at * RATE) as usize..][..1200])).collect();
        println!("{is:.3?} {felt:.1?} dB, {late:.0?} ms");
        assert!((30.0..31.5).contains(&felt[0]) && felt[1..].iter().all(|x| (1.5..6.0).contains(&(felt[0] - x))), "{felt:.1?}");
        assert!(all.iter().all(|x| x[0] == x[1]), "in both hands alike");
        // Taken again at once: the same again. Pills of another ped: none.
        assert_eq!(plays(pills(0.1, true).chain(pills(2.2, true)).collect(), 4.4, 1.0, |_| {}).1.made, [0, 0, 12, 0]);
        assert_eq!(plays(pills(0.1, false).collect(), 2.4, 1.0, |_| {}).1.made, [0; 4]);
    }

    /// A rattle without pauses becomes six taps, spread over its whole length; one grain becomes one tap.
    #[test]
    fn a_long_rattle_is_six_taps() {
        let many: Vec<f32> = (0..24).map(|n| 0.004 + 0.041 * n as f32).collect();
        let is = taps(&plays(vec![(0.1, PILLS, struck(&many, CRACK, 1.0), 0.2, true)], 1.6, 1.0, |_| {}).0);
        assert!(is.len() == 6 && (0.35..0.65).contains(&(is[5] - is[0])), "{is:.3?}");
        assert_eq!(plays(vec![(0.1, PILLS, struck(&[0.01], CRACK, 1.0), 0.2, true)], 1.6, 1.0, |_| {}).1.made, [0, 0, 1, 0]);
    }

    /// Refuelling: the nozzle leaves the pump, with several sounds within half a second; it meets the car, which the pad
    /// does not get; fuel is poured, a steady hiss; and the nozzle is hung up again. Each is one contact.
    #[test]
    fn a_nozzle_has_one_contact_each_time() {
        let pours = || sound(4.0, |t, d| (THINGS[CRACK].1(0.0, d)) * (t / 0.2).min(1.0) * ((4.0 - t) / 0.2).clamp(0.0, 1.0));
        let nozzle = |at: f32, loud: f32, pad: bool| (at, PUMP, struck(&[0.1], 1, 0.4), loud, pad);
        let all = vec![nozzle(0.1, 0.4, true), nozzle(0.22, 0.2, true), nozzle(0.36, 0.15, true), nozzle(1.3, 0.3, false), (2.0, PUMP, pours(), 0.2, true), nozzle(6.6, 0.1, true), nozzle(7.2, 0.35, true)];
        let (all, counts) = plays(all, 8.0, 1.0, |_| {});
        assert_eq!((counts.made, counts.left), ([3, 0, 0, 0], [0, 3, 0]));
        assert!(best(&all[(1.6 * RATE) as usize..(7.2 * RATE) as usize]) < 0.0);
        // The nozzle of another ped.
        assert_eq!(plays(vec![nozzle(0.1, 0.4, false)], 1.0, 1.0, |_| {}).1.made, [0; 4]);
        // As the pump stops there is a click, which belongs to the valve while fuel.rs plays that. The nozzle is a contact
        // again as it is taken out of the car.
        let stops = |also: &mut dyn FnMut(f32)| plays(vec![nozzle(0.1, 0.4, true), nozzle(2.0, 0.4, false), nozzle(2.3, 0.4, true)], 3.0, 1.0, also);
        assert_eq!(stops(&mut |_| {}).1.made, [3, 0, 0, 0]);
        let (all, counts) = stops(&mut |t| if (1.0..2.0).contains(&t) { fuel::covers_until(RING.got() + 7200) });
        fuel::covers_until(0);
        assert_eq!((counts.made, counts.left), ([2, 0, 0, 0], [0, 1, 0]));
        assert!(all[(1.0 * RATE) as usize..(2.3 * RATE) as usize].iter().all(|x| *x == [0.0; 2]));
    }

    #[test]
    fn a_switch_is_pressed_and_released_in_both_hands() {
        for (what, over) in [(Switched::On, 35.0..36.1), (Switched::Off, 34.0..35.0), (Switched::Tuned, 32.4..33.6)] {
            for hand in [Hand::Left, Hand::Right, Hand::Dash] {
                let mut told = false;
                let (all, counts) = plays(vec![], 0.6, 1.0, |t| if t > 0.2 && !std::mem::replace(&mut told, true) { switched(what, hand) });
                let ((level, from, long), [l, r]) = (click(&all), [0, 1].map(|side| all.iter().fold(0.0f32, |top, x| top.max(x[side].abs()))));
                assert!(counts.made == [0, 0, 0, 1] && over.contains(&level) && (30.0..70.0).contains(&long), "{what:?}: {level} dB at {from} s for {long} ms");
                let (later, part, is) = match hand { Hand::Left => (0.0, r / l, 0.6), Hand::Right => (0.0, l / r, 0.6), Hand::Dash => (0.06, l / r, 0.82) };
                assert!((0.18..0.22).contains(&(from - later)) && (part - is).abs() < 0.05, "{what:?} {hand:?}: at {from} s, {l} {r}");
            }
        }
    }
}
