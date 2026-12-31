//! Swipes on the touchpad of the DualSense (Touchpad page of the menu): one finger that moves quickly and far enough in
//! one direction performs the action assigned to that direction.
//!
//! The game has no support for swipes. The buttons are inserted into the report that the layer has just read (pad.rs),
//! as the menu removes its own buttons from it. This works only if the layer reads the controller through the import
//! that this mod hooks. The finger is removed from the report, as a layer may have swipes of its own and would react to
//! it, too. Keys and the mod Berserk do not depend on the layer.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::pad::{A, B, DOWN, L1, L2, L3, LEFT, OPTIONS, R1, R2, R3, RIGHT, SHARE, TOUCH, UP, X, Y};
use crate::vh::Api;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Dir {
    Up,
    Down,
    Left,
    Right,
}

impl Dir {
    pub(crate) const ALL: [Dir; 4] = [Dir::Up, Dir::Down, Dir::Left, Dir::Right];
}

/// The action performed by a swipe.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Act {
    Off,
    /// Buttons of the controller: `press`, or `press` while `hold` is held.
    Pad { hold: u32, press: u32 },
    /// A key, by its virtual-key code.
    Key(u32),
    /// The mod Berserk: berserk on or off; and its fire rate, the next or the previous one.
    Berserk,
    Faster,
    Slower,
}

const fn button(press: u32) -> Act {
    Act::Pad { hold: 0, press }
}

/// The actions that the menu offers for each direction; the ini also accepts other buttons and keys (see [`act`]). The
/// two combinations are those of the game's guides.
pub(crate) const OFFERED: [(&str, Act); 21] = [
    ("off", Act::Off),
    ("Berserk: on/off", Act::Berserk),
    ("Berserk: next fire rate", Act::Faster),
    ("Berserk: previous fire rate", Act::Slower),
    ("switch character", Act::Pad { hold: RIGHT, press: R1 }),
    ("Focus", button(L3 | R3)),
    ("D-pad up", button(UP)),
    ("D-pad down", button(DOWN)),
    ("D-pad left", button(LEFT)),
    ("D-pad right", button(RIGHT)),
    ("Square", button(X)),
    ("Triangle", button(Y)),
    ("Circle", button(B)),
    ("Cross", button(A)),
    ("L1", button(L1)),
    ("R1", button(R1)),
    ("L3", button(L3)),
    ("R3", button(R3)),
    ("Touchpad", button(TOUCH)),
    ("Create", button(SHARE)),
    ("Options", button(OPTIONS)),
];

/// Distance that a finger has to cover, by the choices of `swipe_length`. The touchpad is 1920 wide and 1080 high.
pub(crate) const FAR: [i32; 3] = [240, 360, 540];
/// Time within which it has to cover that distance (ms).
const QUICK: u64 = 500;
/// Minimum time for which the button of a swipe is down (ms): two frames at 20 FPS.
const TAP: u64 = 100;
/// How much earlier the held button of a combination is pressed (ms). One or two frames are enough in general, but the
/// d-pad and L1 open an interface element once they are held, which takes longer: with 400 ms, some swipes do not
/// switch the character.
const LEAD: u64 = 100;
const LEAD_OPENS: u64 = 600;
/// Time between two presses (ms), so that the game detects the release of the button.
const GAP: u64 = 60;
/// After this time without a report (ms), the current swipe is discarded.
const LOST: u64 = 500;

// ---- Actions by name -------------------------------------------------------

/// The action for `name`: one of [`OFFERED`]; buttons as in `menu_pad` (the last one is pressed while the others are
/// held, except L3 and R3, which are pressed together); or a key, such as `key F8`.
fn act(name: &str) -> Option<Act> {
    let name = name.trim();
    if let Some(&(_, act)) = OFFERED.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
        return Some(act);
    }
    if name.get(..4).is_some_and(|k| k.eq_ignore_ascii_case("key ")) {
        return crate::inputs::code_of(&name[4..]).filter(|&vk| vk != 0).map(Act::Key);
    }
    let mut bits = Vec::new();
    for part in name.split('+') {
        let part = part.trim();
        let part = if part.get(..6).is_some_and(|d| d.eq_ignore_ascii_case("d-pad ")) { &part[6..] } else { part };
        bits.push(crate::inputs::button(part)?);
    }
    let press = bits.pop()?;
    let hold = bits.iter().fold(0, |all, b| all | b);
    let twice = hold.count_ones() as usize != bits.len() || hold & press != 0;
    Some(if twice || bits.len() > 3 {
        return None;
    } else if hold | press == L3 | R3 {
        button(L3 | R3)
    } else {
        Act::Pad { hold, press }
    })
}

/// The name of buttons that are pressed together, in the format of [`act`]. `last`: those that were pressed last.
pub(crate) fn name_of(all: u32, last: u32) -> String {
    // Order of buttons that were pressed at the same time: those that are usually held come first.
    const FIRST: [u32; 17] = [L1, R1, L2, R2, L3, R3, UP, DOWN, LEFT, RIGHT, SHARE, OPTIONS, TOUCH, X, Y, B, A];
    let of = |of: u32| FIRST.into_iter().filter(move |b| of & b != 0);
    let named = |b: u32| format!("{}{}", if b & (UP | DOWN | LEFT | RIGHT) != 0 { "D-pad " } else { "" }, crate::inputs::button_name(b));
    let names: Vec<String> = of(all & !last).chain(of(last)).map(named).collect();
    names.join(" + ").replace("D-pad Up", "D-pad up").replace("D-pad Down", "D-pad down").replace("D-pad Left", "D-pad left").replace("D-pad Right", "D-pad right")
}

/// The action from the ini for each direction, if the menu does not offer it: its name and the action.
static OWN: Mutex<[String; 4]> = Mutex::new([const { String::new() }; 4]);
static OWN_ACTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

impl Act {
    /// Whether the action requires the mod Berserk.
    pub(crate) fn is_berserks(self) -> bool {
        matches!(self, Act::Berserk | Act::Faster | Act::Slower)
    }

    /// The action as a single number, so that the thread that reads the controller does not wait for a lock.
    fn pack(self) -> u64 {
        match self {
            Act::Off => 0,
            Act::Pad { hold, press } => 1 << 60 | u64::from(hold) << 24 | u64::from(press),
            Act::Key(vk) => 2 << 60 | u64::from(vk),
            Act::Berserk => 3 << 60,
            Act::Faster => 4 << 60,
            Act::Slower => 5 << 60,
        }
    }

    fn unpack(v: u64) -> Act {
        match v >> 60 {
            1 => Act::Pad { hold: (v >> 24 & 0xFF_FFFF) as u32, press: (v & 0xFF_FFFF) as u32 },
            2 => Act::Key(v as u32),
            3 => Act::Berserk,
            4 => Act::Faster,
            5 => Act::Slower,
            _ => Act::Off,
        }
    }
}

/// The action from the ini for `dir`, if the menu does not offer it; [`Act::Off`]: there is none.
pub(crate) fn own(dir: Dir) -> Act {
    Act::unpack(OWN_ACTS[dir as usize].load(Relaxed))
}

pub(crate) fn own_name(dir: Dir) -> String {
    OWN.lock().unwrap_or_else(|e| e.into_inner())[dir as usize].clone()
}

/// Tests only: resets the actions to those without an ini.
#[cfg(test)]
pub(crate) fn forget_own() {
    OWN.lock().unwrap().iter_mut().for_each(String::clear);
    OWN_ACTS.iter().for_each(|a| a.store(0, Relaxed));
}

/// Tests only: resets the state to that before the first report.
#[cfg(test)]
pub(crate) fn forget_fingers() {
    *SWIPES.lock().unwrap() = Swipes::new();
    *TOLD.lock().unwrap() = [None; 8];
    *SLIDE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    [&ASKED_AT, &POINT].iter().for_each(|v| v.store(0, Relaxed));
}

/// Index of the choice for `name` in the ini: one that the menu offers, or the one after those, for which the action is
/// stored as the one from the ini for `dir`. None: `name` is not valid.
pub(crate) fn by_name(dir: Dir, name: &str) -> Option<usize> {
    let does = act(name)?;
    if let Some(i) = OFFERED.iter().position(|o| o.1 == does) {
        return Some(i);
    }
    OWN.lock().unwrap_or_else(|e| e.into_inner())[dir as usize] = name.trim().to_owned();
    OWN_ACTS[dir as usize].store(does.pack(), Relaxed);
    Some(OFFERED.len())
}

// ---- Finger ----------------------------------------------------------------

/// A finger on the touchpad: the number of the touch, which changes each time it touches down, and its position from
/// the top left corner.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Finger {
    pub(crate) id: u8,
    pub(crate) x: i32,
    pub(crate) y: i32,
}

/// Offset of the two fingers in a report, from its first button byte on: four bytes each (layout as in
/// hid-playstation.c of Linux). The top bit of the first byte is set if there is no finger.
pub(crate) const FINGERS: usize = 25;
const AWAY: u8 = 0x80;

pub(crate) fn finger(b: &[u8]) -> Option<Finger> {
    let [id, x, both, y] = [0, 1, 2, 3].map(|i| i32::from(b[i]));
    (id & i32::from(AWAY) == 0).then_some(Finger { id: id as u8, x: x | (both & 15) << 8, y: both >> 4 | y << 4 })
}

/// Removes both fingers from a complete report. `at`: offset of its buttons.
pub(crate) fn hide(report: &mut [u8], at: usize) {
    for i in [0, 4] {
        report[at + FINGERS + i] |= AWAY;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Spot {
    x: i32,
    y: i32,
    ms: u64,
}

/// State of the current touch.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Touch {
    /// No finger is down.
    Off,
    /// The touch may become a swipe.
    Open,
    /// The touch was a swipe; nothing more happens until the finger is lifted.
    Swiped,
    /// The touch is ignored until all fingers are lifted: there are two of them, the touchpad was clicked, the menu is
    /// open, or swipes were not possible when the finger touched down.
    Others,
}

/// For the log: a swipe, or a touch that did not become one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Told {
    dir: Option<Dir>,
    act: Act,
    /// Distance covered, and the time it took (ms).
    way: (i32, i32),
    ms: u64,
    /// The buttons cannot be pressed, as the layer does not receive this report.
    lost: bool,
}

/// The buttons that a swipe holds down: since when, and for which touch.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Press {
    hold: u32,
    press: u32,
    at: u64,
    touch: u32,
}

/// Result of processing a report.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct Out {
    /// The layer must not receive the finger, as it is evaluated here.
    hide: bool,
    /// Buttons to insert.
    put: u32,
    told: Option<Told>,
}

struct Swipes {
    /// Source of the reports (the layer's handle; 0: read by the mod itself), and time of the last one.
    of: usize,
    seen: u64,
    touch: Touch,
    /// Number of touches so far, and the controller's number for the current one.
    count: u32,
    id: u8,
    first: Spot,
    /// Positions of the finger: at most [`QUICK`] ago, and at most half of that ago.
    from: Spot,
    mid: Spot,
    /// Largest distance covered within that time.
    most: (i32, i32),
    press: Option<Press>,
    /// To be pressed after `press`.
    next: Option<Press>,
    free: u64,
}

const NOWHERE: Spot = Spot { x: 0, y: 0, ms: 0 };

impl Swipes {
    const fn new() -> Self {
        Self {
            of: 0,
            seen: 0,
            touch: Touch::Off,
            count: 0,
            id: 0,
            first: NOWHERE,
            from: NOWHERE,
            mid: NOWHERE,
            most: (0, 0),
            press: None,
            next: None,
            free: 0,
        }
    }

    /// Processes a report from `of` at the time `ms`. `wanted`: whether a finger that touches down now may swipe;
    /// `menu`: whether the mod's menu is open; `does`: the action for each direction; `far`: the distance required for
    /// a swipe.
    fn report(&mut self, of: usize, fingers: [Option<Finger>; 2], clicked: bool, menu: bool, ms: u64, wanted: impl FnOnce() -> bool, does: impl Fn(Dir) -> Act, far: impl Fn() -> i32) -> Out {
        if ms.saturating_sub(self.seen) > LOST {
            *self = Self { count: self.count, ..Self::new() };
        }
        let busy = self.touch != Touch::Off || self.press.is_some() || self.next.is_some();
        if busy && self.of != of {
            // A different controller from the one that is being swiped on.
            return Out::default();
        }
        (self.of, self.seen) = (of, ms);
        if !busy && fingers == [None, None] {
            return Out::default();
        }
        let told = self.follow(fingers, clicked || menu, ms, wanted, does, far, of == 0);
        if menu {
            (self.press, self.next) = (None, None);
        }
        Out { hide: matches!(self.touch, Touch::Open | Touch::Swiped), put: self.buttons(ms), told }
    }

    /// Follows the finger until it has completed a swipe or the touch ends.
    fn follow(&mut self, fingers: [Option<Finger>; 2], stop: bool, ms: u64, wanted: impl FnOnce() -> bool, does: impl Fn(Dir) -> Act, far: impl Fn() -> i32, lost: bool) -> Option<Told> {
        let one = match fingers {
            [None, None] => {
                let was = std::mem::replace(&mut self.touch, Touch::Off);
                // The touch was not a swipe, but more than a tap.
                let far = far();
                return (was == Touch::Open && self.most.0.abs().max(self.most.1.abs()) > far / 3)
                    .then(|| Told { dir: None, act: Act::Off, way: self.most, ms: ms - self.first.ms, lost: false });
            }
            [Some(f), None] | [None, Some(f)] => Some(f),
            _ => None,
        };
        // The finger was lifted and has touched down again between two reports.
        if matches!(self.touch, Touch::Open | Touch::Swiped) && one.is_some_and(|f| f.id != self.id) {
            self.touch = Touch::Off;
        }
        let Some(f) = one.filter(|_| !stop) else {
            if self.touch != Touch::Swiped || one.is_none() {
                self.touch = Touch::Others;
            }
            return None;
        };
        let now = Spot { x: f.x, y: f.y, ms };
        match self.touch {
            Touch::Off => {
                self.touch = if wanted() { Touch::Open } else { Touch::Others };
                (self.count, self.id, self.first, self.from, self.mid, self.most) = (self.count.wrapping_add(1), f.id, now, now, now, (0, 0));
                return None;
            }
            Touch::Open => {}
            Touch::Swiped | Touch::Others => return None,
        }
        let (dx, dy) = (f.x - self.from.x, f.y - self.from.y);
        if dx.abs().max(dy.abs()) > self.most.0.abs().max(self.most.1.abs()) {
            self.most = (dx, dy);
        }
        // Deviation from the direction of the swipe: at most 41 degrees. A thumb moves in a curve; half of all downward
        // swipes deviate by 30 to 37 degrees (measured).
        let (long, aside) = (dx.abs().max(dy.abs()), dx.abs().min(dy.abs()));
        if long < far() || aside * 7 > long * 6 {
            if ms.saturating_sub(self.mid.ms) >= QUICK / 2 {
                (self.from, self.mid) = (self.mid, now);
            }
            return None;
        }
        self.touch = Touch::Swiped;
        let dir = match (dx.abs() > dy.abs(), dx > 0, dy > 0) {
            (true, false, _) => Dir::Left,
            (true, true, _) => Dir::Right,
            (false, _, false) => Dir::Up,
            (false, _, true) => Dir::Down,
        };
        let act = does(dir);
        if let (Act::Pad { hold, press }, false) = (act, lost) {
            self.next = Some(Press { hold, press, at: 0, touch: self.count });
        }
        Some(Told { dir: Some(dir), act, way: (dx, dy), ms: ms - self.from.ms, lost: lost && matches!(act, Act::Pad { .. }) })
    }

    /// The buttons that a swipe holds down now: for [`TAP`], and as long as its finger stays down.
    fn buttons(&mut self, ms: u64) -> u32 {
        if let Some(p) = self.press {
            let lead = match p.hold {
                0 => 0,
                h if h & (UP | DOWN | LEFT | RIGHT | L1) != 0 => LEAD_OPENS,
                _ => LEAD,
            };
            let t = ms.saturating_sub(p.at);
            if t < lead {
                return p.hold;
            }
            if t < lead + TAP || self.touch == Touch::Swiped && self.count == p.touch {
                return p.hold | p.press;
            }
            (self.press, self.free) = (None, ms + GAP);
        }
        if ms >= self.free && let Some(next) = self.next.take() {
            self.press = Some(Press { at: ms, ..next });
            return if next.hold == 0 { next.press } else { next.hold };
        }
        0
    }
}

static SWIPES: Mutex<Swipes> = Mutex::new(Swipes::new());

// ---- A finger that mixes a colour ------------------------------------------

/// Size of the touchpad in the units of a report, and the part at each edge that a finger does not reach.
const PAD: [i32; 2] = [1920, 1080];
const EDGE: [i32; 2] = [90, 100];
/// Distance that a finger has to slide before it counts: a tap, or one that rests there, changes nothing.
const SLIDES: i32 = 90;
/// For how long a request of the menu applies (ms). The menu repeats it in every frame.
const ASKED: u64 = 500;

/// The touch that is followed for the menu.
struct Slide {
    /// The handle from which it is read, and when it was last (ms).
    of: usize,
    seen: u64,
    id: u8,
    first: [i32; 2],
    /// It has gone far enough.
    counts: bool,
}

static SLIDE: Mutex<Option<Slide>> = Mutex::new(None);
/// When the menu last asked (ms; 0: never), and the position that it has not read yet (0: none): bit 32, then 16 bits each, across and
/// down.
static ASKED_AT: AtomicU64 = AtomicU64::new(0);
static POINT: AtomicU64 = AtomicU64::new(0);

/// Called by the menu in every frame on the page where a finger mixes a colour: the position of a finger that slides over the touchpad,
/// across from the left and down from the top (0 to 1), if there is a new one. The touches are kept from the game and from the swipes
/// meanwhile, and so is a click of the touchpad.
pub(crate) fn point() -> Option<[f32; 2]> {
    let fresh = mixes();
    ASKED_AT.store(ticks().max(1), Relaxed);
    let at = POINT.swap(0, Relaxed);
    (fresh && at != 0).then(|| [at >> 16, at].map(|v| (v & 0xFFFF) as f32 / 65535.0))
}

/// Called for every input of the menu: a finger that stays on the touchpad has to slide again before it mixes, or it would change the
/// colour that has just been selected.
pub(crate) fn again() {
    let mut slide = SLIDE.lock().unwrap_or_else(|e| e.into_inner());
    *slide = None;
    POINT.store(0, Relaxed);
}

/// Whether the touches belong to the menu now.
pub(crate) fn mixes() -> bool {
    let asked = ASKED_AT.load(Relaxed);
    asked != 0 && ticks().saturating_sub(asked) < ASKED
}

impl Slide {
    /// Follows a single finger; returns its position, across and down (0 to 1), as soon as it has gone far enough. `of`: the handle from
    /// which the report was read. Meanwhile the reports of others, such as a second controller, do not count.
    fn step(slide: &mut Option<Slide>, of: usize, ms: u64, fingers: [Option<Finger>; 2]) -> Option<[f32; 2]> {
        if slide.as_ref().is_some_and(|s| s.of != of && ms.saturating_sub(s.seen) < LOST) {
            return None;
        }
        let ([Some(f), None] | [None, Some(f)]) = fingers else {
            *slide = None;
            return None;
        };
        let at = [f.x, f.y];
        let touch = slide.take().filter(|s| (s.of, s.id) == (of, f.id)).unwrap_or(Slide { of, seen: ms, id: f.id, first: at, counts: false });
        let far = (0..2).any(|i| (at[i] - touch.first[i]).abs() >= SLIDES);
        let touch = slide.insert(Slide { counts: touch.counts || far, seen: ms, ..touch });
        touch.counts.then(|| std::array::from_fn(|i| ((at[i] - EDGE[i]) as f32 / (PAD[i] - 2 * EDGE[i]) as f32).clamp(0.0, 1.0)))
    }
}

/// The last swipes, which the script writes to the log: the thread that reads the controller does not write files.
static TOLD: Mutex<[Option<Told>; 8]> = Mutex::new([None; 8]);

fn ticks() -> u64 {
    // SAFETY: only reads the clock.
    unsafe { GetTickCount64() }
}

/// These touches belong to something else. No swipe: neither one that has begun, nor these fingers once they are no longer needed there.
fn elsewhere(fingers: [Option<Finger>; 2], layer: usize) {
    let touch = if fingers == [None, None] { Touch::Off } else { Touch::Others };
    let mut swipes = SWIPES.lock().unwrap_or_else(|e| e.into_inner());
    *swipes = Swipes { of: layer, seen: ticks(), touch, count: swipes.count, ..Swipes::new() };
    KEY_HELD.store(false, Relaxed);
}

/// Processes a complete report of a DualSense before the layer receives it, and removes the finger of a swipe from it.
/// `at`: offset of its buttons; `buttons`: those that are held; `layer`: the handle from which it was read (0: by the
/// mod itself, and the layer does not receive it). Returns the buttons that a swipe holds down now, to be inserted.
pub(crate) fn on_report(report: &mut [u8], at: usize, buttons: u32, layer: usize) -> u32 {
    let Some(both) = report.get(at + FINGERS..at + FINGERS + 8) else { return 0 };
    let fingers = [finger(&both[..4]), finger(&both[4..])];
    if mixes() {
        let mut slide = SLIDE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = Slide::step(&mut slide, layer, ticks(), fingers) {
            let [across, down] = at.map(|v| (v * 65535.0).round() as u64);
            POINT.store(1 << 32 | across << 16 | down, Relaxed);
        }
        drop(slide);
        elsewhere(fingers, layer);
        hide(report, at);
        return 0;
    }
    if let Some(put) = crate::thumb::on_report(report, at, buttons, layer) {
        elsewhere(fingers, layer);
        hide(report, at);
        return put;
    }
    let wanted = || crate::settings::swipes() && !crate::paused();
    let (out, held) = {
        let mut s = SWIPES.lock().unwrap_or_else(|e| e.into_inner());
        let (clicked, menu) = (buttons & TOUCH != 0, crate::pad::menu_open());
        let out = s.report(layer, fingers, clicked, menu, ticks(), wanted, crate::settings::swipe, crate::settings::swipe_far);
        (out, s.touch == Touch::Swiped)
    };
    if out.hide {
        hide(report, at);
    }
    KEY_HELD.store(held, Relaxed);
    if let Some(told) = out.told {
        if let Some(dir) = told.dir.filter(|_| !told.lost && told.act != Act::Off && (!told.act.is_berserks() || crate::fire::runs())) {
            crate::haptics::swiped::swiped(dir);
        }
        match told.act {
            Act::Key(vk) => press(vk),
            Act::Berserk => _ = crate::fire::key().map(press),
            Act::Faster => _ = crate::fire::rate(true),
            Act::Slower => _ = crate::fire::rate(false),
            _ => {}
        }
        if let Ok(mut all) = TOLD.try_lock()
            && let Some(free) = all.iter_mut().find(|t| t.is_none())
        {
            *free = Some(told);
        }
    }
    out.put
}

// ---- Keyboard --------------------------------------------------------------

/// The last key pressed by a swipe: its code (lower half), and the number of keys so far (upper half).
static KEY: AtomicU64 = AtomicU64::new(0);
/// Whether the finger of that swipe is still down.
static KEY_HELD: AtomicBool = AtomicBool::new(false);

fn press(vk: u32) {
    KEY.store((KEY.load(Relaxed) >> 32).wrapping_add(1) << 32 | u64::from(vk), Release);
}

/// Number of keys processed so far; and the key that is down, with the time at which it was pressed (ms).
struct Keys {
    done: u32,
    down: Option<(u32, u64)>,
}

static KEYS: Mutex<Keys> = Mutex::new(Keys { done: 0, down: None });

impl Keys {
    /// `key`: as [`KEY`]; `held`: whether the finger is still down; `front`: whether the game's window has keyboard
    /// focus; `send`: receives a key and whether it is released.
    fn step(&mut self, key: u64, held: bool, ms: u64, front: bool, mut send: impl FnMut(u32, bool)) {
        let (count, vk) = ((key >> 32) as u32, key as u32);
        let new = count != self.done;
        if let Some((down, at)) = self.down
            && (new || ms.saturating_sub(at) >= TAP && !(held && front))
        {
            send(down, true);
            self.down = None;
            // The next key follows in a later call, so that the game detects the release of this one.
            return;
        }
        if new {
            self.done = count;
            if front {
                send(vk, false);
                self.down = Some((vk, ms));
            }
        }
    }
}

/// Called continuously by the thread that sends the reports. The script is not suitable for this: a key can suspend it
/// (pause menu) while that key is down.
pub(crate) fn keys() {
    let key = KEY.load(Acquire);
    let mut keys = KEYS.lock().unwrap_or_else(|e| e.into_inner());
    if (key >> 32) as u32 == keys.done && keys.down.is_none() {
        return;
    }
    let held = KEY_HELD.load(Relaxed) && crate::pad::pulls_fresh(LOST);
    keys.step(key, held, ticks(), in_front(), send);
}

/// Called when the mod is unloaded: releases the key that is down.
pub(crate) fn keys_up() {
    if let Some((vk, _)) = KEYS.lock().unwrap_or_else(|e| e.into_inner()).down.take() {
        send(vk, true);
    }
}

/// Whether the game's window has keyboard focus.
pub(crate) fn in_front() -> bool {
    let mut pid = 0;
    // SAFETY: only queries.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) != 0 && pid == GetCurrentProcessId() }
}

/// Keys that Windows distinguishes from those of the number pad by a flag: Page Up, Page Down, End, Home, the arrow
/// keys, Insert and Delete; and / of the number pad.
fn extended(vk: u32) -> bool {
    matches!(vk, 0x21..=0x28 | 0x2D | 0x2E | 0x6F)
}

fn send(vk: u32, up: bool) {
    // SAFETY: a query, and one event of the stated size.
    unsafe {
        let flags = if up { KEYEVENTF_KEYUP } else { 0 } | if extended(vk) { KEYEVENTF_EXTENDEDKEY } else { 0 };
        let ki = KEYBDINPUT { wVk: vk as u16, wScan: MapVirtualKeyW(vk, MAPVK_VK_TO_VSC) as u16, dwFlags: flags, time: 0, dwExtraInfo: 0 };
        let one = INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } };
        SendInput(1, &one, size_of::<INPUT>() as i32);
    }
}

// ---- Script ----------------------------------------------------------------

/// Shown on the screen if the action of a swipe requires Berserk and that mod is not running.
pub(crate) const NO_BERSERK: &str = "The mod Berserk is not running.";

/// Called by the script each frame.
pub(crate) fn poll(api: &Api) {
    static SAID: AtomicU32 = AtomicU32::new(0);
    static MISSED: AtomicU32 = AtomicU32::new(0);
    static NOTED: AtomicBool = AtomicBool::new(false);
    crate::fire::frame(ticks(), Dir::ALL.into_iter().any(|d| crate::settings::swipe(d).is_berserks()));
    let Ok(mut told) = TOLD.try_lock() else { return };
    if told[0].is_none() {
        return;
    }
    let all = std::mem::replace(&mut *told, [None; 8]);
    drop(told);
    for t in all.into_iter().flatten() {
        let (x, y) = t.way;
        let Some(dir) = t.dir else {
            if MISSED.fetch_add(1, Relaxed) < 60 {
                tracing::info!("touchpad: no swipe: at most {x:+}, {y:+} in a touch of {} ms; one goes {} straight within {QUICK} ms", t.ms, crate::settings::swipe_far());
            }
            continue;
        };
        let nobody = t.act.is_berserks() && !crate::fire::runs();
        if SAID.fetch_add(1, Relaxed) < 300 {
            let how = match (nobody, t.lost) {
                (true, _) => ", but that mod is not running",
                (_, true) => ", not pressed: the launcher reads the pad where the mod cannot",
                _ => "",
            };
            let way = ["up", "down", "left", "right"][dir as usize];
            tracing::info!("touchpad: swipe {way} ({x:+}, {y:+} in {} ms): {}{how}", t.ms, crate::settings::swipe_name(dir));
        }
        if nobody && !NOTED.swap(true, Relaxed) {
            api.notify(&format!("{}: {}", crate::DISPLAY_NAME, crate::lang::tr(NO_BERSERK)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: Act = Act::Pad { hold: RIGHT, press: R1 };

    /// A controller that sends a report every millisecond, and the actions of the swipes.
    struct Pad {
        s: Swipes,
        ms: u64,
        id: u8,
        acts: [Act; 4],
        far: i32,
        menu: bool,
        wanted: bool,
        told: Vec<Told>,
        /// Every change of the inserted buttons, and when.
        put: Vec<(u64, u32)>,
        /// Number of reports in which the layer sees a finger.
        shown: usize,
    }

    impl Pad {
        fn new(acts: [Act; 4]) -> Self {
            Pad { s: Swipes::new(), ms: 100_000, id: 0, acts, far: FAR[1], menu: false, wanted: true, told: Vec::new(), put: vec![(0, 0)], shown: 0 }
        }

        fn report(&mut self, of: usize, fingers: [Option<Finger>; 2], clicked: bool) -> Out {
            let (acts, far, wanted) = (self.acts, self.far, self.wanted);
            let out = self.s.report(of, fingers, clicked, self.menu, self.ms, || wanted, |d| acts[d as usize], || far);
            self.told.extend(out.told);
            if out.put != self.put[self.put.len() - 1].1 {
                self.put.push((self.ms, out.put));
            }
            self.shown += usize::from(!out.hide && fingers != [None, None]);
            out
        }

        /// A finger touches down at `from` and moves to `to` in `over` ms, with one report per ms; it stays down.
        fn go(&mut self, from: (i32, i32), to: (i32, i32), over: u64) {
            for t in 0..=over {
                let at = |a: i32, b: i32| a + (b - a) * t as i32 / over.max(1) as i32;
                self.report(7, [Some(Finger { id: self.id, x: at(from.0, to.0), y: at(from.1, to.1) }), None], false);
                self.ms += 1;
            }
        }

        /// No finger for `ms` milliseconds.
        fn lift(&mut self, ms: u64) {
            self.id = (self.id + 1) & 0x7F;
            for _ in 0..ms {
                self.report(7, [None, None], false);
                self.ms += 1;
            }
        }

        fn swiped(&mut self) -> Vec<Option<Dir>> {
            self.told.drain(..).map(|t| t.dir).collect()
        }

        /// The buttons inserted since the last call, and for how long each (ms; 0 for the last one).
        fn pressed(&mut self) -> Vec<(u32, u64)> {
            let all = std::mem::replace(&mut self.put, vec![(0, 0)]);
            all.iter().enumerate().skip(1).map(|(i, &(at, b))| (b, all.get(i + 1).map_or(0, |n| n.0 - at))).collect()
        }
    }

    const BUTTONS: [Act; 4] = [button(UP), button(DOWN), button(LEFT), button(RIGHT)];

    #[test]
    fn each_direction_is_told() {
        let mut p = Pad::new(BUTTONS);
        for (to, dir) in [((960, 100), Dir::Up), ((960, 980), Dir::Down), ((300, 540), Dir::Left), ((1700, 540), Dir::Right), ((1100, 100), Dir::Up), ((300, 700), Dir::Left), ((590, 980), Dir::Down)] {
            p.go((960, 540), to, 120);
            p.lift(300);
            assert_eq!(p.swiped(), [Some(dir)], "{to:?}");
            assert_eq!(p.pressed()[0].0, [UP, DOWN, LEFT, RIGHT][dir as usize]);
        }
        assert_eq!(p.shown, 0, "the layer sees no finger");
    }

    #[test]
    fn a_swipe_is_quick_far_and_straight() {
        let mut p = Pad::new(BUTTONS);
        // Not far enough: reported as a touch that is not a swipe. A tap is not reported.
        p.go((960, 540), (960, 240), 100);
        p.lift(50);
        assert_eq!(p.swiped(), [None]);
        p.go((960, 540), (990, 520), 80);
        p.lift(50);
        assert_eq!(p.swiped(), []);
        // Slowly over the entire touchpad: not a swipe.
        p.go((100, 540), (1800, 540), 4000);
        p.lift(50);
        assert_eq!(p.swiped(), [None]);
        // Diagonal: not a swipe.
        p.go((960, 540), (1360, 940), 120);
        p.lift(50);
        assert_eq!(p.swiped(), [None]);
        assert_eq!(p.pressed(), []);
        // The finger rests at its position before the swipe.
        p.go((960, 540), (965, 540), 3000);
        p.go((965, 540), (965, 100), 100);
        p.lift(200);
        assert_eq!(p.swiped(), [Some(Dir::Up)]);
        // Shorter and longer swipes, depending on the setting.
        for (far, all) in [(FAR[0], 3), (FAR[1], 2), (FAR[2], 1)] {
            p.far = far;
            for way in [300, 400, 600] {
                p.go((400, 540), (400 + way, 540), 90);
                p.lift(200);
            }
            assert_eq!(p.swiped().iter().flatten().count(), all, "{far}");
        }
    }

    #[test]
    fn once_for_each_touch() {
        let mut p = Pad::new(BUTTONS);
        p.go((200, 540), (1700, 540), 200);
        p.go((1700, 540), (200, 540), 200);
        p.go((200, 540), (200, 100), 100);
        assert_eq!(p.swiped(), [Some(Dir::Right)], "on and back with the finger down");
        // Lifted for less than a report: only the number of the touch differs.
        p.id += 1;
        p.go((960, 540), (960, 100), 100);
        assert_eq!(p.swiped(), [Some(Dir::Up)]);
    }

    /// The button is pressed for a moment, or for as long as the finger stays down.
    #[test]
    fn its_button_is_held_as_long_as_the_finger_stays() {
        let mut p = Pad::new(BUTTONS);
        p.go((960, 540), (960, 100), 100);
        p.lift(500);
        assert_eq!(p.pressed(), [(UP, TAP), (0, 0)]);
        p.go((960, 540), (960, 100), 100);
        p.go((960, 100), (950, 110), 900);
        p.lift(500);
        let held = p.pressed();
        assert!(held.len() == 2 && held[0].0 == UP && (900..1000).contains(&held[0].1), "{held:?}");
        // Two swipes in succession: the button is released in between.
        for _ in 0..2 {
            p.go((960, 540), (960, 100), 40);
            p.lift(20);
        }
        p.lift(500);
        assert_eq!(p.pressed().iter().map(|b| b.0).collect::<Vec<_>>(), [UP, 0, UP, 0]);
    }

    #[test]
    fn a_combination_is_held_first() {
        let mut p = Pad::new([W, button(L3 | R3), Act::Off, Act::Off]);
        p.go((960, 540), (960, 100), 60);
        p.lift(1000);
        assert_eq!(p.pressed(), [(RIGHT, LEAD_OPENS), (RIGHT | R1, TAP), (0, 0)]);
        p.go((960, 540), (960, 1000), 60);
        p.lift(1000);
        assert_eq!(p.pressed(), [(L3 | R3, TAP), (0, 0)], "together");
        // Another swipe in the meantime is performed afterwards, and its finger holds only its own buttons.
        p.go((960, 540), (960, 100), 60);
        p.lift(50);
        p.go((960, 540), (960, 1000), 60);
        p.go((960, 1000), (960, 1000), LEAD_OPENS + 500);
        p.lift(500);
        let all = p.pressed();
        assert_eq!(all.iter().map(|b| b.0).collect::<Vec<_>>(), [RIGHT, RIGHT | R1, 0, L3 | R3, 0]);
        assert_eq!((all[0].1, all[1].1, all[2].1), (LEAD_OPENS, TAP, GAP));
        assert!(all[3].1 > 300, "{all:?}");
        // A combination that does not open anything.
        p.acts[0] = Act::Pad { hold: R1, press: X };
        p.go((960, 540), (960, 100), 60);
        p.lift(1000);
        assert_eq!(p.pressed(), [(R1, LEAD), (R1 | X, TAP), (0, 0)]);
    }

    #[test]
    fn what_is_no_swipe_is_left_to_the_layer() {
        let two = |p: &mut Pad, x: i32| {
            let (id, ms) = (p.id, p.ms);
            p.report(7, [Some(Finger { id, x, y: 540 }), Some(Finger { id: id + 1, x: x + 300, y: 540 })], false);
            p.ms = ms + 1;
        };
        // Two fingers, from the start or later: no swipe until both are lifted.
        let mut p = Pad::new(BUTTONS);
        (0..100).for_each(|i| two(&mut p, 200 + i * 10));
        assert_eq!(p.shown, 100);
        p.go((300, 540), (1700, 540), 100);
        assert_eq!((p.swiped(), p.shown), (vec![], 201), "the one that stayed");
        p.lift(50);
        p.go((300, 540), (400, 540), 20);
        two(&mut p, 420);
        p.go((420, 540), (1700, 540), 100);
        p.lift(50);
        assert_eq!(p.swiped(), []);
        // The touchpad is clicked, which opens the map: no swipe, wherever the finger moves then.
        p.shown = 0;
        p.go((960, 540), (970, 540), 50);
        for x in 0..100 {
            p.report(7, [Some(Finger { id: p.id, x: 960 + x * 9, y: 540 }), None], true);
            p.ms += 1;
        }
        assert_eq!((p.swiped(), p.shown), (vec![], 100));
        p.lift(50);
        // No action assigned, the pause menu, the mod's menu.
        p.wanted = false;
        p.shown = 0;
        p.go((300, 540), (1700, 540), 100);
        p.wanted = true;
        p.go((1700, 540), (300, 540), 100);
        assert_eq!((p.swiped(), p.shown), (vec![], 202), "as it was when the finger came down");
        p.lift(50);
        p.menu = true;
        p.go((300, 540), (1700, 540), 100);
        p.lift(50);
        p.menu = false;
        assert_eq!((p.swiped(), p.pressed()), (vec![], vec![]));
        // The menu is opened while the finger holds the button of a swipe: the button is released.
        p.go((300, 540), (1700, 540), 100);
        assert_eq!(p.put.last().unwrap().1, RIGHT);
        p.menu = true;
        p.go((1700, 540), (1700, 540), 5);
        assert_eq!(p.put.last().unwrap().1, 0);
    }

    #[test]
    fn another_pad_or_none_for_a_while() {
        let mut p = Pad::new(BUTTONS);
        p.go((300, 540), (400, 540), 20);
        // Reports from another controller in between, without a finger: no effect.
        for i in 0..100 {
            assert_eq!(p.report(8, [None, None], false), Out::default());
            p.report(7, [Some(Finger { id: 0, x: 400 + i * 8, y: 540 }), None], false);
            p.ms += 1;
        }
        assert_eq!(p.swiped(), [Some(Dir::Right)]);
        assert_eq!(p.put.last().unwrap().1, RIGHT);
        // Disconnected while the finger is down, and connected again: the swipe is discarded.
        p.ms += LOST + 100;
        assert_eq!(p.report(9, [None, None], false).put, 0);
        // Read by the mod itself: the swipe is detected, but no button can be pressed.
        p.id = 9;
        for t in 0..100 {
            p.report(0, [Some(Finger { id: 9, x: 400 + t * 10, y: 540 }), None], false);
            p.ms += 1;
        }
        let told = p.told.pop().unwrap();
        assert_eq!((told.dir, told.lost, p.put.last().unwrap().1), (Some(Dir::Right), true, 0));
    }

    #[test]
    fn the_fingers_are_read_as_linux_reads_them() {
        forget_fingers();
        // A finger in the bottom right corner (1919, 1079); and the same finger lifted.
        assert_eq!(finger(&[0x05, 0x7F, 0x77, 0x43]), Some(Finger { id: 5, x: 1919, y: 1079 }));
        assert_eq!(finger(&[0x85, 0x7F, 0x77, 0x43]), None);
        // No action assigned: the report is not changed.
        crate::settings::reset();
        let mut r = vec![0u8; 64];
        for t in 0..200i32 {
            let x = 200 + t * 6;
            (r[33], r[34], r[35], r[36], r[37]) = (3, x as u8, (x >> 8) as u8 | 0xC0, 0x21, AWAY);
            let was = r.clone();
            assert_eq!(on_report(&mut r, 8, 0, 5), 0);
            assert_eq!(r, was);
        }
        r[33] = AWAY;
        on_report(&mut r, 8, 0, 5);
        // To the right: Circle. The finger is removed from the report, and nothing else is changed.
        crate::settings::step(crate::settings::SWIPE_RIGHT, 12);
        assert_eq!(crate::settings::swipe(Dir::Right), button(B));
        let mut put = 0;
        for t in 0..200i32 {
            let x = 200 + t * 6;
            (r[33], r[34], r[35], r[36], r[37]) = (4, x as u8, (x >> 8) as u8 | 0xC0, 0x21, AWAY);
            let mut was = r.clone();
            was[33] |= AWAY;
            put |= on_report(&mut r, 8, 0, 5);
            assert_eq!(r, was);
        }
        assert_eq!(put, B);
        // Bluetooth: all offsets are one higher.
        let mut r = vec![0u8; 78];
        (r[0], r[34], r[38]) = (0x31, 5, AWAY);
        on_report(&mut r, 9, 0, 6);
        assert_eq!((r[34], r[38]), (5, AWAY), "another pad while the first is swiped on");
        forget_fingers();
        on_report(&mut r, 9, 0, 6);
        assert_eq!((r[34], r[38]), (5 | AWAY, AWAY));
        // A short report contains no fingers.
        assert_eq!(on_report(&mut [1; 10], 5, 0, 6), 0);
        forget_fingers();
        crate::settings::reset();
    }

    /// For the menu a finger counts from a slide on, with its position between the edges of the touchpad. It is kept from the game and is
    /// no swipe, also after the menu has stopped asking.
    #[test]
    fn a_finger_that_slides_is_a_point_for_the_menu() {
        let put = |r: &mut [u8], f: Option<(i32, i32)>| {
            let (x, y) = f.unwrap_or((0, 0));
            (r[33], r[34], r[35], r[36], r[37]) = (if f.is_some() { 3 } else { AWAY }, x as u8, (x >> 8) as u8 | (y << 4) as u8, (y >> 4) as u8, AWAY);
        };
        forget_fingers();
        crate::settings::reset();
        crate::settings::step(crate::settings::SWIPE_RIGHT, 12);
        let mut r = vec![0u8; 64];
        assert!(!mixes() && point().is_none() && mixes());
        // A tap, and a finger that rests and trembles.
        for x in [960, 1000, 940, 1040] {
            put(&mut r, Some((x, 540)));
            assert_eq!(on_report(&mut r, 8, 0, 5), 0);
            assert_eq!((r[33], point()), (3 | AWAY, None));
        }
        // It slides on: the middle, the edges, and what lies beyond them.
        for (x, y, at) in [(960, 540, [0.5, 0.5]), (1395, 320, [0.75, 0.25]), (1919, 0, [1.0, 0.0]), (20, 1079, [0.0, 1.0])] {
            put(&mut r, Some((1100, 540)));
            on_report(&mut r, 8, 0, 5);
            put(&mut r, Some((x, y)));
            on_report(&mut r, 8, TOUCH, 5);
            let is = point().unwrap();
            assert!((0..2).all(|i| (is[i] - at[i]).abs() < 0.001) && point().is_none(), "{is:?}");
        }
        // An input of the menu: what the finger said before is over, and as long as it only rests it says nothing more.
        put(&mut r, Some((700, 700)));
        on_report(&mut r, 8, 0, 5);
        again();
        assert_eq!(point(), None);
        for (x, there) in [(700, false), (705, false), (640, false), (600, true)] {
            put(&mut r, Some((x, 700)));
            on_report(&mut r, 8, 0, 5);
            assert_eq!(point().is_some(), there, "{x}");
        }
        // Two fingers, and a new touch: it has to slide again.
        let mut slide = None;
        let f = |id, x| Some(Finger { id, x, y: 540 });
        let mut step = |of, ms, fingers| Slide::step(&mut slide, of, ms, fingers).is_some();
        assert!(!step(5, 0, [f(1, 300), None]) && step(5, 4, [f(1, 400), None]));
        // A second controller that nobody touches, and one that somebody does, meanwhile and long after the last report of the first.
        assert!(!step(6, 5, [None, None]) && step(5, 8, [f(1, 401), None]) && !step(6, 9, [f(1, 900), None]) && step(5, 12, [f(1, 402), None]));
        assert!(!step(6, 13 + LOST, [f(1, 900), None]) && step(6, 17 + LOST, [f(1, 1000), None]) && !step(6, 21 + LOST, [None, None]));
        assert!(!step(5, 600, [f(1, 300), None]) && step(5, 604, [f(1, 400), None]));
        assert!(!step(5, 608, [f(1, 500), f(2, 900)]) && !step(5, 612, [f(1, 600), None]));
        assert!(!step(5, 616, [None, f(4, 900)]) && step(5, 620, [None, f(4, 1000)]));
        // The menu has gone, and the finger slides on to the right: it is still no swipe. The next one is.
        ASKED_AT.store(ticks() - ASKED, Relaxed);
        let right = |r: &mut Vec<u8>| (0..200).fold(0, |all, t| { put(r, Some((200 + 6 * t, 540))); all | on_report(r, 8, 0, 5) });
        assert_eq!((mixes(), right(&mut r)), (false, 0));
        put(&mut r, None);
        on_report(&mut r, 8, 0, 5);
        assert_eq!(right(&mut r), B);
        forget_fingers();
        crate::settings::reset();
    }

    #[test]
    fn what_the_ini_can_say() {
        for (name, does) in OFFERED {
            assert_eq!((act(name), Act::unpack(does.pack())), (Some(does), does), "{name}");
        }
        assert_eq!(act(" focus "), Some(button(L3 | R3)));
        assert_eq!(act("Up"), Some(button(UP)));
        assert_eq!(act("R3 + L3"), Some(button(L3 | R3)));
        assert_eq!(act("Right + R1"), Some(W));
        assert_eq!(act("D-pad right + RB"), Some(W));
        assert_eq!(act("L1 + R1 + Square"), Some(Act::Pad { hold: L1 | R1, press: X }));
        assert_eq!((act("key F8"), act("Key b"), act("key Enter"), act("key 0xDC")), (Some(Act::Key(0x77)), Some(Act::Key(0x42)), Some(Act::Key(0x0D)), Some(Act::Key(0xDC))));
        for bad in ["", "key", "key ", "key off", "key unknown", "F8", "L1 + L1", "L1 + Unknown", "+", "L1 +", "äöü", "L1+R1+L2+R2+L3"] {
            assert_eq!(act(bad), None, "{bad}");
        }
        // The choice of the menu if there is one; otherwise the name is kept as written.
        assert_eq!(by_name(Dir::Left, "right+rb"), Some(4));
        assert_eq!(own(Dir::Left), Act::Off);
        assert_eq!(by_name(Dir::Left, " L2 + Square "), Some(OFFERED.len()));
        assert_eq!((own_name(Dir::Left).as_str(), own(Dir::Left)), ("L2 + Square", Act::Pad { hold: L2, press: X }));
        assert_eq!(by_name(Dir::Left, "nothing"), None);
        assert_eq!(own_name(Dir::Left), "L2 + Square");
        forget_own();
        // In the order in which they were pressed in the menu.
        assert_eq!([name_of(RIGHT | R1, R1), name_of(L1 | R1 | X, X), name_of(TOUCH, TOUCH)], ["D-pad right + R1", "L1 + R1 + Square", "Touchpad"]);
        assert_eq!([name_of(L3 | R3, L3 | R3), name_of(DOWN | R1, DOWN | R1), name_of(X | UP, X | UP)], ["L3 + R3", "R1 + D-pad down", "D-pad up + Square"], "at once");
        for bits in 1..1u32 << 17 {
            if bits.count_ones() <= 4 {
                let last = 1 << (31 - bits.leading_zeros());
                let does = act(&name_of(bits, last)).unwrap();
                assert!(matches!(does, Act::Pad { hold, press } if hold | press == bits && (press == last || bits == L3 | R3)), "{bits:#x}");
            }
        }
    }

    #[test]
    fn a_key_goes_down_and_up() {
        let mut k = Keys { done: 0, down: None };
        let mut sent = Vec::new();
        let mut run = |k: &mut Keys, from: u64, to: u64, key: u64, held: &dyn Fn(u64) -> bool, front: bool| {
            for ms in (from..to).step_by(5) {
                k.step(key, held(ms), ms, front, |vk, up| sent.push((ms, vk, up)));
            }
            std::mem::take(&mut sent)
        };
        let press = |n: u64, vk: u64| n << 32 | vk;
        assert_eq!(run(&mut k, 0, 100, 0, &|_| true, true), []);
        // A tap; then held for as long as the finger stays down.
        assert_eq!(run(&mut k, 100, 1000, press(1, 0x42), &|_| false, true), [(100, 0x42, false), (200, 0x42, true)]);
        assert_eq!(run(&mut k, 1000, 2000, press(2, 0x42), &|ms| ms < 1700, true), [(1000, 0x42, false), (1700, 0x42, true)]);
        // Another key before the first one is released; and the game's window loses keyboard focus.
        assert_eq!(run(&mut k, 2000, 2050, press(3, 0x42), &|_| true, true), [(2000, 0x42, false)]);
        assert_eq!(run(&mut k, 2050, 2100, press(4, 0x77), &|_| true, true), [(2050, 0x42, true), (2055, 0x77, false)]);
        assert_eq!(run(&mut k, 2100, 2300, press(4, 0x77), &|_| true, false), [(2155, 0x77, true)]);
        assert_eq!(run(&mut k, 2300, 2500, press(5, 0x77), &|_| true, false), [], "no key for another window");
        assert_eq!(run(&mut k, 2500, 2700, press(5, 0x77), &|_| true, true), [], "nor later");
    }
}
