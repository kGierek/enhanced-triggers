//! The pad for the menu.
//!
//! Xbox pads (and any pad a layer reads through SDL) come from ViceHook. VODKA
//! and others read PlayStation pads themselves, over HID, where ViceHook does not
//! see them: for those, the reports the layer has just read are looked at as they
//! come in (through its own imports of `ReadFile` and `GetOverlappedResultEx` or
//! `GetOverlappedResult`), and
//! while the menu has the pad its buttons are taken out of them.

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};

use crate::loader::{import, redirect};
use crate::vh::Pad;
use windows_sys::Win32::Devices::HumanInterfaceDevice::{HIDD_ATTRIBUTES, HidD_GetAttributes};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::IO::OVERLAPPED;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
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
pub(crate) const NAV: u32 = UP | DOWN | LEFT | RIGHT | A | B | X;
/// The combination that opens and closes the menu, as one press.
pub(crate) const TOGGLE: u32 = 1 << 31;

/// What is held and what is pressed to open the menu (high and low half).
static COMBO: AtomicU64 = AtomicU64::new(0);
/// The menu is open: its buttons are kept from the game.
static OPEN: AtomicBool = AtomicBool::new(false);
/// Presses seen on a PlayStation pad since the menu last looked.
static PRESSED: AtomicU32 = AtomicU32::new(0);
/// For the triggers: L1 held, L2 pressed to its end.
static L1_HELD: AtomicBool = AtomicBool::new(false);
static PULLS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
/// When `PULLS` were last read from the pad (ms; 0: never).
static PULLS_AT: AtomicU64 = AtomicU64::new(0);
static L2_AT_END: AtomicBool = AtomicBool::new(false);
static HELD: AtomicU32 = AtomicU32::new(0);
/// What of it the menu keeps from the game (see [`Edges`]).
static KEPT: AtomicU32 = AtomicU32::new(0);
/// When a PlayStation pad last reported (ms since start).
static SEEN: AtomicU64 = AtomicU64::new(0);
/// When the layer's own read last showed a PlayStation pad (ms).
static LAYER_AT: AtomicU64 = AtomicU64::new(0);
/// The buttons of the reports the mod reads itself.
static OWN_EDGES: std::sync::Mutex<Edges> = std::sync::Mutex::new(Edges { last: 0, hold_back: 0 });

/// The layer's own reads have shown a PlayStation pad within `ms`.
pub(crate) fn layer_reads(ms: u64) -> bool {
    unsafe { GetTickCount64() }.saturating_sub(LAYER_AT.load(Relaxed)) < ms
}

/// How far L2 and R2 are pressed was read from the pad within `ms` (by the layer's
/// reads or the mod's own): else what [`for_triggers`] tells is old.
pub(crate) fn pulls_fresh(ms: u64) -> bool {
    let at = PULLS_AT.load(Relaxed);
    at != 0 && unsafe { GetTickCount64() }.saturating_sub(at) < ms
}

/// A report the mod has read itself, from its own handle to the pad (out.rs): taken only
/// while the layer's reads show none. What the menu keeps from the game is not
/// taken out of what the game reads.
pub(crate) fn own_report(pid: u16, report: &mut [u8]) {
    if !matches!(report.first(), Some(0x01 | 0x11 | 0x31)) || layer_reads(500) {
        return;
    }
    // After a while without (the layer's reads took them), held buttons are no new presses.
    static OWN_AT: AtomicU64 = AtomicU64::new(0);
    let now = unsafe { GetTickCount64() };
    let mut edges = OWN_EDGES.lock().unwrap_or_else(|e| e.into_inner());
    if now.saturating_sub(OWN_AT.swap(now, Relaxed)) > 500 {
        edges.last = read_buttons_of(pid, report).unwrap_or(0);
        edges.hold_back = 0;
    }
    on_report(pid, report, &mut edges);
}

/// One pad's buttons turned into presses, the combination included.
#[derive(Clone, Copy, Default)]
struct Edges {
    last: u32,
    /// Kept from the game until let go.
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
            self.hold_back |= now & NAV;
        }
        (pressed, self.hold_back)
    }
}

/// What the menu should know before each of its frames.
pub(crate) fn set(open: bool, (hold, press): (u32, u32)) {
    OPEN.store(open, Relaxed);
    COMBO.store(u64::from(hold) << 32 | u64::from(press), Relaxed);
}

/// L1 is held; L2 is at its end; how far L2 and R2 are pressed.
/// When cross, square or triangle was last pressed on a PlayStation pad (ms).
static FACE_AT: AtomicU64 = AtomicU64::new(0);
/// Which of them: cross, square or triangle.
static FACE: AtomicU32 = AtomicU32::new(0);

/// When cross, square or triangle was last pressed, and which.
pub(crate) fn face_pressed() -> (u64, u32) {
    (FACE_AT.load(Relaxed), FACE.load(Relaxed))
}

pub(crate) fn for_triggers() -> (bool, bool, [u8; 2]) {
    (L1_HELD.load(Relaxed), L2_AT_END.load(Relaxed), [0, 1].map(|i| PULLS[i].load(Relaxed) as u8))
}

/// The buttons of the PlayStation pad held now.
pub(crate) fn held() -> u32 {
    HELD.load(Relaxed)
}

fn combo() -> (u32, u32) {
    let both = COMBO.load(Relaxed);
    ((both >> 32) as u32, both as u32)
}

/// The buttons held on ViceHook's pad; a trigger from a quarter of its way on.
fn buttons_of(pad: &Pad) -> u32 {
    const XINPUT: [(u32, u32); 14] = [
        (1, UP), (2, DOWN), (4, LEFT), (8, RIGHT), (0x1000, A), (0x2000, B), (0x4000, X), (0x8000, Y), (0x100, L1), (0x200, R1),
        (0x40, L3), (0x80, R3), (0x20, SHARE), (0x10, OPTIONS),
    ];
    let x = u32::from(pad.buttons);
    let now = XINPUT.iter().filter(|&&(bit, _)| x & bit != 0).fold(0, |all, &(_, to)| all | to);
    pad.triggers.into_iter().zip([L2, R2]).filter(|&(pulled, _)| pulled > PULLED).fold(now, |all, (_, bit)| all | bit)
}

/// A trigger of ViceHook's pad pulled further than this (of 255) is held.
const PULLED: u8 = 64;
/// While ViceHook is not asked every frame, it is looked this often (ms).
const LOOK: u64 = 1000;
/// So many frames in a row make another pad beside the PlayStation one certain: what
/// both show of the same pad is never that far apart.
const SURE: u8 = 4;
/// That long after it was last played with it is asked about every frame (ms).
const BESIDE: u64 = 60_000;

/// What a PlayStation pad's own reports tell, while they come.
#[derive(Clone, Copy, Default)]
struct Own {
    held: u32,
    /// What the menu keeps from the game.
    kept: u32,
    /// How far L2 and R2 are pressed, where its reports say it.
    pulls: Option<[u8; 2]>,
}

/// The pads ViceHook tells of: Xbox pads, and those a layer reads through SDL.
///
/// VISE's ViceHook takes 0.2 ms to answer (four places for Xbox pads, then SDL's pads),
/// about a hundredth of a frame. So it is asked every frame only while one of those is
/// the pad played with; once a second while there is none, and while a PlayStation pad's
/// own reports tell its buttons (they are the same pad's in SDL, or another's beside it).
struct Others {
    edges: Edges,
    /// When it was last asked (ms), and whether that was in the frame before.
    at: u64,
    before: bool,
    /// It had no pad then.
    none: bool,
    /// Frames in a row with something pressed there that is not on the PlayStation pad.
    strange: u8,
    /// Another pad is played with beside that one: asked every frame until then (ms).
    until: u64,
}

impl Others {
    const fn new() -> Self {
        Self { edges: Edges { last: 0, hold_back: 0 }, at: 0, before: false, none: true, strange: 0, until: 0 }
    }

    /// One frame of the script: the presses, the buttons held, and whether the d-pad, A
    /// and B are to be kept from the game. `own`: the PlayStation pad's reports' part.
    fn frame(&mut self, ms: u64, own: Option<Own>, open: bool, combo: (u32, u32), ask: impl FnOnce() -> Option<Pad>) -> (u32, u32, bool) {
        let every = if own.is_some() { ms < self.until } else { !self.none };
        let due = every || self.strange > 0 || ms.saturating_sub(self.at) >= LOOK;
        let before = std::mem::replace(&mut self.before, due);
        let (mut pressed, mut held, mut block) = (0, 0, false);
        if due {
            let pad = ask();
            (self.at, self.none) = (ms, pad.is_none());
            let now = pad.as_ref().map_or(0, buttons_of);
            if !before {
                // Not asked in the frame before: what is held by now is no new press.
                self.edges = Edges { last: now, hold_back: 0 };
            }
            let (new, hold_back) = self.edges.step(now, open, combo);
            if every {
                // ViceHook cannot keep X from the game, so on those pads it is not the menu's.
                (pressed, held, block) = (new & !X, now, hold_back != 0);
            }
            let strange = own.zip(pad).is_some_and(|(own, pad)| {
                // The triggers by how far they are: the two do not call them held alike.
                let pulled = |pulls: [u8; 2]| (0..2).any(|i| pad.triggers[i] > PULLED && pulls[i] < PULLED / 4);
                now & !(own.held | L2 | R2) != 0 || own.pulls.is_some_and(pulled)
            });
            self.strange = if strange { (self.strange + 1).min(SURE) } else { 0 };
            if self.strange == SURE {
                self.until = ms + BESIDE;
            }
        }
        // Where the layer has that pad through SDL, nothing can be taken out of its reads.
        block |= !self.none && own.is_some_and(|own| own.kept != 0);
        (pressed, held, block)
    }
}

/// The presses since the last call and the buttons held now, all pads together.
/// Script thread only.
pub(crate) fn poll(api: &crate::vh::Api) -> (u32, u32) {
    // Not thread-local: the script is a fiber and can move between threads.
    static OTHERS: std::sync::Mutex<Others> = std::sync::Mutex::new(Others::new());
    let ms = unsafe { GetTickCount64() };
    let own = (ms.saturating_sub(SEEN.load(Relaxed)) < 500).then(|| Own {
        held: HELD.load(Relaxed),
        kept: KEPT.load(Relaxed),
        pulls: pulls_fresh(500).then(|| for_triggers().2),
    });
    let (pressed, held, block) =
        OTHERS.lock().unwrap_or_else(|e| e.into_inner()).frame(ms, own, OPEN.load(Relaxed), combo(), || api.pad());
    if block {
        api.block_pad();
    }
    (pressed | PRESSED.swap(0, Relaxed), held | own.map_or(0, |own| own.held))
}

// ---- PlayStation pads ------------------------------------------------------

/// Where the three button bytes are in a report of `got` bytes from product `pid`.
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

/// The other buttons: the byte, its bit, and ours.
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

/// Takes `keep` out of the button bytes.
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

fn on_report(pid: u16, report: &mut [u8], edges: &mut Edges) {
    let Some(at) = buttons_at(pid, report) else { return };
    // The full reports have L2 three bytes before the buttons.
    let pull = (matches!(pid, 0x0CE6 | 0x0DF2) && at >= 8).then(|| report[at - 3]);
    if matches!(pid, 0x0CE6 | 0x0DF2) && at >= 8 {
        PULLS[0].store(u32::from(report[at - 3]), Relaxed);
        PULLS[1].store(u32::from(report[at - 2]), Relaxed);
        PULLS_AT.store(unsafe { GetTickCount64() }, Relaxed);
        crate::fishing::stick(report[at - 5], report[at - 4]);
    }
    let b = &mut report[at..at + 3];
    let now = read_buttons(b);
    let (pressed, keep) = edges.step(now, OPEN.load(Relaxed), combo());
    if pressed != 0 {
        PRESSED.fetch_or(pressed, Relaxed);
    }
    if pressed & (A | X | Y) != 0 && pressed & TOGGLE == 0 {
        FACE.store(pressed & (A | X | Y), Relaxed);
        FACE_AT.store(unsafe { GetTickCount64() }, Relaxed);
    }
    HELD.store(now, Relaxed);
    KEPT.store(keep, Relaxed);
    L1_HELD.store(now & L1 != 0, Relaxed);
    // L2's travel, with a gap so that it does not flicker at the edge.
    match pull {
        Some(235..) => L2_AT_END.store(true, Relaxed),
        Some(..217) => L2_AT_END.store(false, Relaxed),
        _ => {}
    }
    SEEN.store(unsafe { GetTickCount64() }, Relaxed);
    if keep != 0 {
        take_out(b, keep);
    }
}

/// The read a thread has started last, if it could be a pad's.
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
    /// The handle asked about last and its product (0: not a PlayStation pad).
    static DEVICE: Cell<(HANDLE, u16)> = const { Cell::new((std::ptr::null_mut(), 0)) };
    static EDGES: Cell<Edges> = const { Cell::new(Edges { last: 0, hold_back: 0 }) };
}

type ReadFileFn = unsafe extern "system" fn(HANDLE, *mut u8, u32, *mut u32, *mut OVERLAPPED) -> i32;
type ResultFn = unsafe extern "system" fn(HANDLE, *const OVERLAPPED, *mut u32, u32, i32) -> i32;
static READ_FILE: AtomicUsize = AtomicUsize::new(0);
static RESULT: AtomicUsize = AtomicUsize::new(0);
type PlainFn = unsafe extern "system" fn(HANDLE, *const OVERLAPPED, *mut u32, i32) -> i32;
static PLAIN: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn read_file(handle: HANDLE, buffer: *mut u8, len: u32, got: *mut u32, overlapped: *mut OVERLAPPED) -> i32 {
    let _inside = crate::unload::Inside::enter();
    let _timed = crate::cost::Timed::start(crate::cost::Site::Read);
    // Only note it: this is every file the layer reads.
    if !overlapped.is_null() && (64..=1024).contains(&len) && !crate::unload::gone() {
        READ.set(Read { handle, buffer, len, overlapped });
    }
    unsafe { std::mem::transmute::<usize, ReadFileFn>(READ_FILE.load(Acquire))(handle, buffer, len, got, overlapped) }
}

unsafe extern "system" fn result(handle: HANDLE, overlapped: *const OVERLAPPED, got: *mut u32, ms: u32, alertable: i32) -> i32 {
    let _inside = crate::unload::Inside::enter();
    let done = unsafe { std::mem::transmute::<usize, ResultFn>(RESULT.load(Acquire))(handle, overlapped, got, ms, alertable) };
    if crate::unload::gone() { done } else { unsafe { ended(done, handle, overlapped, got) } }
}

unsafe extern "system" fn plain(handle: HANDLE, overlapped: *const OVERLAPPED, got: *mut u32, wait: i32) -> i32 {
    let _inside = crate::unload::Inside::enter();
    let done = unsafe { std::mem::transmute::<usize, PlainFn>(PLAIN.load(Acquire))(handle, overlapped, got, wait) };
    if crate::unload::gone() { done } else { unsafe { ended(done, handle, overlapped, got) } }
}

/// A read has been asked about; `done` is the answer, and is returned.
///
/// # Safety
/// The arguments and the answer of the real function, on its thread.
unsafe fn ended(done: i32, handle: HANDLE, overlapped: *const OVERLAPPED, got: *mut u32) -> i32 {
    // On a failure nothing is touched: the caller asks for the last error next.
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
        // After a while without (the mod's own reads took them), held buttons are no new presses.
        let gap = now.saturating_sub(LAYER_AT.swap(now, Relaxed)) > 500;
        // SAFETY: the caller's open handle.
        unsafe { crate::out::seen(handle, pid, report) };
        let mut edges = EDGES.get();
        if gap {
            edges = Edges { last: read_buttons_of(pid, report).unwrap_or(0), hold_back: 0 };
        }
        on_report(pid, report, &mut edges);
        EDGES.set(edges);
    }
    done
}

/// Points the running program's imports of the functions here. Without
/// them (another layer) PlayStation pads are left to ViceHook.
pub(crate) fn install() -> bool {
    static DONE: OnceLock<bool> = OnceLock::new();
    *DONE.get_or_init(|| {
        let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
        // SAFETY: the running program; each stand-in has its function's signature,
        // and this module stays while a slot leads to it (see unload.rs).
        unsafe {
            let Some(read) = import(exe, b"ReadFile") else { return false };
            let (timed, untimed) = (import(exe, b"GetOverlappedResultEx"), import(exe, b"GetOverlappedResult"));
            if timed.is_none() && untimed.is_none() {
                return false;
            }
            redirect(read, read_file as *const () as usize, &READ_FILE)
                && timed.is_none_or(|at| redirect(at, result as *const () as usize, &RESULT))
                && untimed.is_none_or(|at| redirect(at, plain as *const () as usize, &PLAIN))
        }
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
        assert_eq!(e.step(R1 | LEFT, true, C), (0, LEFT), "held: once");
        assert_eq!(e.step(0, true, C), (0, 0));
        assert_eq!(e.step(B, true, C), (B, B));
        assert_eq!(e.step(B, false, C), (0, B), "closed with B still down: B stays back");
        assert_eq!(e.step(0, false, C), (0, 0));
        assert_eq!(e.step(B, false, C), (B, 0), "then it is the game's again");
        assert_eq!(e.step(TOUCH, false, (0, TOUCH)), (TOGGLE, TOUCH), "one button alone");
        assert_eq!(e.step(0, false, (0, TOUCH)), (0, 0));
        assert_eq!(e.step(R1 | LEFT, false, (0, 0)).0 & TOGGLE, 0, "off");
    }

    /// Frames of 30 ms through [`Others`], and how often ViceHook was asked.
    struct Run {
        o: Others,
        ms: u64,
        asked: usize,
    }

    impl Run {
        fn new() -> Self {
            Run { o: Others::new(), ms: 100_000, asked: 0 }
        }
        fn frame(&mut self, own: Option<Own>, pad: Option<Pad>) -> (u32, u32, bool) {
            self.ms += 30;
            let asked = &mut self.asked;
            self.o.frame(self.ms, own, false, C, || {
                *asked += 1;
                pad
            })
        }
        /// So many frames alike; how often it was asked, and the presses.
        fn frames(&mut self, n: usize, own: Option<Own>, pad: Option<Pad>) -> (usize, u32) {
            let from = self.asked;
            let pressed = (0..n).fold(0, |all, _| all | self.frame(own, pad).0);
            (self.asked - from, pressed)
        }
    }

    fn xbox(buttons: u16) -> Option<Pad> {
        Some(Pad { buttons, ..Pad::default() })
    }

    const fn own(held: u32) -> Option<Own> {
        Some(Own { held, kept: 0, pulls: Some([0; 2]) })
    }

    const RB: u16 = 0x200;
    const PAD_LEFT: u16 = 4;

    #[test]
    fn an_xbox_pad_is_asked_about_every_frame() {
        let mut r = Run::new();
        assert_eq!(r.frame(None, xbox(RB)), (0, 0, false), "held as it is found: no press");
        assert_eq!(r.frame(None, xbox(RB)), (0, R1, false));
        assert_eq!(r.frame(None, xbox(RB | PAD_LEFT)), (TOGGLE, R1 | LEFT, true), "the combination, kept back");
        assert_eq!(r.frame(None, xbox(PAD_LEFT)), (0, LEFT, true));
        assert_eq!(r.frame(None, xbox(0)), (0, 0, false));
        assert_eq!(r.frame(None, xbox(0x4000)), (0, X, false), "X is not the menu's");
        assert_eq!(r.asked, 6);
        assert_eq!(r.frames(100, None, xbox(0)), (100, 0));
    }

    #[test]
    fn without_a_pad_it_is_asked_once_a_second() {
        let mut r = Run::new();
        let (asked, pressed) = r.frames(1000, None, None);
        assert!((29..=31).contains(&asked) && pressed == 0, "{asked} in 30 s");
        // Plugged in: found within a second, then every frame.
        assert_eq!(r.frames(35, None, xbox(RB)).1, 0);
        assert_eq!(r.frame(None, xbox(RB | PAD_LEFT)).0, TOGGLE);
        assert_eq!(r.frames(50, None, xbox(0)), (50, 0));
        // And gone again.
        assert!(r.frames(1000, None, None).0 <= 31);
    }

    /// The DualSense as VISE sees it through SDL, a frame behind its own reports.
    #[test]
    fn a_playstation_pad_told_by_its_reports_is_not_asked_about() {
        let mut r = Run::new();
        let mut late = xbox(0);
        for i in 0..1000u32 {
            let (held, buttons) = match i % 7 {
                0 | 1 => (R1, RB),
                2 | 3 => (R1 | LEFT, RB | PAD_LEFT),
                _ => (0, 0),
            };
            let pulls = [(i % 200) as u8, (i * 3 % 256) as u8];
            // Its own reports call a trigger held sooner or later than ViceHook's.
            let own = Own { held: held | if i % 2 == 0 { L2 | R2 } else { 0 }, kept: 0, pulls: Some(pulls) };
            let (pressed, held, block) = r.frame(Some(own), late);
            assert_eq!((pressed, held, block), (0, 0, false), "{i}: its reports tell it, not ViceHook");
            late = Some(Pad { buttons, triggers: pulls, ..Pad::default() });
        }
        assert!(r.asked < 100, "{} in 30 s", r.asked);
        let mut r = Run::new();
        assert!(r.frames(1000, own(R1), xbox(RB)).0 <= 31, "held alike: once a second");
        // What the menu keeps from the game is kept, while ViceHook has a pad.
        let kept = Some(Own { kept: B, ..own(B).unwrap() });
        assert_eq!(r.frame(kept, xbox(0x2000)), (0, 0, true));
        assert_eq!(r.frame(own(0), xbox(0)), (0, 0, false));
        let mut r = Run::new();
        assert_eq!(r.frame(kept, None), (0, 0, false), "it has none: nothing of its to keep");
    }

    #[test]
    fn its_reports_stopped_vicehook_is_asked_again() {
        let mut r = Run::new();
        r.frames(100, own(R1 | LEFT), xbox(RB | PAD_LEFT));
        assert_eq!(r.frame(None, xbox(RB | PAD_LEFT)).0, 0, "held already: not the combination again");
        assert_eq!(r.frame(None, xbox(RB)).0, 0);
        assert_eq!(r.frame(None, xbox(RB | PAD_LEFT)).0, TOGGLE);
    }

    #[test]
    fn another_pad_beside_a_playstation_one_works_the_menu() {
        let mut r = Run::new();
        r.frames(100, own(0), xbox(0));
        // RB held on it for a little over a second, then left.
        assert_eq!(r.frames(38, own(0), xbox(RB)).1, 0);
        assert_eq!(r.frame(own(0), xbox(RB | PAD_LEFT)), (TOGGLE, R1 | LEFT, true));
        // Every frame for a minute after it was last used, then once a second.
        let (asked, _) = r.frames(1990, own(0), xbox(0));
        assert_eq!(asked, 1990);
        assert!(r.frames(1000, own(0), xbox(0)).0 <= 45);
        // Driving with it: its trigger, the PlayStation pad's not pulled.
        let gas = Some(Pad { triggers: [0, 200], ..Pad::default() });
        r.frames(40, own(0), gas);
        assert_eq!(r.frames(100, own(0), gas).0, 100);
        // One frame of difference is not another pad.
        let mut r = Run::new();
        for _ in 0..300 {
            r.frame(own(0), xbox(RB));
            r.frame(own(0), xbox(0));
            r.frame(own(0), xbox(0));
        }
        assert!(r.asked < 100, "{}", r.asked);
    }

    /// Through [`poll`] itself, with a ViceHook that counts.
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
        // Another test may have found no pad just now: then the next look is in a second.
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
        on_report(0x0CE6, &mut r, &mut e);
        for _ in 0..50 {
            assert_eq!(poll(&api).1, R1);
        }
        assert!(ASKED.swap(0, Relaxed) <= 1, "the reports come");
        PRESSED.store(0, Relaxed);
        // The combination on the pad: told once, by its report.
        (r[8], r[9]) = (6, 0x02);
        on_report(0x0CE6, &mut r, &mut e);
        assert_eq!(poll(&api), (TOGGLE, R1 | LEFT));
        assert_eq!(poll(&api), (0, R1 | LEFT));
        (r[8], r[9]) = (8, 0);
        on_report(0x0CE6, &mut r, &mut e);
        assert_eq!(poll(&api), (0, 0));
        SEEN.store(0, Relaxed);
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
            on_report(0x0DF2, &mut r, &mut Edges::default());
            assert_eq!((r[at], r[at + 1]), (0x80 | 8, 0x02), "only the menu's buttons go");
            assert!(r.iter().zip(&before).enumerate().all(|(i, (a, b))| i == at || a == b));
        }
        set(false, C);
        let mut r = vec![0u8; 64];
        r[0] = 1;
        r[8] = 0x40 | 6;
        let before = r.clone();
        on_report(0x0CE6, &mut r, &mut Edges::default());
        assert_eq!(r, before, "closed: the report is not touched");
        // A combination of other buttons is kept back too.
        set(false, (L1, TOUCH));
        let mut e = Edges::default();
        (r[8], r[9], r[10]) = (8, 0x01, 0);
        on_report(0x0CE6, &mut r, &mut e);
        (r[9], r[10]) = (0x01, 0x03);
        on_report(0x0CE6, &mut r, &mut e);
        assert_eq!((r[8], r[9], r[10]), (8, 0x01, 0x01));
        assert_eq!(buttons_at(0x0CE6, &[0x02; 64]), None);
        assert_eq!(buttons_at(0x0CE6, &[0x31, 0]), None);
    }
}
