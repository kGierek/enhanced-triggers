//! Controller input for the menu.
//!
//! Xbox controllers (and any controller that a layer reads through SDL) are read through ViceHook. Some layers read
//! PlayStation controllers themselves, over HID, where ViceHook does not see them. For those, the reports that the
//! layer has just read are inspected as they arrive, through its own imports of `ReadFile` and of
//! `GetOverlappedResultEx` or `GetOverlappedResult`.
//!
//! Three things are changed in these reports: while the menu is open, its buttons are removed; the buttons assigned to
//! a swipe over the touchpad (swipe.rs) are inserted; and the position of R2 is replaced while a simulated trigger
//! mechanism is active (sear.rs).

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};

use crate::loader::{import, redirect, talkers};
use crate::vh::Pad;
use windows_sys::Win32::Devices::HumanInterfaceDevice::{HIDD_ATTRIBUTES, HidD_GetAttributes};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::IO::OVERLAPPED;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;

pub(crate) const UP: u32 = 1;
pub(crate) const DOWN: u32 = 2;
pub(crate) const LEFT: u32 = 4;
pub(crate) const RIGHT: u32 = 8;
/// A or cross; B or circle.
pub(crate) const A: u32 = 16;
pub(crate) const B: u32 = 32;
pub(crate) const L1: u32 = 64;
pub(crate) const R1: u32 = 128;
pub(crate) const L3: u32 = 256;
pub(crate) const R3: u32 = 512;
/// X or square; Y or triangle.
pub(crate) const X: u32 = 1 << 10;
pub(crate) const Y: u32 = 1 << 11;
pub(crate) const L2: u32 = 1 << 12;
pub(crate) const R2: u32 = 1 << 13;
pub(crate) const SHARE: u32 = 1 << 14;
pub(crate) const OPTIONS: u32 = 1 << 15;
pub(crate) const TOUCH: u32 = 1 << 16;
/// The buttons the menu uses.
pub(crate) const NAV: u32 = UP | DOWN | LEFT | RIGHT | A | B | X | Y | L1 | R1;
/// Those of them that ViceHook can withhold from the game only since 0.31.0.
const EXTRA: u32 = X | Y | L1 | R1;
/// The combination that opens and closes the menu, as one press.
pub(crate) const TOGGLE: u32 = 1 << 31;

/// The combination that opens the menu: the buttons held (high half) and the button pressed (low half).
static COMBO: AtomicU64 = AtomicU64::new(0);
/// The menu is open: its buttons are kept from the game.
static OPEN: AtomicBool = AtomicBool::new(false);
/// The menu is waiting for buttons to assign to a swipe: all of them are kept from the game.
static ALL: AtomicBool = AtomicBool::new(false);
/// Buttons pressed on a PlayStation controller since the menu's last query.
static PRESSED: AtomicU32 = AtomicU32::new(0);
/// L1 is held; used for the trigger effects.
static L1_HELD: AtomicBool = AtomicBool::new(false);
/// How far L2 and R2 are pressed (0 to 255).
static PULLS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
/// When `PULLS` were last read from the controller (ms; 0: never).
static PULLS_AT: AtomicU64 = AtomicU64::new(0);
/// Position of the left stick (x, y); 128: centre.
static STICK: [AtomicU32; 2] = [const { AtomicU32::new(128) }; 2];
/// The buttons held on a PlayStation controller.
static HELD: AtomicU32 = AtomicU32::new(0);
/// The held buttons that the menu keeps from the game (see [`Edges`]).
static KEPT: AtomicU32 = AtomicU32::new(0);
/// The last presses came from a report that the mod has read itself: the game receives its buttons as they are.
static SHARED: AtomicBool = AtomicBool::new(false);
/// Every button held in a report since the menu's last query.
static SHOWN: AtomicU32 = AtomicU32::new(0);
/// When a PlayStation controller last sent a report (ms since system start).
static SEEN: AtomicU64 = AtomicU64::new(0);
/// When the layer itself last read a report of a PlayStation controller (ms).
static LAYER_AT: AtomicU64 = AtomicU64::new(0);
/// Headphones are connected to the controller's jack.
static HEADPHONES: AtomicBool = AtomicBool::new(false);

pub(crate) fn headphones() -> bool {
    HEADPHONES.load(Relaxed)
}
/// Button state of the reports that the mod reads itself.
static OWN_EDGES: std::sync::Mutex<Edges> = std::sync::Mutex::new(Edges { last: 0, hold_back: 0 });

/// When the layer itself last read a report of a PlayStation controller (ms; 0: never).
pub(crate) fn layer_at() -> u64 {
    LAYER_AT.load(Relaxed)
}

/// Whether the layer itself has read a report of a PlayStation controller within the last `ms`.
pub(crate) fn layer_reads(ms: u64) -> bool {
    unsafe { GetTickCount64() }.saturating_sub(layer_at()) < ms
}

/// Whether the positions of L2 and R2 were read from the controller within the last `ms`, by the layer or by the mod
/// itself. Otherwise the values of [`for_triggers`] are outdated.
pub(crate) fn pulls_fresh(ms: u64) -> bool {
    let at = PULLS_AT.load(Relaxed);
    at != 0 && unsafe { GetTickCount64() }.saturating_sub(at) < ms
}

/// Processes a report that the mod has read itself, through its own handle to the controller (out.rs). It is used only
/// while the layer reads none. Buttons that the menu keeps from the game are not removed from what the game reads in
/// this case.
pub(crate) fn own_report(pid: u16, report: &mut [u8]) {
    if !matches!(report.first(), Some(0x01 | 0x11 | 0x31)) || layer_reads(500) {
        return;
    }
    // After an interruption, during which the layer read the reports, buttons that are held are not new presses.
    static OWN_AT: AtomicU64 = AtomicU64::new(0);
    let now = unsafe { GetTickCount64() };
    let mut edges = OWN_EDGES.lock().unwrap_or_else(|e| e.into_inner());
    if now.saturating_sub(OWN_AT.swap(now, Relaxed)) > 500 {
        edges.last = read_buttons_of(pid, report).unwrap_or(0);
        edges.hold_back = 0;
    }
    on_report(pid, report, &mut edges, true, 0);
}

/// Converts the buttons held on one controller into presses, including the menu's combination.
#[derive(Clone, Copy, Default)]
struct Edges {
    last: u32,
    /// Buttons kept from the game until they are released.
    hold_back: u32,
}

impl Edges {
    /// Takes the buttons held now; returns (presses, what to keep from the game).
    fn step(&mut self, now: u32, open: bool, combo: (u32, u32)) -> (u32, u32) {
        let new = now & !self.last;
        let (hold, press) = combo;
        let all = hold | press;
        let full = all != 0 && now & all == all;
        let toggled = full && new & press != 0;
        self.last = now;
        self.hold_back &= now;
        let mut pressed = new;
        if toggled {
            pressed = TOGGLE;
            self.hold_back |= press;
        }
        if open {
            // Options closes the menu instead of opening the title's pause menu.
            self.hold_back |= now & (OPTIONS | if crate::swipe::mixes() { NAV | TOUCH } else { NAV });
        }
        (pressed, self.hold_back)
    }
}

/// Called by the menu before each of its frames: whether it is open, and the combination that opens it.
pub(crate) fn set(open: bool, (hold, press): (u32, u32)) {
    OPEN.store(open, Relaxed);
    COMBO.store(u64::from(hold) << 32 | u64::from(press), Relaxed);
}

/// Whether the menu is open.
pub(crate) fn menu_open() -> bool {
    OPEN.load(Relaxed)
}

/// Sets whether every button is kept from the game, and not only those of the menu.
pub(crate) fn keep_all(all: bool) {
    ALL.store(all, Relaxed);
}

/// Whether the menu is open, and whether it is waiting for a button or a key to assign to a swipe.
pub(crate) fn menu() -> (bool, bool) {
    (OPEN.load(Relaxed), ALL.load(Relaxed))
}

/// The mod no longer reads the reports itself: ViceHook is queried at once instead of after half a second.
pub(crate) fn own_ended() {
    if !layer_reads(500) {
        SEEN.store(0, Relaxed);
    }
}

/// When cross, square or triangle was last pressed on a PlayStation controller (ms).
static FACE_AT: AtomicU64 = AtomicU64::new(0);
/// Which of them: cross, square or triangle.
static FACE: AtomicU32 = AtomicU32::new(0);

/// When cross, square or triangle was last pressed (ms), and which of them.
pub(crate) fn face_pressed() -> (u64, u32) {
    (FACE_AT.load(Relaxed), FACE.load(Relaxed))
}

/// Whether L1 is held, and how far L2 and R2 are pressed (0 to 255).
pub(crate) fn for_triggers() -> (bool, [u8; 2]) {
    (L1_HELD.load(Relaxed), [0, 1].map(|i| PULLS[i].load(Relaxed) as u8))
}

/// Position of the left stick (x, y); 128: centre.
pub(crate) fn left_stick() -> [u8; 2] {
    [0, 1].map(|i| STICK[i].load(Relaxed) as u8)
}

/// The buttons currently held on the PlayStation controller.
pub(crate) fn held() -> u32 {
    HELD.load(Relaxed)
}

#[cfg(test)]
pub(crate) fn holds_for_tests(buttons: u32) {
    HELD.store(buttons, Relaxed);
}

fn combo() -> (u32, u32) {
    let both = COMBO.load(Relaxed);
    ((both >> 32) as u32, both as u32)
}

/// XInput's buttons: its bit, and the constant used here.
const XINPUT: [(u32, u32); 14] = [
    (1, UP), (2, DOWN), (4, LEFT), (8, RIGHT), (0x1000, A), (0x2000, B), (0x4000, X), (0x8000, Y), (0x100, L1), (0x200, R1),
    (0x40, L3), (0x80, R3), (0x20, SHARE), (0x10, OPTIONS),
];

/// These buttons in XInput's bits.
fn xinput_of(buttons: u32) -> u32 {
    XINPUT.iter().filter(|&&(_, ours)| buttons & ours != 0).fold(0, |all, &(bit, _)| all | bit)
}

/// The buttons held on the controller that ViceHook reports; a trigger counts from a quarter of its travel on.
fn buttons_of(pad: &Pad) -> u32 {
    let x = u32::from(pad.buttons);
    let now = XINPUT.iter().filter(|&&(bit, _)| x & bit != 0).fold(0, |all, &(_, to)| all | to);
    pad.triggers.into_iter().zip([L2, R2]).filter(|&(pulled, _)| pulled > PULLED).fold(now, |all, (_, bit)| all | bit)
}

/// A trigger reported by ViceHook counts as held above this position (of 255).
const PULLED: u8 = 64;
/// Interval at which ViceHook is queried for a controller while it is not queried every frame (ms).
const LOOK: u64 = 1000;
/// The same beside a PlayStation controller, if the last search found no other one (ms). Longer, because a search
/// without a result consists of several queries, see [`PATIENCE`].
const LOOK_BESIDE: u64 = 4000;
/// How long a search is repeated every frame as long as it has no result (ms). VISE since 0.9.8 returns its last sample
/// and then takes a new one: after some time without a query, or after a slow frame, its first answer is "no
/// controller".
const PATIENCE: u64 = 100;
/// A second controller beside the PlayStation controller is confirmed after this many consecutive frames with input.
const SURE: u8 = 4;
/// How long after its last use such a controller is queried every frame (ms).
const BESIDE: u64 = 60_000;

/// State from the reports of a PlayStation controller, while they arrive.
#[derive(Clone, Copy, Default)]
struct Own {
    held: u32,
    /// Buttons that the menu keeps from the game.
    kept: u32,
    /// Every button held at any time since the previous frame.
    shown: u32,
}

/// The controllers that ViceHook reports: Xbox controllers, and those that a layer reads through SDL.
///
/// Up to 0.9.7, a query to VISE's ViceHook takes 0.2 ms (four slots for Xbox controllers, then those of SDL), about a
/// hundredth of a frame. It is therefore queried every frame only while one of these controllers is in use. While there
/// is none, it is queried once per second. While the reports of a PlayStation controller provide the buttons, it is
/// queried once per second as well, or every 4 s if the last search found no other controller.
///
/// The PlayStation controller is then excluded from ViceHook's answers, which also contain it where the layer reads it
/// through SDL (up to one frame later). Otherwise each press would count twice, and the menu would close as soon as it
/// opens.
struct Others {
    edges: Edges,
    /// `edges` is the state of the previous frame: buttons that it does not contain are newly pressed.
    known: bool,
    /// A search is in progress; and when it began or, if there is none, when the last one ended (ms).
    looking: bool,
    at: u64,
    /// The last search found no controller.
    none: bool,
    /// The buttons held on the PlayStation controller in the last frames (None: no reports arrived).
    shown: Option<[u32; 4]>,
    /// Consecutive frames with a button held there that was not held on the PlayStation controller.
    strange: u8,
    /// Another controller is in use beside the PlayStation controller: ViceHook is queried every frame until this time
    /// (ms).
    until: u64,
    /// Whether ViceHook can withhold [`EXTRA`] from the game, and those of them to be withheld in this frame.
    holds: bool,
    keep: u32,
    /// A button was pressed on its controller in this frame, whether the menu receives it or not.
    fresh: bool,
}

impl Others {
    const fn new() -> Self {
        Self { edges: Edges { last: 0, hold_back: 0 }, known: false, looking: false, at: 0, none: true, shown: None, strange: 0, until: 0, holds: false, keep: 0, fresh: false }
    }

    /// Processes one frame of the script. Returns the presses, the buttons held, and whether the d-pad, A and B are to
    /// be kept from the game. `own`: the state from the PlayStation controller's reports.
    fn frame(&mut self, ms: u64, own: Option<Own>, open: bool, combo: (u32, u32), ask: impl FnOnce() -> Option<Pad>) -> (u32, u32, bool) {
        if own.is_some() != self.shown.is_some() {
            // From now on the PlayStation controller's buttons are excluded, or no longer excluded.
            (self.known, self.strange) = (false, 0);
        }
        self.shown = own.map(|own| {
            let [a, b, c, _] = self.shown.unwrap_or_default();
            [own.held | own.shown, a, b, c]
        });
        let every = if own.is_some() { ms < self.until } else { !self.none };
        // The last one: the buttons to be withheld from the game.
        let mut told = (0, 0, 0);
        self.fresh = false;
        let look = if own.is_some() && self.none { LOOK_BESIDE } else { LOOK };
        if every || self.looking || self.strange > 0 || ms.saturating_sub(self.at) >= look {
            if !self.looking {
                (self.looking, self.at) = (true, ms);
            }
            match ask() {
                Some(pad) => {
                    (self.looking, self.at, self.none) = (false, ms, false);
                    let now = buttons_of(&pad) & !self.shown.iter().flatten().fold(0, |all, held| all | held);
                    if !self.known {
                        // There is no state of the previous frame: the buttons held already are not new presses.
                        self.edges = Edges { last: now, hold_back: 0 };
                        self.known = true;
                    }
                    let (new, hold_back) = self.edges.step(now, open, combo);
                    if every {
                        // Buttons that ViceHook cannot withhold from the game are not used by the menu while it is open.
                        let lost = if self.holds { 0 } else if open { EXTRA } else { X };
                        told = (new & !lost, now, hold_back);
                        self.fresh = new != 0;
                    }
                    self.strange = if own.is_some() && now != 0 { (self.strange + 1).min(SURE) } else { 0 };
                    // While ViceHook is queried every frame already, short taps are enough to extend the period.
                    if self.strange == SURE || every && self.strange > 1 {
                        self.until = ms + BESIDE;
                    }
                }
                None if ms.saturating_sub(self.at) < PATIENCE => {
                    if every && self.known {
                        told = (0, self.edges.last, self.edges.hold_back);
                    }
                }
                None => (self.looking, self.at, self.none, self.known, self.strange) = (false, ms, true, false, 0),
            }
        } else {
            self.known = false;
        }
        // Where the layer reads the PlayStation controller through SDL, nothing can be removed from its reports: the
        // buttons are blocked through ViceHook instead.
        told.2 |= own.filter(|_| !self.none).map_or(0, |own| own.kept);
        self.keep = if open { EXTRA } else { told.2 & EXTRA };
        // L1 and R1 are part of most combinations: they do not withhold the d-pad, A and B as well; nor does Options, with which the menu
        // was closed.
        (told.0, told.1, told.2 & !(L1 | R1 | OPTIONS) != 0)
    }
}

/// The presses since the last call and the buttons currently held, for all controllers together. Script thread only.
pub(crate) fn poll(api: &crate::vh::Api) -> (u32, u32) {
    // Not thread-local: the script is a fiber and can move between threads.
    static OTHERS: std::sync::Mutex<Others> = std::sync::Mutex::new(Others::new());
    let ms = unsafe { GetTickCount64() };
    let shown = SHOWN.swap(0, Relaxed);
    let own = (ms.saturating_sub(SEEN.load(Relaxed)) < 500).then(|| {
        // The triggers are judged by their position: ViceHook does not report them as held under the same condition as
        // the controller does.
        let pulls = if pulls_fresh(500) { for_triggers().1 } else { [u8::MAX; 2] };
        let pulled = |i: usize, bit| if pulls[i] >= PULLED / 4 { bit } else { 0 };
        Own { held: HELD.load(Relaxed), kept: KEPT.load(Relaxed), shown: shown | pulled(0, L2) | pulled(1, R2) }
    });
    let mut others = OTHERS.lock().unwrap_or_else(|e| e.into_inner());
    others.holds = api.holds_pad();
    let (told, held, block) = others.frame(ms, own, OPEN.load(Relaxed), combo(), || api.pad());
    if block {
        api.block_pad();
    }
    if others.keep != 0 {
        api.hold_pad(xinput_of(others.keep));
    }
    let mut pressed = PRESSED.swap(0, Relaxed);
    if pressed != 0 && SHARED.load(Relaxed) && !others.holds {
        // The game receives L1 and R1 as well, so the open menu does not use them.
        crate::device::pad_shared();
        pressed &= if OPEN.load(Relaxed) { !(L1 | R1) } else { !0 };
    } else if pressed != 0 || others.fresh {
        crate::device::pad(api, pressed != 0);
    }
    (told | pressed, held | own.map_or(0, |_| HELD.load(Relaxed)))
}

// ---- PlayStation controllers -----------------------------------------------

/// Offset of the three button bytes in a report of product `pid`; None if the report is of another kind.
fn buttons_at(pid: u16, report: &[u8]) -> Option<usize> {
    let at = match (pid, *report.first()?, report.len()) {
        (0x0CE6 | 0x0DF2, 0x01, 64) => 8,
        (0x0CE6 | 0x0DF2, 0x31, _) => 9,
        (0x0CE6 | 0x0DF2, 0x01, _) => 5,
        (0x05C4 | 0x09CC | 0x0BA0, 0x01, _) => 5,
        (0x05C4 | 0x09CC | 0x0BA0, 0x11, _) => 7,
        _ => return None,
    };
    (at + 3 <= report.len()).then_some(at)
}

/// The d-pad's eight directions, clockwise from up; 8 is centred.
const HAT: [u32; 9] = [UP, UP | RIGHT, RIGHT, RIGHT | DOWN, DOWN, DOWN | LEFT, LEFT, LEFT | UP, 0];

/// The other buttons: the byte, its bit, and the constant used here.
const BITS: [(usize, u8, u32); 13] = [
    (0, 0x10, X), (0, 0x20, A), (0, 0x40, B), (0, 0x80, Y), (1, 0x01, L1), (1, 0x02, R1), (1, 0x04, L2), (1, 0x08, R2),
    (1, 0x10, SHARE), (1, 0x20, OPTIONS), (1, 0x40, L3), (1, 0x80, R3), (2, 0x02, TOUCH),
];

/// The buttons held in a whole report of product `pid`.
fn read_buttons_of(pid: u16, report: &[u8]) -> Option<u32> {
    buttons_at(pid, report).filter(|&at| report.len() >= at + 3).map(|at| read_buttons(&report[at..at + 3]))
}

fn read_buttons(b: &[u8]) -> u32 {
    let mut now = HAT[usize::from(b[0] & 15).min(8)];
    for (byte, mask, to) in BITS {
        if b[byte] & mask != 0 {
            now |= to;
        }
    }
    now
}

/// Removes the buttons `keep` from the button bytes.
fn take_out(b: &mut [u8], keep: u32) {
    let left = read_buttons(b) & !keep & (UP | DOWN | LEFT | RIGHT);
    let hat = HAT.iter().position(|&h| h == left).unwrap_or(8) as u8;
    b[0] = (b[0] & 0xF0) | hat;
    for (byte, mask, bit) in BITS {
        if keep & bit != 0 {
            b[byte] &= !mask;
        }
    }
}

/// Inserts the buttons `add` into a report whose button bytes are at `at`. Opposite directions of the d-pad exclude
/// each other: an inserted direction takes precedence over a held one.
fn put_in(report: &mut [u8], at: usize, add: u32) {
    const DPAD: u32 = UP | DOWN | LEFT | RIGHT;
    // The trigger positions are bytes of their own: L2 three bytes before the buttons, R2 two bytes before them.
    for (bit, pull) in [(L2, 3), (R2, 2)] {
        if add & bit != 0 && at >= 8 {
            report[at - pull] = u8::MAX;
        }
    }
    let b = &mut report[at..at + 3];
    let new = add & DPAD;
    if new != 0 {
        let against = (new & (UP | LEFT)) << 1 | (new & (DOWN | RIGHT)) >> 1;
        let all = read_buttons(b) & DPAD & !against | new;
        let hat = HAT.iter().position(|&h| h == all).or_else(|| HAT.iter().position(|&h| h == new)).unwrap_or(8);
        b[0] = (b[0] & 0xF0) | hat as u8;
    }
    for (byte, mask, bit) in BITS {
        if add & bit != 0 {
            b[byte] |= mask;
        }
    }
}

/// State of the trigger effects as the controller reports it in every full report: the kind of effect of R2 and of L2
/// in four bits each, then the status byte of R2 and that of L2. The top bit is set once it has been reported.
static PLAYS: AtomicU32 = AtomicU32::new(0);

/// What L2 and R2 currently play according to the controller, if it has reported within the last `ms`. The kind: 0
/// nothing, 1 a resistance, 2 a weapon's pull, 3 a vibration. The status: 1 while the trigger is pressed against the
/// resistance or the pull, 2 beyond the pull.
pub(crate) fn plays(ms: u64) -> Option<[(u8, u8); 2]> {
    let told = PLAYS.load(Relaxed);
    let four = |at: u32| (told >> at & 15) as u8;
    (told >> 31 != 0 && pulls_fresh(ms)).then(|| [(four(4), four(20)), (four(0), four(12))])
}

/// The three bytes as received, for the log.
pub(crate) fn plays_raw() -> u32 {
    PLAYS.load(Relaxed) & 0xFF_FFFF
}

/// Diagnostic builds only: logs whether the controller applies its own low-pass filter to the haptics, whenever this changes.
fn filtered(is: bool) {
    static WAS: AtomicU8 = AtomicU8::new(2);
    if WAS.swap(is.into(), Relaxed) != u8::from(is) {
        tracing::info!("TEST pad: its own low-pass filter for the haptics is {}", if is { "on" } else { "off" });
    }
}

/// Processes a report. `ours`: it is from the controller that the mod writes to. `layer`: the handle on which the layer
/// has read it (0: the mod has read it itself).
fn on_report(pid: u16, report: &mut [u8], edges: &mut Edges, ours: bool, layer: usize) {
    let Some(at) = buttons_at(pid, report) else { return };
    // The full reports have L2 three bytes before the buttons.
    let whole = matches!(pid, 0x0CE6 | 0x0DF2) && at >= 8;
    // On the large map a finger on the touchpad deflects the left stick.
    let drags = whole && crate::drag::on_report(report, at, layer);
    if whole {
        PULLS[0].store(u32::from(report[at - 3]), Relaxed);
        PULLS[1].store(u32::from(report[at - 2]), Relaxed);
        PULLS_AT.store(unsafe { GetTickCount64() }, Relaxed);
        crate::grip::pulled([report[at - 3], report[at - 2]]);
        if ours && let (Some(&r2), Some(&l2), Some(&kinds)) = (report.get(at + 34), report.get(at + 35), report.get(at + 40)) {
            PLAYS.store(1 << 31 | u32::from(l2) << 16 | u32::from(r2) << 8 | u32::from(kinds), Relaxed);
            crate::shot::pulled(report[at - 2], (kinds & 15, r2 >> 4));
        }
        STICK[0].store(report[at - 7].into(), Relaxed);
        STICK[1].store(report[at - 6].into(), Relaxed);
        crate::fishing::stick(report[at - 5], report[at - 4]);
        if ours {
            crate::haptics::measure::told(report, at);
            crate::haptics::recoil::says(report, at);
            crate::haptics::latency::on_report(report, at);
            // Bit 0 of the status byte (DS_STATUS1_HP_DETECT in the Linux driver). Short reports, as used by Bluetooth
            // at first, do not contain it.
            HEADPHONES.store(report.get(at + 46).is_some_and(|state| state & 1 != 0), Relaxed);
            if crate::haptics::measure::ON && let Some(state) = report.get(at + 47) {
                filtered(state & 2 != 0);
            }
        }
    }
    let b = &mut report[at..at + 3];
    let now = read_buttons(b);
    let (pressed, mut keep) = edges.step(now, OPEN.load(Relaxed), combo());
    if ALL.load(Relaxed) {
        edges.hold_back |= now;
        keep = edges.hold_back;
    }
    if pressed != 0 {
        PRESSED.fetch_or(pressed, Relaxed);
        SHARED.store(layer == 0, Relaxed);
    }
    if pressed & (A | X | Y) != 0 && pressed & TOGGLE == 0 {
        FACE.store(pressed & (A | X | Y), Relaxed);
        FACE_AT.store(unsafe { GetTickCount64() }, Relaxed);
    }
    if keep != 0 {
        take_out(b, keep);
        for (bit, pull) in [(L2, 3), (R2, 2)] {
            if keep & bit != 0 && whole {
                report[at - pull] = 0;
            }
        }
    }
    // The buttons of a swipe are for the game only: the menu's presses have been determined already.
    let mut put = if whole { crate::swipe::on_report(report, at, now, layer) } else { 0 };
    if drags {
        crate::swipe::hide(report, at);
    }
    if put != 0 {
        put_in(report, at, put);
    }
    // The simulated trigger mechanism (sear.rs) replaces the position of R2 for the title, unless the menu or a swipe
    // uses R2.
    if whole && ours {
        let r2 = PULLS[1].load(Relaxed) as u8;
        let to = crate::sear::told(r2);
        if to != r2 && (keep | put) & R2 == 0 {
            report[at - 2] = to;
            let b = &mut report[at + 1];
            *b = if to > r2 { *b | 0x08 } else { *b & !0x08 };
        } else if (keep | put) & R2 == 0 {
            // In a vehicle the notch of the speed limiter can be elsewhere than for the title (limiter.rs).
            report[at - 2] = crate::limiter::told(r2);
        }
    }
    // The second stage of L2 (second.rs), under the same condition.
    if whole && ours && (keep | put) & L2 == 0 {
        let l2 = PULLS[0].load(Relaxed) as u8;
        let (to, presses) = crate::second::on_report(l2, now);
        if to != l2 {
            report[at - 3] = to;
            report[at + 1] |= 0x04;
        }
        if presses & !keep != 0 {
            put_in(report, at, presses & !keep);
            put |= presses & !keep;
        }
    }
    let now = now | put;
    HELD.store(now, Relaxed);
    KEPT.store(keep, Relaxed);
    SHOWN.fetch_or(now, Relaxed);
    L1_HELD.store(now & L1 != 0, Relaxed);
    SEEN.store(unsafe { GetTickCount64() }, Relaxed);
}

/// The read that a thread has started last, if it may be one from a controller.
#[derive(Clone, Copy)]
struct Read {
    handle: HANDLE,
    buffer: *mut u8,
    len: u32,
    overlapped: *mut OVERLAPPED,
}

const NO_READ: Read = Read { handle: std::ptr::null_mut(), buffer: std::ptr::null_mut(), len: 0, overlapped: std::ptr::null_mut() };

thread_local! {
    static READ: Cell<Read> = const { Cell::new(NO_READ) };
    /// The handle queried last and its product (0: not a PlayStation controller).
    static DEVICE: Cell<(HANDLE, u16)> = const { Cell::new((std::ptr::null_mut(), 0)) };
    static EDGES: Cell<Edges> = const { Cell::new(Edges { last: 0, hold_back: 0 }) };
}

type ReadFileFn = unsafe extern "system" fn(HANDLE, *mut u8, u32, *mut u32, *mut OVERLAPPED) -> i32;
type ResultFn = unsafe extern "system" fn(HANDLE, *const OVERLAPPED, *mut u32, u32, i32) -> i32;
/// The original functions of the redirected imports, one entry for each module that may read the controller
/// (loader.rs).
static READ_FILE: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static RESULT: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
type PlainFn = unsafe extern "system" fn(HANDLE, *const OVERLAPPED, *mut u32, i32) -> i32;
static PLAIN: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

unsafe extern "system" fn read_file<const N: usize>(handle: HANDLE, buffer: *mut u8, len: u32, got: *mut u32, overlapped: *mut OVERLAPPED) -> i32 {
    let _inside = crate::unload::Inside::enter();
    {
        // Without the read itself.
        let _timed = crate::cost::Timed::start(crate::cost::Site::Read);
        // The read is only noted here: this function is called for every file that the layer reads.
        if !overlapped.is_null() && (64..=1024).contains(&len) && !crate::unload::gone() {
            READ.set(Read { handle, buffer, len, overlapped });
        }
    }
    unsafe { std::mem::transmute::<usize, ReadFileFn>(READ_FILE[N].load(Acquire))(handle, buffer, len, got, overlapped) }
}

unsafe extern "system" fn result<const N: usize>(handle: HANDLE, overlapped: *const OVERLAPPED, got: *mut u32, ms: u32, alertable: i32) -> i32 {
    let _inside = crate::unload::Inside::enter();
    let done = unsafe { std::mem::transmute::<usize, ResultFn>(RESULT[N].load(Acquire))(handle, overlapped, got, ms, alertable) };
    if crate::unload::gone() { done } else { unsafe { ended(done, handle, overlapped, got) } }
}

unsafe extern "system" fn plain<const N: usize>(handle: HANDLE, overlapped: *const OVERLAPPED, got: *mut u32, wait: i32) -> i32 {
    let _inside = crate::unload::Inside::enter();
    let done = unsafe { std::mem::transmute::<usize, PlainFn>(PLAIN[N].load(Acquire))(handle, overlapped, got, wait) };
    if crate::unload::gone() { done } else { unsafe { ended(done, handle, overlapped, got) } }
}

/// Called when the result of a read has been queried. `done`: the result of the original function, which is returned
/// unchanged.
///
/// # Safety
///
/// The arguments and the result must be those of the original function, on its thread.
unsafe fn ended(done: i32, handle: HANDLE, overlapped: *const OVERLAPPED, got: *mut u32) -> i32 {
    // After a failure no function may be called: the caller reads the last error next.
    if done == 0 || got.is_null() {
        return done;
    }
    let read = READ.get();
    if read.handle != handle || !std::ptr::eq(read.overlapped, overlapped) || read.buffer.is_null() {
        return done;
    }
    READ.set(NO_READ);
    let len = unsafe { *got }.min(read.len) as usize;
    // SAFETY: the read into this buffer has just ended, on its own thread.
    let report = unsafe { std::slice::from_raw_parts_mut(read.buffer, len) };
    if !matches!(report.first(), Some(0x01 | 0x11 | 0x31)) {
        return done;
    }
    let (known, mut pid) = DEVICE.get();
    if known != handle {
        let mut a = HIDD_ATTRIBUTES { Size: size_of::<HIDD_ATTRIBUTES>() as u32, ..Default::default() };
        // SAFETY: the caller's open handle and room for the answer.
        let ok = unsafe { HidD_GetAttributes(handle, &mut a) };
        pid = if cfg!(feature = "fakepad") { 0x0DF2 } else if ok && a.VendorID == 0x054C { a.ProductID } else { 0 };
        DEVICE.set((handle, pid));
        EDGES.set(Edges::default());
    }
    if pid != 0 {
        let now = unsafe { GetTickCount64() };
        // After an interruption, during which the mod read the reports itself, buttons that are held are not new
        // presses.
        let gap = now.saturating_sub(LAYER_AT.swap(now, Relaxed)) > 500;
        // SAFETY: the caller's open handle.
        let ours = unsafe { crate::out::seen(handle, pid, report) };
        let mut edges = EDGES.get();
        if gap {
            edges = Edges { last: read_buttons_of(pid, report).unwrap_or(0), hold_back: 0 };
        }
        on_report(pid, report, &mut edges, ours, handle as usize);
        EDGES.set(edges);
    }
    done
}

/// Redirects the functions that the image at `base` imports to this module.
///
/// # Safety
///
/// `base` must be a loaded image or 0; this module must stay loaded while an import slot points to it (see unload.rs).
unsafe fn watch<const N: usize>(base: usize) -> bool {
    if base == 0 {
        return false;
    }
    // SAFETY: each replacement has the signature of the original function.
    unsafe {
        let Some(read) = import(base, b"ReadFile") else { return false };
        let (timed, untimed) = (import(base, b"GetOverlappedResultEx"), import(base, b"GetOverlappedResult"));
        if timed.is_none() && untimed.is_none() {
            return false;
        }
        redirect(read, read_file::<N> as *const () as usize, &READ_FILE[N])
            && timed.is_none_or(|at| redirect(at, result::<N> as *const () as usize, &RESULT[N]))
            && untimed.is_none_or(|at| redirect(at, plain::<N> as *const () as usize, &PLAIN[N]))
    }
}

/// Hooks the reads of the program itself and those of a library that belongs to the layer. Where neither imports the
/// functions (other layers), PlayStation controllers are left to ViceHook, as are those read through SDL.
pub(crate) fn install() -> bool {
    static DONE: OnceLock<bool> = OnceLock::new();
    *DONE.get_or_init(|| {
        let [exe, _, own] = talkers();
        // SAFETY: loaded images.
        unsafe { watch::<0>(exe) | watch::<2>(own) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: (u32, u32) = (R1, LEFT);

    #[test]
    fn the_combination_opens_and_its_press_is_kept_back() {
        let mut e = Edges::default();
        assert_eq!(e.step(LEFT, false, C), (LEFT, 0), "left alone is the game's");
        assert_eq!(e.step(LEFT | R1, false, C), (R1, 0), "left first, then R1: not the combination");
        e.step(R1, false, C);
        assert_eq!(e.step(R1 | LEFT, false, C), (TOGGLE, LEFT));
        assert_eq!(e.step(R1 | LEFT, true, C), (0, LEFT | R1), "held: once");
        assert_eq!(e.step(0, true, C), (0, 0));
        assert_eq!(e.step(B, true, C), (B, B));
        assert_eq!(e.step(B, false, C), (0, B), "closed with B still down: B stays back");
        assert_eq!(e.step(0, false, C), (0, 0));
        assert_eq!(e.step(B, false, C), (B, 0), "then it is the game's again");
        assert_eq!([e.step(OPTIONS, true, C), e.step(OPTIONS, false, C), e.step(0, false, C)], [(OPTIONS, OPTIONS), (0, OPTIONS), (0, 0)]);
        assert_eq!(e.step(OPTIONS, false, C), (OPTIONS, 0), "without the menu it opens the title's pause menu");
        assert_eq!(e.step(TOUCH, false, (0, TOUCH)), (TOGGLE, TOUCH), "one button alone");
        assert_eq!(e.step(0, false, (0, TOUCH)), (0, 0));
        assert_eq!(e.step(R1 | LEFT, false, (0, 0)).0 & TOGGLE, 0, "off");
    }

    /// How ViceHook answers: with the current state (ViceHook itself, and VISE up to 0.9.7), or, as VISE since 0.9.8,
    /// with the state that a thread sampled after the previous query.
    #[derive(Clone, Copy, Debug)]
    enum Hook {
        AtOnce,
        Sampled { latest: Option<Pad>, at: u64 },
    }

    const HOOKS: [Hook; 2] = [Hook::AtOnce, Hook::Sampled { latest: None, at: 0 }];

    impl Hook {
        fn answer(&mut self, ms: u64, pad: Option<Pad>) -> Option<Pad> {
            match self {
                Hook::AtOnce => pad,
                Hook::Sampled { latest, at } => {
                    let (was, age) = (*latest, ms - *at);
                    if age >= if was.is_some() { 2 } else { 100 } {
                        (*latest, *at) = (pad, ms);
                    }
                    was.filter(|_| age <= 250)
                }
            }
        }
    }

    /// Passes frames of 30 ms through [`Others`] and counts the queries to ViceHook.
    struct Run {
        o: Others,
        hook: Hook,
        ms: u64,
        asked: usize,
    }

    impl Run {
        fn new(hook: Hook) -> Self {
            Run { o: Others::new(), hook, ms: 100_000, asked: 0 }
        }
        fn frame(&mut self, own: Option<Own>, pad: Option<Pad>) -> (u32, u32, bool) {
            self.ms += 30;
            let (asked, hook, ms) = (&mut self.asked, &mut self.hook, self.ms);
            self.o.frame(ms, own, false, C, || {
                *asked += 1;
                hook.answer(ms, pad)
            })
        }
        /// Passes `n` identical frames. Returns the number of queries, and every press that was reported, in order.
        fn frames(&mut self, n: usize, own: Option<Own>, pad: Option<Pad>) -> (usize, Vec<u32>) {
            let from = self.asked;
            let pressed = (0..n).map(|_| self.frame(own, pad).0).filter(|&p| p != 0).collect();
            (self.asked - from, pressed)
        }
    }

    fn xbox(buttons: u16) -> Option<Pad> {
        Some(Pad { buttons, ..Pad::default() })
    }

    const fn own(held: u32) -> Option<Own> {
        Some(Own { held, kept: 0, shown: 0 })
    }

    const RB: u16 = 0x200;
    const PAD_LEFT: u16 = 4;
    const NOTHING: Vec<u32> = Vec::new();

    #[test]
    fn an_xbox_pad_is_asked_about_every_frame() {
        let mut r = Run::new(Hook::AtOnce);
        assert_eq!(r.frame(None, xbox(RB)), (0, 0, false), "held as it is found: no press");
        assert_eq!(r.frame(None, xbox(RB)), (0, R1, false));
        assert_eq!(r.frame(None, xbox(RB | PAD_LEFT)), (TOGGLE, R1 | LEFT, true), "the combination, kept back");
        assert_eq!(r.frame(None, xbox(PAD_LEFT)), (0, LEFT, true));
        assert_eq!(r.frame(None, xbox(0)), (0, 0, false));
        assert_eq!(r.frame(None, xbox(0x4000)), (0, X, false), "X is not a button of the menu");
        assert_eq!(r.asked, 6);
        for hook in HOOKS {
            let mut r = Run::new(hook);
            r.frames(50, None, xbox(0));
            assert_eq!(r.frames(100, None, xbox(0)), (100, NOTHING), "{hook:?}");
            for _ in 0..3 {
                assert_eq!(r.frames(5, None, xbox(RB)).1, [R1], "{hook:?}");
                assert_eq!(r.frames(5, None, xbox(RB | PAD_LEFT)).1, [TOGGLE], "{hook:?}");
                assert_eq!(r.frames(5, None, xbox(0)).1, NOTHING, "{hook:?}");
            }
            // A slow frame, after which VISE 0.9.8 reports once that there is no controller.
            assert_eq!(r.frames(5, None, xbox(RB)).1, [R1]);
            assert_eq!(r.frames(5, None, xbox(RB | PAD_LEFT)).1, [TOGGLE]);
            r.ms += 400;
            assert_eq!(r.frame(None, xbox(RB | PAD_LEFT)), (0, R1 | LEFT, true), "{hook:?}: still held");
            assert_eq!(r.frames(20, None, xbox(RB | PAD_LEFT)), (20, NOTHING), "{hook:?}: once");
        }
    }

    #[test]
    fn without_a_pad_it_is_looked_for_once_a_second() {
        for hook in HOOKS {
            let mut r = Run::new(hook);
            let (asked, pressed) = r.frames(1000, None, None);
            assert!((25..=170).contains(&asked) && pressed.is_empty(), "{hook:?}: {asked} in 30 s");
            // Connected: found within about a second, then queried every frame.
            assert_eq!(r.frames(45, None, xbox(RB)).1, NOTHING);
            assert_eq!(r.frames(3, None, xbox(RB | PAD_LEFT)).1, [TOGGLE], "{hook:?}");
            assert_eq!(r.frames(50, None, xbox(0)), (50, NOTHING));
            // Disconnected again.
            assert!(r.frames(1000, None, None).0 <= 175, "{hook:?}");
        }
    }

    /// The mod reads the DualSense itself, and VISE 0.9.7 detects no controller.
    #[test]
    fn beside_a_playstation_pad_none_is_seldom_looked_for() {
        for hook in HOOKS {
            let mut r = Run::new(hook);
            r.frames(200, own(0), None);
            let asked = r.frames(1000, own(0), None).0;
            assert!((5..=40).contains(&asked), "{hook:?}: {asked} in 30 s");
            // A controller that is connected later is still found, and operates the menu.
            r.frames(150, own(0), xbox(0));
            r.frames(45, own(0), xbox(RB));
            assert_eq!(r.frames(5, own(0), xbox(RB | PAD_LEFT)).1, [TOGGLE], "{hook:?}");
        }
    }

    /// The DualSense as VISE reads it through SDL, one frame behind its own reports.
    #[test]
    fn a_playstation_pad_told_by_its_reports_is_not_told_again() {
        for (hook, beside) in HOOKS.into_iter().flat_map(|h| [(h, false), (h, true)]) {
            let mut r = Run::new(hook);
            if beside {
                // Another controller was in use just before: ViceHook is queried every frame.
                r.frames(60, own(0), xbox(RB));
                r.frames(5, own(0), xbox(0));
            }
            let from = r.asked;
            let mut late = xbox(0);
            for i in 0..1000u32 {
                let (held, buttons) = match i % 7 {
                    0 | 1 => (R1, RB),
                    2 | 3 => (R1 | LEFT, RB | PAD_LEFT),
                    // Pressed and released between two frames: only SDL's sample contains it.
                    5 => (0, 0x2000),
                    _ => (0, 0),
                };
                let pulls = [(i % 200) as u8, (i * 3 % 256) as u8];
                let shown = if i % 7 == 5 { B } else { 0 } | if pulls[0] >= 16 { L2 } else { 0 } | if pulls[1] >= 16 { R2 } else { 0 };
                assert_eq!(r.frame(Some(Own { held, kept: 0, shown }), late), (0, 0, false), "{hook:?} {beside} {i}");
                late = Some(Pad { buttons, triggers: pulls, ..Pad::default() });
            }
            let asked = r.asked - from;
            assert!(if beside { asked == 1000 } else { asked <= 70 }, "{hook:?} {beside}: {asked} in 30 s");
        }
    }

    #[test]
    fn what_the_menu_keeps_is_kept_where_vicehook_has_a_pad() {
        let kept = Some(Own { held: B, kept: B, shown: B });
        for hook in HOOKS {
            let mut r = Run::new(hook);
            r.frames(100, own(0), xbox(0));
            assert_eq!(r.frame(kept, xbox(0x2000)), (0, 0, true), "{hook:?}");
            assert!((0..100).all(|_| r.frame(kept, xbox(0x2000)) == (0, 0, true)), "{hook:?}: as long as it is held");
            assert_eq!(r.frame(own(0), xbox(0)), (0, 0, false), "{hook:?}");
            let mut r = Run::new(hook);
            r.frames(100, own(0), None);
            assert_eq!(r.frame(kept, None), (0, 0, false), "{hook:?}: it has none, so nothing to keep");
        }
    }

    #[test]
    fn its_reports_stopped_vicehook_is_asked_again() {
        for hook in HOOKS {
            for beside in [false, true] {
                let mut r = Run::new(hook);
                if beside {
                    r.frames(60, own(0), xbox(RB));
                }
                r.frames(100, own(R1 | LEFT), xbox(RB | PAD_LEFT));
                assert_eq!(r.frames(20, None, xbox(RB | PAD_LEFT)).1, NOTHING, "{hook:?}: held already, not the combination again");
                assert_eq!(r.frames(5, None, xbox(RB)).1, NOTHING);
                assert_eq!(r.frames(5, None, xbox(RB | PAD_LEFT)).1, [TOGGLE], "{hook:?}");
                // The reports arrive again, with the same buttons held.
                assert_eq!(r.frames(50, own(R1 | LEFT), xbox(RB | PAD_LEFT)).1, NOTHING, "{hook:?}");
            }
        }
    }

    #[test]
    fn another_pad_beside_a_playstation_one_works_the_menu() {
        for hook in HOOKS {
            let mut r = Run::new(hook);
            r.frames(100, own(0), xbox(0));
            // RB held on the second controller for a little over a second, then d-pad left.
            assert_eq!(r.frames(45, own(0), xbox(RB)).1, NOTHING);
            assert_eq!(r.frames(5, own(0), xbox(RB | PAD_LEFT)).1, [TOGGLE], "{hook:?}");
            // Presses on the PlayStation controller in between are not reported here.
            assert_eq!(r.frames(5, own(A), xbox(0x1000)).1, NOTHING, "{hook:?}");
            assert_eq!(r.frames(5, own(0), xbox(0)).1, NOTHING);
            assert_eq!(r.frames(5, own(0), xbox(0x1000)).1, [A], "{hook:?}: the other's is");
            // Queried every frame for a minute after the last use, then once per second.
            assert_eq!(r.frames(1980, own(0), xbox(0)).0, 1980, "{hook:?}");
            r.frames(30, own(0), xbox(0));
            assert!(r.frames(1000, own(0), xbox(0)).0 <= 70, "{hook:?}");
            // Driving with the second controller: its trigger is pulled, that of the PlayStation controller is not.
            let gas = Some(Pad { triggers: [0, 200], ..Pad::default() });
            r.frames(45, own(0), gas);
            assert_eq!(r.frames(100, own(0), gas).0, 100, "{hook:?}");
            // Short taps of two frames each extend the period beyond that minute.
            r.frames(45, own(0), xbox(0x2000));
            for i in 0..1200 {
                assert_eq!(r.frames(2, own(0), xbox(0x1000)).1.len() + r.frames(2, own(0), xbox(0)).1.len(), 1, "{hook:?} {i}");
            }
            // A difference in a single frame is not a second controller.
            let mut r = Run::new(hook);
            for _ in 0..300 {
                r.frame(own(0), xbox(RB));
                r.frame(own(0), xbox(0));
                r.frame(own(0), xbox(0));
            }
            assert!(r.asked < 100, "{hook:?}: {}", r.asked);
        }
    }

    /// Calls [`poll`] itself, with a stand-in for ViceHook that counts the queries.
    #[test]
    fn poll_leaves_vicehook_alone_while_the_reports_come() {
        static ASKED: AtomicU32 = AtomicU32::new(0);
        unsafe extern "C" fn counts(pad: *mut Pad) -> i32 {
            ASKED.fetch_add(1, Relaxed);
            unsafe { *pad = Pad { buttons: RB, ..Pad::default() } };
            1
        }
        let api = crate::vh::fake::with_pad(counts);
        set(false, C);
        SEEN.store(0, Relaxed);
        // Another test may have found no controller just before; the next query then follows after a second.
        for _ in 0..300 {
            poll(&api);
            if ASKED.load(Relaxed) != 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        ASKED.store(0, Relaxed);
        for _ in 0..50 {
            poll(&api);
        }
        assert_eq!(ASKED.swap(0, Relaxed), 50, "no reports: every frame");
        PRESSED.store(0, Relaxed);
        let mut e = Edges::default();
        let mut r = vec![0u8; 64];
        (r[0], r[8], r[9]) = (1, 8, 0x02);
        on_report(0x0CE6, &mut r, &mut e, true, 1);
        for _ in 0..50 {
            assert_eq!(poll(&api).1, R1);
        }
        assert!(ASKED.swap(0, Relaxed) <= 1, "the reports come");
        PRESSED.store(0, Relaxed);
        // The combination on the PlayStation controller: reported once, from its own report.
        (r[8], r[9]) = (6, 0x02);
        on_report(0x0CE6, &mut r, &mut e, true, 1);
        assert_eq!(poll(&api), (TOGGLE, R1 | LEFT));
        assert_eq!(poll(&api), (0, R1 | LEFT));
        (r[8], r[9]) = (8, 0);
        on_report(0x0CE6, &mut r, &mut e, true, 1);
        assert_eq!(poll(&api), (0, 0));
        SEEN.store(0, Relaxed);
    }

    /// While the menu waits for buttons to assign to a swipe, none of them reaches the game, and neither do the trigger
    /// positions.
    #[test]
    fn all_buttons_are_kept_while_the_menu_waits_for_one() {
        crate::swipe::forget_fingers();
        crate::settings::reset();
        set(true, C);
        keep_all(true);
        let mut e = Edges::default();
        let mut r = vec![0u8; 64];
        (r[0], r[5], r[6], r[8], r[9], r[10], r[33], r[37]) = (1, 200, 180, 0x40 | 8, 0x01 | 0x04 | 0x08 | 0x20, 0x02, 0x80, 0x80);
        let held = read_buttons(&r[8..]);
        assert_eq!(held, B | L1 | L2 | R2 | OPTIONS | TOUCH);
        let pressed = r.clone();
        on_report(0x0DF2, &mut r, &mut e, true, 1);
        assert_eq!((read_buttons(&r[8..]), r[5], r[6], HELD.load(Relaxed)), (0, 0, 0, held));
        // The menu no longer waits: buttons that are still held are kept back until they are released.
        keep_all(false);
        set(false, C);
        let mut r = pressed.clone();
        on_report(0x0DF2, &mut r, &mut e, true, 1);
        assert_eq!((read_buttons(&r[8..]), r[5]), (0, 0));
        let mut r = vec![0u8; 64];
        (r[0], r[8], r[33], r[37]) = (1, 8, 0x80, 0x80);
        on_report(0x0DF2, &mut r, &mut e, true, 1);
        let mut r = pressed.clone();
        on_report(0x0DF2, &mut r, &mut e, true, 1);
        assert_eq!(r, pressed, "then all of it is the game's");
        PRESSED.store(0, Relaxed);
        SHOWN.store(0, Relaxed);
        SEEN.store(0, Relaxed);
        crate::swipe::forget_fingers();
    }

    /// The simulated trigger mechanism (sear.rs) acts on the same report that the layer reads. Where the menu keeps R2
    /// back, the title does not get R2 at all.
    #[test]
    fn a_guns_own_trigger_is_in_what_the_launcher_reads() {
        let read = |r2: u8, edges: &mut Edges| {
            let mut r = [0u8; 64];
            (r[0], r[6], r[8], r[9]) = (1, r2, 8, if r2 > 0 { 0x08 } else { 0 });
            on_report(0x0CE6, &mut r, edges, true, 1);
            (r[6], r[9] & 0x08 != 0)
        };
        let mut e = Edges::default();
        let sear = crate::sear::Sear { breaks: 200, catches: 134, tells: true };
        assert_eq!([0, 150, 255, 0].map(|r2| read(r2, &mut e)), [(0, false), (150, true), (255, true), (0, false)]);
        crate::sear::set(Some(sear));
        assert_eq!([0, 150, 199, 210, 140, 130, 0].map(|r2| read(r2, &mut e).0), [0, 20, 20, 255, 255, 20, 0]);
        assert_eq!((read(150, &mut e), crate::sear::did().breaks > 0), ((20, false), true), "its button goes with it");
        assert_eq!(for_triggers().1[1], 150, "the effects have the finger itself");
        // Kept back by the menu, R2 is released for the title.
        read(0, &mut e);
        e.hold_back = R2;
        assert_eq!(read(255, &mut e), (0, false));
        crate::sear::set(None);
        let mut e = Edges::default();
        assert_eq!([0, 150, 0].map(|r2| read(r2, &mut e)), [(0, false), (150, true), (0, false)]);
        crate::sear::set(None);
    }

    /// The second stage of L2 (second.rs) acts on the same report: the title receives L2 as fully pressed from a quarter of the travel on,
    /// and the player's combination for Focus as soon as L2 is through the wall.
    #[test]
    fn the_second_stage_of_l2_is_in_what_the_launcher_reads() {
        let read = |l2: u8, edges: &mut Edges| {
            let mut r = [0u8; 64];
            (r[0], r[5], r[8], r[9]) = (1, l2, 8, if l2 > 0 { 0x04 } else { 0 });
            on_report(0x0CE6, &mut r, edges, true, 1);
            (r[5], r[9] & 0x04 != 0, r[9] & 0xC0)
        };
        let mut e = Edges::default();
        let plain = [(0, false, 0), (40, true, 0), (100, true, 0), (255, true, 0), (0, false, 0)];
        assert_eq!([0, 40, 100, 255, 0].map(|l2| read(l2, &mut e)), plain);
        crate::second::effect();
        assert_eq!([0, 40, 100, 255].map(|l2| read(l2, &mut e)), [(0, false, 0), (40, true, 0), (255, true, 0), (255, true, 0xC0)]);
        assert_eq!((for_triggers().1[0], held() & (L3 | R3)), (255, L3 | R3));
        // Kept back by the menu, the title does not get L2 at all.
        e.hold_back = L2;
        assert_eq!(read(255, &mut e).0, 0);
        // The function ends: the press is completed, and L2 is the title's again.
        crate::second::rests();
        let mut e = Edges::default();
        assert_eq!(read(100, &mut e), (100, true, 0xC0));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!([0, 40, 100, 255, 0].map(|l2| read(l2, &mut e)), plain);
    }

    #[test]
    fn a_swipes_buttons_are_put_in() {
        for (id, len, at) in [(0x01u8, 64usize, 8usize), (0x31, 78, 9)] {
            let mut empty = vec![0u8; len];
            (empty[0], empty[at]) = (id, 8);
            for add in [UP, DOWN, LEFT, RIGHT, A, B, X, Y, L1, R1, L3, R3, SHARE, OPTIONS, TOUCH, L2, R2, RIGHT | R1, L3 | R3, L2 | X, UP | RIGHT | A] {
                let mut r = empty.clone();
                put_in(&mut r, at, add);
                assert_eq!(read_buttons(&r[at..]), add);
                assert_eq!([r[at - 3], r[at - 2]], [add & L2, add & R2].map(|b| if b != 0 { 255 } else { 0 }), "how far they are");
                assert!(r.iter().zip(&empty).enumerate().all(|(i, (a, b))| (at - 3..at + 3).contains(&i) || a == b));
            }
            // Combined with the buttons held: an inserted up replaces a held down, an inserted left a held right.
            for (held, add, both) in [(A | L1, R1, A | L1 | R1), (LEFT, UP, LEFT | UP), (DOWN, UP, UP), (RIGHT | DOWN, LEFT, LEFT | DOWN), (UP | RIGHT, RIGHT, UP | RIGHT)] {
                let mut r = empty.clone();
                put_in(&mut r, at, held);
                put_in(&mut r, at, add);
                assert_eq!(read_buttons(&r[at..]), both, "{held:#x} {add:#x}");
            }
        }
    }

    /// A complete swipe through the layer's reports: the finger is removed from them, and the button is inserted. The
    /// mod's own menu does not react to that button, the trigger effects do (L1).
    #[test]
    fn a_swipe_goes_to_the_game_only() {
        crate::swipe::forget_fingers();
        crate::settings::reset();
        crate::settings::read_for_tests("swipe_up = L1\r\n");
        set(false, C);
        PRESSED.store(0, Relaxed);
        SHOWN.store(0, Relaxed);
        let mut e = Edges::default();
        let mut game = 0;
        for t in 0..60i32 {
            let y = 700 - t * 8;
            let mut r = vec![0u8; 64];
            (r[0], r[8], r[33], r[34], r[35], r[36], r[37]) = (1, 8, 1, 0xC0, 0x03 | (y << 4) as u8, (y >> 4) as u8, 0x80);
            on_report(0x0DF2, &mut r, &mut e, true, 77);
            assert_eq!(r[33], 0x81, "no finger there for the layer");
            game |= read_buttons(&r[8..]);
        }
        assert_eq!((game, HELD.load(Relaxed), L1_HELD.load(Relaxed)), (L1, L1, true));
        assert_eq!((PRESSED.load(Relaxed), e.last), (0, 0));
        // The finger is lifted: the button is released a moment later.
        for _ in 0..40 {
            let mut r = vec![0u8; 64];
            (r[0], r[8], r[33], r[37]) = (1, 8, 0x81, 0x80);
            on_report(0x0DF2, &mut r, &mut e, true, 77);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!((HELD.load(Relaxed), L1_HELD.load(Relaxed)), (0, false));
        crate::swipe::forget_fingers();
        crate::settings::reset();
        SHOWN.store(0, Relaxed);
        SEEN.store(0, Relaxed);
    }

    /// The large map under a finger (drag.rs), from the report to what the launcher receives.
    #[test]
    fn on_the_map_a_finger_deflects_the_stick() {
        use crate::drag::{forget, map_is_open, moves};
        // SAFETY: only reads the clock.
        let ran = |ago: u64| crate::RAN.store(unsafe { GetTickCount64() } - ago, Relaxed);
        let mut edges = Edges::default();
        // `x`: position of the finger across (None: lifted), `stick`: the real one. Returns the stick in the report, and whether the finger
        // is still in it.
        let mut report = |x: Option<i32>, stick: [u8; 2], layer: usize| {
            let mut r = vec![0u8; 64];
            (r[0], r[1], r[2], r[8], r[33], r[37]) = (1, stick[0], stick[1], 8, if x.is_some() { 9 } else { 0x89 }, 0x80);
            let (x, y) = (x.unwrap_or(0), 540);
            (r[34], r[35], r[36]) = (x as u8, (x >> 8) as u8 | (y << 4) as u8, (y >> 4) as u8);
            on_report(0x0CE6, &mut r, &mut edges, true, layer);
            ([r[1], r[2]], r[33] & 0x80 == 0, read_buttons(&r[8..]))
        };
        const REST: [u8; 2] = [130, 127];
        let fresh = || {
            crate::swipe::forget_fingers();
            forget();
        };
        crate::settings::reset();
        set(false, C);
        crate::settings::read_for_tests("haptics = on\r\nmap_finger = medium\r\nswipe_right = Circle\r\n");
        fresh();
        ran(5000);
        // The pause menu without the map.
        assert_eq!((0..40).map(|t| report(Some(200 + 10 * t), REST, 5)).filter(|r| (r.0, r.1) != (REST, true)).count(), 0);
        report(None, REST, 5);
        // The map: to the right, nothing up or down, and the finger is not passed on. The rest of the mod sees the same stick.
        map_is_open();
        for t in 0..60 {
            let ([x, y], finger, buttons) = report(Some(400 + 10 * t), REST, 5);
            assert!(!finger && buttons == 0, "{t}");
            if t > 5 {
                assert!(x > 160 && (127..=129).contains(&y), "{t}: {x} {y}");
                assert_eq!(left_stick(), [x, y]);
            }
        }
        assert!(moves());
        // Reports of another controller, and those that only the mod reads, are left alone.
        assert_eq!(report(None, REST, 6).0, REST);
        assert_eq!(report(Some(300), REST, 0), (REST, true, 0));
        // Lifted: it comes to rest soon.
        let mut last = [0; 2];
        for _ in 0..100 {
            map_is_open();
            last = report(None, REST, 5).0;
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(last, REST);
        // Two fingers: apart they pull R2, together L2, and nothing else in the report changes.
        for (way, to, bit) in [(1, 6, 0x08), (-1, 5, 0x04)] {
            fresh();
            let mut most = 0;
            for t in 0..60i32 {
                map_is_open();
                let mut r = vec![0u8; 64];
                (r[0], r[1], r[2], r[3], r[4], r[8]) = (1, REST[0], REST[1], 128, 128, 8);
                for (at, id, x) in [(33, 9u8, 700 - 5 * way * t), (37, 10, 1200 + 5 * way * t)] {
                    (r[at], r[at + 1], r[at + 2], r[at + 3]) = (id, x as u8, (x >> 8) as u8 | 0xC0, 0x21);
                }
                let mut was = r.clone();
                on_report(0x0CE6, &mut r, &mut Edges::default(), true, 5);
                (was[33], was[37], was[to], was[9]) = (0x89, 0x8A, r[to], if r[to] > 0 { bit } else { 0 });
                assert_eq!(r, was, "{way} {t}");
                most = most.max(r[to]);
                if t > 20 {
                    assert!(r[to] > 80 && for_triggers().1[usize::from(way > 0)] == r[to], "{way} {t}: {}", r[to]);
                }
            }
            assert_eq!(most, 255);
        }
        fresh();
        // The real stick takes precedence.
        map_is_open();
        for t in 0..20 {
            assert_eq!(report(Some(400 + 10 * t), [128, 20], 5).0, [128, 20]);
        }
        // The map is left while the finger slides on: no stick, and no swipe before it has been lifted.
        fresh();
        map_is_open();
        (0..20).for_each(|t| _ = report(Some(400 + 10 * t), REST, 5));
        ran(0);
        for t in 20..120 {
            assert_eq!(report(Some(400 + 10 * t), REST, 5), (REST, true, 0), "{t}");
        }
        report(None, REST, 5);
        assert!((0..120).map(|t| report(Some(400 + 10 * t), REST, 5)).any(|r| r.2 == B));
        // Off, or without the haptics that recognize the map: nothing happens.
        for ini in ["haptics = on\r\nmap_finger = off\r\n", "haptics = launcher's\r\nmap_finger = fast\r\n"] {
            crate::settings::read_for_tests(ini);
            fresh();
            ran(5000);
            map_is_open();
            assert_eq!((0..40).map(|t| report(Some(200 + 10 * t), REST, 5)).filter(|r| (r.0, r.1) != (REST, true)).count(), 0, "{ini}");
        }
        fresh();
        crate::RAN.store(0, Relaxed);
        crate::settings::reset();
        set(false, C);
        SEEN.store(0, Relaxed);
        SHOWN.store(0, Relaxed);
        PRESSED.store(0, Relaxed);
    }

    /// The phone under a finger (thumb.rs), from the report to what the launcher receives.
    #[test]
    fn in_the_phone_a_finger_presses_the_d_pad() {
        let mut edges = Edges::default();
        // A report with a finger `y` units down (None: lifted), the click of the touchpad, and the circle button.
        let mut report = |y: Option<i32>, click: bool, circle: bool| {
            let mut r = vec![0u8; 64];
            (r[0], r[8], r[10], r[33], r[37]) = (1, 8 | if circle { 0x40 } else { 0 }, if click { 2 } else { 0 }, if y.is_some() { 7 } else { 0x87 }, 0x80);
            let (x, y) = (900, y.unwrap_or(0));
            (r[34], r[35], r[36]) = (x as u8, (x >> 8) as u8 | (y << 4) as u8, (y >> 4) as u8);
            on_report(0x0CE6, &mut r, &mut edges, true, 5);
            std::thread::sleep(std::time::Duration::from_millis(1));
            (read_buttons(&r[8..]), r[33] & 0x80 == 0)
        };
        let fresh = || {
            crate::swipe::forget_fingers();
            crate::thumb::forget();
        };
        crate::settings::reset();
        set(false, (L1, DOWN));
        crate::settings::read_for_tests("phone_finger = on\r\nswipe_down = Circle\r\nswipe_length = short\r\n");
        fresh();
        // The phone is in the pocket: a swipe is a swipe, and a click is the game's.
        assert_eq!(report(None, true, false).0, TOUCH);
        assert!((0..60).map(|t| report(Some(200 + 10 * t), false, false)).any(|r| r.0 == B));
        (0..300).for_each(|_| _ = report(None, false, false));
        // It is in the hand: steps down, no swipe, and the launcher does not see the finger. The buttons of the player stay.
        crate::thumb::in_hand(true);
        report(None, false, false);
        let mut all = 0;
        for t in 0..200 {
            crate::thumb::in_hand(true);
            let (now, finger) = report(Some(200 + 3 * t), false, t > 150);
            assert!(!finger && now & !(DOWN | B) == 0 && (now & B != 0) == (t > 150), "{t}: {now:x}");
            all |= now;
        }
        assert_eq!(all, DOWN | B);
        assert!(crate::thumb::touches());
        // The click selects, and the title does not get it.
        let mut all = 0;
        for t in 0..150 {
            crate::thumb::in_hand(true);
            all |= report(Some(797), t < 60, false).0;
        }
        assert_eq!(all & !DOWN, A);
        // The phone is put away while the finger slides on: no more steps, and no swipe before it has been lifted.
        crate::thumb::in_hand(false);
        assert!((0..70).map(|t| report(Some(200 + 10 * t), false, false)).all(|r| r == (0, true)));
        report(None, false, false);
        assert!((0..60).map(|t| report(Some(200 + 10 * t), false, false)).any(|r| r.0 == B));
        (0..300).for_each(|_| _ = report(None, false, false));
        // Without the option nothing of this happens.
        crate::settings::read_for_tests("phone_finger = off\r\nswipe_down = off\r\n");
        fresh();
        crate::thumb::in_hand(true);
        assert!((0..100).map(|t| report(Some(200 + 6 * t), t > 50, false)).enumerate().all(|(t, r)| r == (if t > 50 { TOUCH } else { 0 }, true)));
        fresh();
        crate::settings::reset();
        set(false, C);
        SEEN.store(0, Relaxed);
        SHOWN.store(0, Relaxed);
        PRESSED.store(0, Relaxed);
    }

    #[test]
    fn dualsense_reports_are_read_and_cleaned() {
        set(true, C);
        for (id, len, at) in [(0x01u8, 64usize, 8usize), (0x31, 78, 9)] {
            let mut r = vec![0xAAu8; len];
            r[0] = id;
            r[at] = 0x20 | 0x80 | 3; // cross, triangle, right and down
            r[at + 1] = 0x02; // R1
            r[at + 2] = 0;
            let before = r.clone();
            assert_eq!(read_buttons(&r[at..]), A | Y | RIGHT | DOWN | R1);
            on_report(0x0DF2, &mut r, &mut Edges::default(), true, 1);
            assert_eq!((r[at], r[at + 1]), (8, 0), "only the menu's buttons go");
            assert!(r.iter().zip(&before).enumerate().all(|(i, (a, b))| i == at || i == at + 1 || a == b));
        }
        set(false, C);
        let mut r = vec![0u8; 64];
        r[0] = 1;
        r[8] = 0x40 | 6;
        let before = r.clone();
        on_report(0x0CE6, &mut r, &mut Edges::default(), true, 1);
        assert_eq!(r, before, "closed: the report is not touched");
        // A combination of other buttons is kept back as well.
        set(false, (L1, TOUCH));
        let mut e = Edges::default();
        (r[8], r[9], r[10]) = (8, 0x01, 0);
        on_report(0x0CE6, &mut r, &mut e, true, 1);
        (r[9], r[10]) = (0x01, 0x03);
        on_report(0x0CE6, &mut r, &mut e, true, 1);
        assert_eq!((r[8], r[9], r[10]), (8, 0x01, 0x01));
        assert_eq!(buttons_at(0x0CE6, &[0x02; 64]), None);
        assert_eq!(buttons_at(0x0CE6, &[0x31, 0]), None);
        // The state of the trigger effects in the report (USB: bytes 42, 43 and 48; one further over Bluetooth): R2 is
        // pressed against a resistance, L2 plays a vibration.
        for (id, len, more) in [(0x01u8, 64usize, 0), (0x31, 78, 1)] {
            let mut r = vec![0u8; len];
            (r[0], r[42 + more], r[43 + more], r[48 + more]) = (id, 0x19, 0x20, 0x31);
            on_report(0x0DF2, &mut r, &mut Edges::default(), true, 1);
            assert_eq!((plays(5000), plays_raw()), (Some([(3, 2), (1, 1)]), 0x20_1931));
        }
    }
}
