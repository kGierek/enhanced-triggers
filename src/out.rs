//! The way to the pad. The layer keeps writing its own reports; in them only
//! the trigger effects are changed. When the triggers are to change and the
//! layer has nothing to say, its last report is sent again with the new ones.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering::*};
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetPreparsedData, HidP_GetCaps,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, WAIT_TIMEOUT, DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, GetLastError, HANDLE, SetLastError,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType, ReadFile, WriteFile};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetModuleHandleW};
use windows_sys::Win32::System::Threading::{CreateEventW, GetCurrentProcess, WaitForSingleObject};

use crate::feel::{self, Bytes, FREE};
use crate::light::{self, Pedal};
use crate::loader::{import, redirect};

const R2: u8 = 4;
const L2: u8 = 8;
/// A report's second flags: it sets the player lights.
const LEDS: u8 = 0x10;
/// The longest report to a DualSense (Bluetooth).
const LONGEST: usize = 547;

fn crc32(parts: &[&[u8]]) -> u32 {
    let mut crc = !0u32;
    for byte in parts.iter().flat_map(|p| p.iter()) {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// Where the part USB and Bluetooth share starts in a report that has the triggers.
fn common(r: &[u8]) -> Option<usize> {
    match (*r.first()?, r.len()) {
        (0x02, 33..=LONGEST) => Some(1),
        (0x31, 78..=LONGEST) => Some(3),
        _ => None,
    }
}

/// L2's and R2's effect in a report, where it sets one.
fn triggers(r: &[u8], c: usize) -> [Option<Bytes>; 2] {
    let get = |flag, at: usize| (r[c] & flag != 0).then(|| r[c + at..c + at + 11].try_into().unwrap());
    [get(L2, 21), get(R2, 10)]
}

fn set(r: &mut [u8], c: usize, to: [Option<Bytes>; 2]) {
    for (bytes, flag, at) in [(to[0], L2, 21), (to[1], R2, 10)] {
        if let Some(b) = bytes {
            r[c] |= flag;
            r[c + at..c + at + 11].copy_from_slice(&b);
        }
    }
    seal(r, c);
}

/// A Bluetooth report's checksum, after it was changed.
fn seal(r: &mut [u8], c: usize) {
    if c == 3 {
        let crc = crc32(&[&[0xA2], &r[..74]]);
        r[74..78].copy_from_slice(&crc.to_le_bytes());
    }
}

/// The light bar colour report `r` sets, if it sets one.
fn light_of(r: &[u8], c: usize) -> Option<[u8; 3]> {
    (r.len() >= c + 47 && r[c + 1] & 0x04 != 0).then(|| r[c + 44..c + 47].try_into().unwrap())
}

/// The player lights in a report long enough for them.
/// Their brightness ([`light::LEVEL`]) only where `level`: it stays on the pad until told anew.
fn put_leds(r: &mut [u8], c: usize, leds: u8, level: bool) {
    if r.len() >= c + 47 {
        r[c + 1] |= LEDS;
        r[c + 43] = leds & 0x3F;
        if level {
            r[c + 38] |= 0x01;
            r[c + 42] = leds >> light::LEVEL;
        }
        seal(r, c);
    }
}

/// The flags of the ordinary rumble in a report: the first ones, and the newer firmware's.
const RUMBLE: [u8; 2] = [0x03, 0x04];

/// Whether report `r` has the pad play its ordinary rumble: then it plays no haptics.
fn rumbles(r: &[u8], c: usize) -> bool {
    r[c] & RUMBLE[0] != 0 || r.get(c + 38).is_some_and(|f| f & RUMBLE[1] != 0)
}

/// The strengths report `r` gives the heavy left motor and the light right one, 0 to 1.
fn motors(r: &[u8], c: usize) -> [f32; 2] {
    let newer = r.get(c + 38).is_some_and(|f| f & RUMBLE[1] != 0);
    if !newer && r[c] & 0x01 == 0 {
        return [0.0; 2];
    }
    [r[c + 3], r[c + 2]].map(|m| f32::from(m) / 255.0)
}

/// Takes the ordinary rumble out of report `r`.
fn hush(r: &mut [u8], c: usize) {
    r[c] &= !RUMBLE[0];
    (r[c + 2], r[c + 3]) = (0, 0);
    if let Some(flags) = r.get_mut(c + 38) {
        *flags &= !RUMBLE[1];
    }
    seal(r, c);
}

/// A report's flag for how loud the pad's own speaker is, where that stands, and as loud as it goes
/// (below 0x3D it is silent).
const SPEAKER: u8 = 0x20;
const LOUD: usize = 5;
const LOUDEST: u8 = 0x64;

fn put_speaker(r: &mut [u8], c: usize, loud: u8) {
    r[c] |= SPEAKER;
    r[c + LOUD] = loud;
    seal(r, c);
}

/// Another colour in a report that sets one; nothing else of it changes.
fn put_light(r: &mut [u8], c: usize, rgb: [u8; 3]) {
    r[c + 44..c + 47].copy_from_slice(&rgb);
    seal(r, c);
}

/// The blink while a pedal is held full.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Blink {
    pedal: Pedal,
    /// In its dark half; how dark (as [`light::shade`]).
    dark: bool,
    level: u8,
    /// Its own colour, taken over in the dark; None: what is shown without it.
    lit: Option<[u8; 3]>,
}

/// What a report is made by, read once for it (tests give their own).
#[derive(Clone, Copy)]
struct By {
    at: Instant,
    now: feel::Now,
    /// What the title wants of the triggers, the layer's muting aside.
    want: [Option<Bytes>; 2],
    /// `full_pedal_light`, and the other mod that has the light bar.
    level: u8,
    owner: Option<&'static str>,
    /// The pedals' travel was read from the pad just now: else it is old, and nothing blinks.
    fresh: bool,
    /// The engine's speed, for the light bar (`rpm_light`).
    rev: Option<light::Rev>,
    look: light::Look,
    /// In a boat or in the air, by the throttle or as a beacon (its other choices are in `rev`).
    craft: Option<light::Craft>,
    /// The police, the flashlight, low health.
    seen: crate::watch::Seen,
    /// The light bar colour in water, if the player is in it, and whether the player is under water.
    water: Option<([u8; 3], bool)>,
    /// What the pad itself says its L2 and R2 play (see [`crate::pad::plays`]).
    plays: Option<[u8; 2]>,
    /// The player lights show the stars: none, all off (a player's number looks like one).
    starry: bool,
    /// The haptics play (haptics.rs), the rumble with them: none of it is asked of the pad.
    haptics: bool,
    /// The pad's speaker is to be silent: its sound output is open for the haptics.
    shut: bool,
}

/// What the pad has to say of an effect it was sent: its kind; None: not one of ours.
fn kind_of(effect: &Bytes) -> Option<u8> {
    match effect[0] {
        0x05 => Some(0),
        0x21 => Some(1),
        0x25 => Some(2),
        0x26 => Some(3),
        _ => None,
    }
}

/// Whether the pad still has our triggers, by its own word (see [`Out::listen`]).
struct Word {
    /// When it was last sent them.
    put: Option<Instant>,
    /// It has said since that it plays them, L2 and R2.
    heard: [bool; 2],
    /// How often it was right about each kind: only a word that proved right counts.
    right: [[u8; 4]; 2],
    /// They were sent again so often, and it has not said since that it plays them.
    vain: [u8; 2],
    /// Somebody let them go: again at once.
    gone: bool,
}

/// Neither trigger's effect, so that it is due again.
const GONE: Bytes = [!0; 11];
/// How often a trigger had lost ours.
static LOST: AtomicU32 = AtomicU32::new(0);

impl By {
    fn live(at: Instant) -> By {
        let now = crate::now();
        let want = feel::wanted(&now, crate::settings::style(), crate::settings::options());
        let engine = crate::telemetry::engine();
        let (flown, craft) = light::craft(&now, engine, crate::ride::speed_share(), crate::settings::craft_light(&now));
        let rev = light::rev(&now, engine, crate::settings::rpm_light()).or(flown);
        let seen = crate::watch::now();
        By { at, now, want, level: crate::settings::pedal_light(), owner: owner(), fresh: crate::pad::pulls_fresh(500), rev, look: crate::settings::light_look(), craft, seen, water: crate::settings::water_light(&now, seen.water), plays: crate::pad::plays(100).map(|p| p.map(|(kind, _)| kind)), starry: crate::settings::stars(), haptics: crate::haptics::plays(), shut: crate::haptics::shuts() }
    }
}

struct Out {
    /// The layer's handle, and one of our own to the same pad.
    layer: usize,
    own: usize,
    last: Vec<u8>,
    /// Handles done with: only the sending thread closes them, so none it uses goes.
    old: Vec<usize>,
    /// What the layer itself last asked of L2 and R2, and what the pad has.
    asked: [Bytes; 2],
    has: [Option<Bytes>; 2],
    /// The layer let go of the triggers on its own (it ends, or is muted).
    muted: bool,
    /// Since when the pad has not had what it is to have.
    late: Option<Instant>,
    word: Word,
    pid: u16,
    /// The pad is known only from what the layer reads: it has written nothing yet.
    silent: bool,
    /// Such a handle that could not be written to.
    refused: usize,
    /// The layer's last light bar colour, and the one the pad last got: kept over a new
    /// handle, so the layer's colour comes back on it.
    theirs: Option<[u8; 3]>,
    /// That colour is only taken for theirs: the layer has set none (VODKA mostly).
    assumed: bool,
    /// The bar was taken over from the pad itself, which holds it until a first report does.
    set_up: bool,
    shown: Option<[u8; 3]>,
    /// The pad may not have `shown` (a new handle, a report it did not take): due again.
    redo: bool,
    blink: Option<Blink>,
    /// The engine speed whose colour is shown, and since when.
    tint: Option<(f32, Instant)>,
    /// The steady light near the redline of a vehicle without gears, and since when.
    flat: Option<(bool, Instant)>,
    /// The pedal held full.
    full: Option<Pedal>,
    /// How far L2 and R2 are pulled for the light, and when; which of them is shown, and
    /// since when. The beacon: since when, and its flashes.
    throttle: ([f32; 2], Option<Instant>),
    side: (usize, Option<Instant>),
    beacon: Option<(Instant, u64)>,
    /// When the blink last changed the colour (see [`light::APART`]).
    changed: Option<Instant>,
    /// What is shown instead of the driving, since when, and whether in its second half.
    alert: Option<(light::Alert, Instant, bool)>,
    /// What was shown before it.
    under: Option<[u8; 3]>,
    /// One waits to be shown (see [`light::APART`]), the driving's colour still on.
    waits: bool,
    /// The player lights as the layer last set them (0: never), ours while the pad has
    /// them, and since when the stars are shown so.
    leds_theirs: u8,
    leds: Option<u8>,
    /// Their brightness was ever told, or is not the full one: from then on it goes with them.
    dims: bool,
    stars: Option<(u8, bool, Instant)>,
    /// The colour last chosen for the bar, and whether no effect had anything to show.
    chosen: Option<[u8; 3]>,
    idle: bool,
    /// The bar without an effect, now: the default colour, None where it is the layer's own.
    bare: Option<[u8; 3]>,
    /// How much of the default colour a storm leaves (see [`light::calm`]), and when.
    calm: (f32, Option<Instant>),
    /// How much of the water's colour there is, and which it is (see [`By::water`]).
    wet: f32,
    water: ([u8; 3], bool),
    /// The last guard before the pad (see [`light::Turns`]), and when the bar was last to
    /// have a colour of ours.
    turns: light::Turns,
    mine: Option<Instant>,
    /// The end's own report went to the pad.
    bye: bool,
    /// The pad may play the ordinary rumble: its last report asked for it, or is not known.
    rumbling: bool,
    /// The launcher's rumble was taken out of what the pad got: it is due once the haptics end.
    hushed: bool,
    /// The pad's speaker is shut by us; how loud the launcher last had it (None: it never said).
    shut: bool,
    speaker: Option<u8>,
}

impl Out {
    const fn new() -> Out {
        Out {
            layer: 0,
            own: 0,
            last: Vec::new(),
            old: Vec::new(),
            asked: [FREE; 2],
            has: [None; 2],
            muted: false,
            late: None,
            word: Word { put: None, heard: [false; 2], right: [[0; 4]; 2], vain: [0; 2], gone: false },
            pid: 0,
            silent: false,
            refused: 0,
            theirs: None,
            assumed: false,
            set_up: false,
            shown: None,
            redo: false,
            blink: None,
            tint: None,
            flat: None,
            full: None,
            throttle: ([0.0; 2], None),
            side: (1, None),
            beacon: None,
            changed: None,
            alert: None,
            under: None,
            waits: false,
            leds_theirs: 0,
            dims: false,
            leds: None,
            stars: None,
            chosen: None,
            idle: false,
            bare: None,
            calm: (1.0, None),
            wet: 0.0,
            water: ([0; 3], false),
            turns: light::Turns::NEW,
            mine: None,
            bye: false,
            rumbling: true,
            hushed: false,
            shut: false,
            speaker: None,
        }
    }
}

static OUT: Mutex<Out> = Mutex::new(Out::new());
/// The program ends: nothing is changed or sent any more. Set with the lock held, where
/// it can be had, so nothing made under it before is sent after the end's own report.
static ENDED: AtomicBool = AtomicBool::new(false);
/// Reports made with the lock held that are not yet with the pad: ours, and the layer's
/// that are written without the lock. While there are, the end's report may come
/// before them, and the sending thread sends it again after them, as it ends.
static FLYING: AtomicU32 = AtomicU32::new(0);
static CHANGED: AtomicBool = AtomicBool::new(false);
/// For the log: the layer's reports changed and our own sent.
static COUNTS: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
/// How often the layer let go of both triggers on its own while the title wanted
/// something, and ours waited for it (for the 30 s line).
static MUTES: AtomicU32 = AtomicU32::new(0);
/// Another mod that has the light bar: 1 DualSense PS5, 2 DualSense+ (looked for by
/// the sending thread, once a second).
static OWNER: AtomicU8 = AtomicU8::new(0);
/// Said once in the log: 1 the layer's first colour, 2 none from it yet, 4 another mod
/// has the bar, 8 the layer's colour is black.
static SAID: AtomicU8 = AtomicU8::new(0);

fn say_once(bit: u8) -> bool {
    SAID.fetch_or(bit, Relaxed) & bit == 0
}

fn owner() -> Option<&'static str> {
    match OWNER.load(Relaxed) {
        1 => light::owner(Some(1), false),
        2 => light::owner(None, true),
        _ => None,
    }
}

/// Which other mod has the light bar now (see [`OWNER`]).
fn look_for_owner() -> u8 {
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleExW, GetProcAddress};
    // SAFETY: lookups of loaded modules; DualSense PS5's export is `extern "C" fn() -> u8`,
    // called while the reference taken here keeps its module loaded.
    let (ps5, plus) = unsafe {
        let mut module = std::ptr::null_mut();
        let ps5 = if GetModuleHandleExW(0, windows_sys::core::w!("dualsense-ps5.dll"), &mut module) == 0 || module.is_null() {
            None
        } else {
            let lights = GetProcAddress(module, c"dualsense_ps5_lights".as_ptr().cast());
            let ps5 = lights.map(|f| std::mem::transmute::<unsafe extern "system" fn() -> isize, extern "C" fn() -> u8>(f)());
            FreeLibrary(module);
            ps5
        };
        (ps5, !GetModuleHandleW(windows_sys::core::w!("DualSensePlus.asi")).is_null())
    };
    match light::owner(ps5, plus) {
        Some("DualSense PS5") => 1,
        Some(_) => 2,
        None => 0,
    }
}

fn lock() -> MutexGuard<'static, Out> {
    OUT.lock().unwrap_or_else(|e| e.into_inner())
}

/// The lock, if it comes within about a millisecond: for the script thread, which must
/// not wait, and for the program's end, where a thread may have gone holding it.
fn lock_soon() -> Option<MutexGuard<'static, Out>> {
    let start = Instant::now();
    loop {
        match OUT.try_lock() {
            Ok(out) => return Some(out),
            Err(TryLockError::Poisoned(e)) => return Some(e.into_inner()),
            Err(TryLockError::WouldBlock) if start.elapsed() < Duration::from_millis(1) => std::thread::yield_now(),
            Err(TryLockError::WouldBlock) => return None,
        }
    }
}

/// The title asked something new of a trigger.
pub(crate) fn title_changed() {
    CHANGED.store(true, Release);
}

impl Out {
    /// What the title wants of the triggers (`want`), unless the layer let go of them.
    fn wanted(&mut self, want: [Option<Bytes>; 2]) -> [Option<Bytes>; 2] {
        if CHANGED.swap(false, AcqRel) {
            self.muted = false;
        }
        if self.muted {
            return [None; 2];
        }
        want
    }

    /// What goes in the place of the layer's report `r`.
    fn take(&mut self, r: &mut [u8], c: usize, by: &By) {
        let layer = triggers(r, c);
        // Both let go although the title still wants something.
        let now = &by.now;
        let title = now.titles.iter().flatten().any(|t| *t != crate::trigger::Trigger::Off);
        CHANGED.store(false, Release);
        if layer == [Some(FREE); 2] && title && !now.wheel {
            if !self.muted {
                MUTES.fetch_add(1, Relaxed);
            }
            self.muted = true;
        } else if layer.iter().flatten().any(|b| *b != FREE) || !title {
            self.muted = false;
        }
        for i in 0..2 {
            if let Some(b) = layer[i] {
                self.asked[i] = b;
            }
        }
        self.silent = false;
        self.last.clear();
        self.last.extend_from_slice(r);
        crate::haptics::motors(motors(r, c));
        if r[c] & SPEAKER != 0 {
            self.speaker = Some(r[c + LOUD]);
        }
        let want = self.wanted(by.want);
        let to = std::array::from_fn(|i| match want[i] {
            Some(b) => Some(b),
            // The layer's own again, once ours has been on the pad.
            None => (layer[i].is_none() && self.has[i].is_some_and(|h| h != self.asked[i])).then_some(self.asked[i]),
        });
        if to != [None; 2] {
            set(r, c, to);
            COUNTS[0].fetch_add(1, Relaxed);
        }
        for i in 0..2 {
            self.has[i] = to[i].or(layer[i]).or(self.has[i]);
        }
        if to != [None; 2] || layer != [None; 2] {
            (self.word.put, self.word.heard, self.word.gone) = (Some(by.at), [false; 2], false);
        }
        // Its colour first: the blink is in it.
        if let Some(rgb) = light_of(r, c) {
            self.note(rgb);
        }
        let blink = self.blinking(by);
        self.light_in(r, c, blink, by.at);
        let (lights, level) = if r.len() >= c + 47 { (r[c + 1] & LEDS != 0, r[c + 38] & 0x01 != 0) } else { (false, false) };
        // Above 2 it is no brightness.
        if level && r[c + 42] < 3 {
            self.leds_theirs = self.leds_theirs & 0x3F | r[c + 42] << light::LEVEL;
            // Theirs is not the full one (LarpMoreBetter's): the stars have their own then.
            self.dims |= r[c + 42] != 0;
        }
        if lights {
            self.leds_theirs = self.leds_theirs & !0x3F | r[c + 43] & 0x3F;
        }
        // Its brightness alone would undo ours: with the lights then.
        if lights || level && self.dims && self.leds.is_some() {
            self.leds = self.starry(by);
            // The layer's own lights again where ours are gone; its brightness is not in it.
            if let Some(leds) = self.leds.or(self.dims.then_some(self.leds_theirs)) {
                put_leds(r, c, leds, self.dims);
            }
        }
        self.haptics_in(r, c, by);
    }

    /// What the haptics need of a report `r` that goes to the pad now: no ordinary rumble while they
    /// play, and the speaker shut where it has to be.
    fn haptics_in(&mut self, r: &mut [u8], c: usize, by: &By) {
        self.hushed = by.haptics && rumbles(r, c);
        if self.hushed {
            hush(r, c);
        }
        self.rumbling = rumbles(r, c);
        if by.shut && (!self.shut || r[c] & SPEAKER != 0) {
            put_speaker(r, c, 0);
        } else if self.shut && !by.shut && r[c] & SPEAKER == 0 {
            put_speaker(r, c, self.speaker.unwrap_or(LOUDEST));
        }
        self.shut = by.shut;
    }

    /// Whether the pad has to be told: no rumble any more, as the haptics play now, or the launcher's
    /// again, as they have ended; and the speaker likewise.
    fn haptics_due(&self, by: &By) -> bool {
        let Some(c) = common(&self.last) else { return false };
        by.shut != self.shut || if by.haptics { self.rumbling } else { self.hushed && motors(&self.last, c) != [0.0; 2] }
    }

    /// The player lights as `by` has them; None: the layer's own.
    fn starry(&mut self, by: &By) -> Option<u8> {
        let seen = by.seen;
        if self.own == 0 || by.owner.is_some() || by.now.paused || seen.stars == 0 {
            self.stars = None;
            return (self.own != 0 && by.owner.is_none() && by.starry).then_some(0x20);
        }
        let since = match self.stars {
            Some((n, lost, since)) if (n, lost) == (seen.stars, seen.lost) => since,
            _ => by.at,
        };
        self.stars = Some((seen.stars, seen.lost, since));
        // The pad keeps a level until it is told another one, also from a game that crashed.
        self.dims = true;
        Some(light::stars(seen.stars, seen.lost, by.at.saturating_duration_since(since)) | seen.dim << light::LEVEL)
    }

    /// The player lights a report of our own must carry, as [`Out::light_due`].
    fn leds_due(&self, ours: Option<u8>) -> Option<u8> {
        match ours {
            Some(leds) => (self.leds != Some(leds)).then_some(leds),
            None => self.leds.map(|_| self.leds_theirs),
        }
    }

    /// The layer's light bar colour.
    fn note(&mut self, rgb: [u8; 3]) {
        if (self.theirs.is_none() || self.assumed) && say_once(1) {
            tracing::info!("light bar: the layer's colour is {}, {}, {}", rgb[0], rgb[1], rgb[2]);
        }
        (self.theirs, self.assumed) = (Some(rgb), false);
    }

    /// The light bar's colour as `by` has it (None: the layer's own): that of the first
    /// effect, in the player's order, that has something to show, as bright as is chosen.
    fn blinking(&mut self, by: &By) -> Option<[u8; 3]> {
        let ours = self.own != 0 && by.owner.is_none();
        let base = self.base(by, ours);
        self.bare = base;
        if self.idle {
            // What comes now begins from the default colour as it is by now: a lightning
            // fades into the dark that the storm leaves, not into what was there before.
            self.chosen = base;
        }
        let effect = self.choose(by);
        self.idle = effect.is_none();
        self.chosen = effect.or(base);
        let dimmed = ours && by.look.bright < 100;
        if dimmed && self.theirs.is_none() {
            (self.theirs, self.assumed) = (Some(light::DEFAULT), true);
        }
        // Dimmed on the way out only: everything here goes by the colours as they are.
        let out = match self.chosen.or(self.theirs.filter(|_| dimmed)) {
            Some(rgb) if dimmed => Some(light::dim(rgb, by.look.bright)),
            _ => self.chosen,
        };
        if !ours || self.mine.is_none_or(|t| by.at.saturating_duration_since(t) > Duration::from_secs(1)) {
            // The layer's own colours are its own matter, however they flash.
            self.turns = light::Turns::none(self.shown.or(self.theirs));
            if !ours || out.is_none() {
                return out;
            }
        }
        self.mine = out.map(|_| by.at).or(self.mine);
        // What would flash too fast waits, whatever is behind it.
        match out.or(self.theirs) {
            Some(rgb) if self.turns.then(rgb, by.at).is_none() => self.shown,
            _ => out,
        }
    }

    /// The pad gets this colour.
    fn show(&mut self, rgb: [u8; 3], at: Instant) {
        self.turns = self.turns.then(rgb, at).unwrap_or(self.turns);
        self.shown = Some(rgb);
    }

    /// The light bar without an effect: the default colour, None where it is the layer's own; the water
    /// colour while the player is in water. Both go dark during a storm, if that is enabled, and return
    /// after it; a storm has no effect under water.
    fn base(&mut self, by: &By, ours: bool) -> Option<[u8; 3]> {
        let passed = self.calm.1.map_or(0.0, |t| by.at.saturating_duration_since(t).as_secs_f32());
        let calm = light::calm(self.calm.0, passed, by.seen.storm, by.seen.bolt.is_some());
        self.calm = (calm, Some(by.at));
        self.wet = light::soaked(self.wet, passed, by.water.is_some());
        self.water = by.water.unwrap_or(self.water);
        let base = by.look.base.filter(|_| ours);
        // In steps, as each is a report of our own.
        let [calm, wet] = [calm, self.wet].map(|v| (v * 16.0).round() / 16.0);
        let as_it_is = !ours || calm >= 1.0 && wet <= 0.0;
        if (base.is_some() || !as_it_is) && self.theirs.is_none() {
            // For when it is off again, or the mod leaves.
            (self.theirs, self.assumed) = (Some(light::DEFAULT), true);
        }
        if as_it_is {
            return base;
        }
        let lit = |rgb: [u8; 3], share: f32| rgb.map(|v| f32::from(v) * share);
        let land = lit(base.or(self.theirs).unwrap_or([0; 3]), calm);
        let (rgb, under) = self.water;
        Some(light::mix(land, lit(rgb, if under { 1.0 } else { calm }), wet))
    }

    fn choose(&mut self, by: &By) -> Option<[u8; 3]> {
        let alerts = self.own != 0 && by.owner.is_none() && !by.now.paused;
        // In the water its colour is there without an effect: nothing of what comes after it is.
        let order = by.look.order.split(|e| by.water.is_some() && *e == light::Effect::Water).next().unwrap_or(&[]);
        let drive = order.iter().position(|e| *e == light::Effect::Drive);
        let first = |of: &[light::Effect]| if alerts { of.iter().find_map(|e| light::Alert::of(*e, by.seen)) } else { None };
        let (before, after) = order.split_at(drive.unwrap_or(order.len()));
        let (before, after) = (first(before), first(after));
        // Their hands are the last: whatever else the bar has to show comes before them.
        let after = after.or(by.seen.hands.filter(|_| alerts).map(|_| light::Alert::Hands));
        if let Some(a) = before {
            return Some(self.alarm(by, a));
        }
        // Whatever comes next waits until a colour just changed has been there long enough.
        if (self.alert.is_some() || self.waits) && self.own != 0 && !self.may(by.at) {
            return after.map(|a| self.alarm(by, a)).or(self.chosen);
        }
        let waited = std::mem::take(&mut self.waits);
        if after.is_none() && (self.alert.take().is_some() || waited) {
            self.changed = Some(by.at);
        }
        if drive.is_none() {
            (self.blink, self.tint, self.beacon) = (None, None, None);
        } else if let Some(rgb) = self.driving(by) {
            if self.alert.take().is_some() {
                self.changed = Some(by.at);
            }
            return Some(rgb);
        }
        after.map(|a| self.alarm(by, a))
    }

    /// Whether the colour may change again (see [`light::APART`]).
    fn may(&self, at: Instant) -> bool {
        self.changed.is_none_or(|t| at.saturating_duration_since(t) >= light::APART)
    }

    /// The colour of `a`, which is shown now.
    fn alarm(&mut self, by: &By, a: light::Alert) -> [u8; 3] {
        // An alert that fades out gradually fades to what follows it. What was shown before may be the engine
        // colour of a car the player is no longer in, or the other character's colour, which persists.
        let next = (a.over() > 0 && self.alert.is_none_or(|(was, ..)| was != a)).then(|| self.driving(by).or(self.bare));
        // The driving's is over; it begins anew after this.
        (self.blink, self.tint, self.beacon) = (None, None, None);
        if self.theirs.is_none() {
            // For when it is over: what the bar goes back to.
            (self.theirs, self.assumed) = (Some(light::DEFAULT), true);
        }
        let (since, second) = match self.alert {
            Some((was, since, second)) if was.is(a) => {
                let turn = a.half().is_some_and(|half| self.changed.is_none_or(|t| by.at.saturating_duration_since(t) >= half));
                (since, second != turn)
            }
            // Another: not before what is shown has been there long enough.
            _ if !self.may(by.at) => {
                self.waits = self.alert.is_none();
                return self.chosen.or(self.theirs).unwrap_or([0; 3]);
            }
            was => {
                if let light::Alert::Flash(_, flash, long) = a {
                    static SAID: AtomicU32 = AtomicU32::new(0);
                    if SAID.fetch_add(1, Relaxed) < 200 {
                        tracing::info!("light bar: shows {flash:?}{}", if long { ", three times" } else { "" });
                    }
                }
                // One lightning after another, or one flash: what was there before them comes back.
                if !matches!((was, a), (Some((light::Alert::Bolt(..), ..)), light::Alert::Bolt(..)) | (Some((light::Alert::Flash(..), ..)), light::Alert::Flash(..))) {
                    self.under = self.chosen.or(self.theirs);
                }
                (by.at, false)
            }
        };
        self.waits = false;
        if let Some(next) = next {
            self.under = next.or(self.theirs);
        }
        if self.alert.is_none_or(|(was, _, half)| (was, half) != (a, second)) {
            self.changed = Some(by.at);
        }
        self.alert = Some((a, since, second));
        // In time with the heart in R2, not with when the bar came to it.
        let since = match by.seen.hands {
            Some(ms) if a == light::Alert::Hands => Duration::from_millis(ms),
            _ => by.at.saturating_duration_since(since),
        };
        a.colour(&by.look, second, since, self.under.unwrap_or([0; 3]))
    }

    /// In a boat and in the air: the throttle's colours over what the bar shows without it, or
    /// the beacon.
    fn craft(&mut self, by: &By, craft: light::Craft) -> Option<[u8; 3]> {
        if self.theirs.is_none() {
            (self.theirs, self.assumed) = (Some(light::DEFAULT), true);
        }
        let under = self.bare.or(self.theirs).unwrap_or([0; 3]);
        if craft == light::Craft::Beacon {
            let (since, flashes) = self.beacon.unwrap_or((by.at, 0));
            let ms = by.at.saturating_duration_since(since).as_millis() as u64;
            let now = ms / light::TURN + 1;
            if now != flashes {
                // What comes next leaves it its time.
                self.changed = Some(by.at);
            }
            self.beacon = Some((since, now));
            return Some(light::beacon(by.look.beacon, under, ms));
        }
        let pulls = if by.fresh { by.now.pulls } else { [0; 2] };
        let (was, at) = self.throttle;
        let pulled = light::pulled(was, pulls, at.map_or(0.0, |t| by.at.saturating_duration_since(t).as_secs_f32()));
        self.throttle = (pulled, Some(by.at));
        // The one pulled further; pulled in turn quickly, the colours do not flicker.
        let side = usize::from(pulls[1] > pulls[0]);
        if pulls[0] != pulls[1] && side != self.side.0 && self.side.1.is_none_or(|t| by.at.saturating_duration_since(t) >= light::SIDES) {
            self.side = (side, Some(by.at));
        }
        light::throttle(pulled, self.side.0, by.look.throttle, under)
    }

    /// The driving's: the blink's while there is one, else the engine speed's.
    fn driving(&mut self, by: &By) -> Option<[u8; 3]> {
        if let Some(craft) = by.craft.filter(|_| self.own != 0 && by.owner.is_none()) {
            return self.craft(by, craft);
        }
        (self.throttle, self.beacon) = (([0.0; 2], None), None);
        let rev = by.rev.filter(|_| self.own != 0 && by.owner.is_none());
        self.tint = rev.and_then(|r| r.t).map(|t| match self.tint {
            Some((was, at)) if (t - was).abs() < light::APART_T || by.at.saturating_duration_since(at) < light::STEP => (was, at),
            _ => (t, by.at),
        });
        if rev.is_some() && say_once(16) {
            tracing::info!("light bar: follows the engine's speed");
        }
        if rev.is_some() && self.theirs.is_none() {
            // For when it is over: what the bar goes back to.
            (self.theirs, self.assumed) = (Some(light::DEFAULT), true);
        }
        let was = self.flat.is_some_and(|f| f.0);
        self.flat = rev.and_then(|r| r.flat).map(|share| match self.flat {
            Some((on, at)) if on == light::over(share, was) || by.at.saturating_duration_since(at) < light::APART => (on, at),
            _ => (light::over(share, was), by.at),
        });
        let base = match self.flat {
            Some((true, _)) => Some(by.look.shift),
            _ => self.tint.map(|t| light::tint(t.0, by.look.revs)),
        };
        self.blink_over(by, rev, base.or(by.look.base)).or(base)
    }

    /// The light bar's colour while a pedal is held full or the engine is near its redline,
    /// over `base` (None: the layer's own), or None. The former as `by` has it (None: the
    /// layer's own). Not where another mod has the bar, nor where the layer has no colour
    /// to blink in, nor while the pedals are not read, nor without a handle of our own
    /// to put the colour back on. No two changes come closer than [`light::APART`]: the
    /// dark half lasts that long at least, even when the blink is to end.
    fn blink_over(&mut self, by: &By, rev: Option<light::Rev>, base: Option<[u8; 3]>) -> Option<[u8; 3]> {
        if self.own == 0 {
            self.blink = None;
            return None;
        }
        let p = if by.level == 0 || !by.fresh { None } else { light::pedal(&by.now, self.full) };
        self.full = p;
        // The engine's speed shown: full gas is no news beside it. The brake comes first.
        let p = p.filter(|p| *p != Pedal::Gas || rev.is_none());
        let shift = light::shift(rev, self.blink.is_some_and(|b| b.pedal == Pedal::Shift));
        let p = p.or(shift.then_some(Pedal::Shift));
        if p.is_some() && self.theirs.is_none() && by.owner.is_none() {
            if say_once(2) {
                tracing::info!("light bar: no colour from the layer, so it blinks in the pad's default blue");
            }
            (self.theirs, self.assumed) = (Some(light::DEFAULT), true);
        }
        // On a bar kept dark by choice, the launcher's colour is what the layer has.
        let dark = base == Some([0; 3]) && self.tint.is_none();
        let theirs = self.theirs.filter(|rgb| dark && *rgb != [0; 3]);
        let of = |p: Pedal| by.look.of(p).or(theirs);
        // What it blinks in: its own colour, else what is shown without it.
        let own = p.and_then(of).or(base).or(self.theirs);
        let theirs = own.filter(|rgb| *rgb != [0; 3]);
        let p = match (p, theirs, by.owner) {
            (Some(_), _, Some(owner)) => {
                if say_once(4) {
                    tracing::info!("light bar: {owner} has it, so it does not blink");
                }
                None
            }
            (Some(_), None, _) => {
                if say_once(8) {
                    tracing::info!("light bar: its colour is black, so it does not blink");
                }
                None
            }
            _ => p,
        };
        let since = self.changed.map(|t| by.at.saturating_duration_since(t));
        let may = since.is_none_or(|s| s >= light::APART);
        match (self.blink, p) {
            (None, None) => return None,
            (None, Some(_)) if !may => return None,
            (None, Some(pedal)) => {
                self.blink = Some(Blink { pedal, dark: of(pedal).is_none(), level: if pedal == Pedal::Shift { by.look.shift_level } else { by.level }, lit: of(pedal) });
                self.changed = Some(by.at);
            }
            // In the bright half the layer's colour is on: it ends without a change.
            (Some(b), None) if !b.dark && b.lit.is_none() => {
                self.blink = None;
                return None;
            }
            (Some(_), None) if may => {
                self.blink = None;
                self.changed = Some(by.at);
                return None;
            }
            (Some(_), None) => {}
            // How dark stays as it began, until the next blink.
            (Some(mut b), Some(pedal)) => {
                b.pedal = pedal;
                if since.is_none_or(|s| s >= light::half(pedal)) {
                    b.dark = !b.dark;
                    // Another pedal's colour with the change, not between two.
                    b.lit = of(pedal);
                    self.changed = Some(by.at);
                }
                self.blink = Some(b);
            }
        }
        let b = self.blink?;
        let lit = b.lit.or(base).or(self.theirs).unwrap_or([0; 3]);
        Some(light::shade(lit, b.level, b.dark))
    }

    /// The layer's own report `r`: where it sets the light bar, the blink's colour in it.
    fn light_in(&mut self, r: &mut [u8], c: usize, blink: Option<[u8; 3]>, at: Instant) {
        let Some(rgb) = light_of(r, c) else { return };
        if let Some(b) = blink.filter(|b| *b != rgb) {
            put_light(r, c, b);
        }
        self.show(blink.unwrap_or(rgb), at);
        self.redo = false;
    }

    /// The colour a report of our own must carry: the blink's, where the pad has
    /// another; the layer's again, once the blink is over.
    fn light_due(&self, blink: Option<[u8; 3]>) -> Option<[u8; 3]> {
        if self.redo {
            return blink.or(self.theirs);
        }
        match blink {
            Some(b) => (self.shown != Some(b)).then_some(b),
            None => self.theirs.filter(|t| self.shown.is_some_and(|s| s != *t)),
        }
    }

    /// Every report of the pad states what its triggers are playing. A report from another program may have
    /// cleared this mod's effects (observed under a parachute, where none was felt): they are then due again.
    fn listen(&mut self, by: &By) {
        // Time for the pad to have them and to say so; that it has them may be heard before.
        let wait = Duration::from_millis(if self.last.first() == Some(&0x31) { 40 } else { 15 });
        let Some((plays, put)) = by.plays.zip(self.word.put) else { return };
        let settled = by.at.saturating_duration_since(put) >= wait;
        for i in 0..2 {
            let Some(kind) = self.has[i].as_ref().and_then(kind_of).filter(|&kind| kind > 0 && by.want[i].is_some()) else { continue };
            if plays[i] == kind {
                if !std::mem::replace(&mut self.word.heard[i], true) {
                    let right = &mut self.word.right[i][usize::from(kind)];
                    *right = right.saturating_add(1);
                }
                self.word.vain[i] = 0;
            } else if settled && self.word.right[i][usize::from(kind)] >= 2 && self.word.vain[i] < 20 {
                self.has[i] = Some(GONE);
                self.word.gone = true;
                if LOST.fetch_add(1, Relaxed) == 0 {
                    tracing::info!("pad: {} let go of ours by itself (it was to have {kind}, it plays {}): sent again", ["L2", "R2"][i], plays[i]);
                }
            }
        }
    }

    /// The report to send on our own, when one is due.
    fn due(&mut self, by: &By) -> Option<Vec<u8>> {
        if ENDED.load(Acquire) || self.own == 0 || self.last.is_empty() {
            return None;
        }
        self.listen(by);
        let want = self.wanted(by.want);
        let to: [Bytes; 2] = std::array::from_fn(|i| want[i].unwrap_or(self.asked[i]));
        let blink = self.blinking(by);
        let light = self.light_due(blink);
        let triggers = (0..2).any(|i| self.has[i].unwrap_or(FREE) != to[i]);
        let starry = self.starry(by);
        let leds = self.leds_due(starry).filter(|_| common(&self.last).is_some_and(|c| self.last.len() >= c + 47));
        let haptics = self.haptics_due(by);
        if !triggers && light.is_none() && leds.is_none() && !haptics {
            self.late = None;
            return None;
        }
        // The layer is given a moment: it mostly has the same news to tell. Not
        // while a car starts: its second click has to be there in time.
        let hurry = by.now.starting.is_some() || self.word.gone || haptics;
        if !hurry && by.at.saturating_duration_since(*self.late.get_or_insert(by.at)) < Duration::from_millis(10) {
            return None;
        }
        self.late = None;
        if let Some(rgb) = light {
            self.show(rgb, by.at);
            self.redo = false;
        }
        COUNTS[1].fetch_add(1, Relaxed);
        let mut r = if triggers {
            let gone = self.has.map(|h| h == Some(GONE));
            self.has = to.map(Some);
            self.word.vain = std::array::from_fn(|i| if self.word.gone { self.word.vain[i] + u8::from(gone[i]) } else { 0 });
            (self.word.put, self.word.heard, self.word.gone) = (Some(by.at), [false; 2], false);
            self.again(to, true, light)
        } else {
            self.light_only(light, true)
        };
        if let Some(leds) = leds {
            self.leds = starry;
            put_leds(&mut r, common(&self.last).unwrap_or(1), leds, self.dims);
        }
        if light.is_some() && self.assumed && !std::mem::replace(&mut self.set_up, true) {
            // As VODKA and Linux do it once: the pad lets go of the bar, dark for a moment.
            let c = common(&r).unwrap_or(1);
            if r.len() >= c + 47 {
                r[c + 38] |= 0x02;
                r[c + 41] = 0x02;
                seal(&mut r, c);
            }
        }
        let c = common(&r).unwrap_or(1);
        self.haptics_in(&mut r, c, by);
        Some(r)
    }

    /// The layer's last report with other triggers, its lights left out but for
    /// the light bar's colour `light`, where one is given.
    fn again(&self, to: [Bytes; 2], motors: bool, light: Option<[u8; 3]>) -> Vec<u8> {
        let mut r = self.last.clone();
        let c = common(&r).unwrap_or(1);
        r[c] &= 3;
        r[c + 1] = 0;
        // The second set's light flags too (brightness, light bar setup): with them the
        // layer's setup was sent again, and a launcher's dynamic light went out (issue
        // #5). Its rumble flag (0x04, newer firmware) stays, with the motors.
        if let Some(flags) = r.get_mut(c + 38) {
            *flags &= !0x03;
        }
        if !motors {
            r[c + 2] = 0;
            r[c + 3] = 0;
        }
        if let Some(rgb) = light.filter(|_| r.len() >= c + 47) {
            r[c + 1] = 0x04;
            r[c + 44..c + 47].copy_from_slice(&rgb);
        }
        set(&mut r, c, to.map(Some));
        r
    }

    /// The layer's last report with nothing new in it but the light bar's colour `rgb`: no
    /// flag for the triggers or the other lights, so the pad leaves them as they are. With
    /// `motors` the rumble's own flags stay as the layer has them: without them the pad
    /// stops a rumble at once. Not as the mod leaves: nothing old is started again then.
    fn light_only(&self, rgb: Option<[u8; 3]>, motors: bool) -> Vec<u8> {
        let mut r = self.last.clone();
        let c = common(&r).unwrap_or(1);
        r[c] &= if motors { 3 } else { 0 };
        r[c + 1] = if rgb.is_some() { 0x04 } else { 0 };
        if let Some(flags) = r.get_mut(c + 38) {
            *flags &= if motors { !0x03 } else { !0x07 };
        }
        if let Some(rgb) = rgb.filter(|_| r.len() >= c + 47) {
            r[c + 44..c + 47].copy_from_slice(&rgb);
        }
        seal(&mut r, c);
        r
    }

    /// The report the mod ends with: both triggers let go (and the motors still, as
    /// before) where ours are on the pad; else only the layer's colour back, where it
    /// blinked, the motors left alone. None: nothing to put right.
    fn farewell(&self) -> Option<Vec<u8>> {
        if self.own == 0 || self.last.is_empty() {
            return None;
        }
        let light = self.light_due(None);
        let r = if self.has.iter().any(|h| h.is_some_and(|b| b != FREE)) {
            Some(self.with_leds(self.again([FREE; 2], false, light)))
        } else {
            self.lights_back()
        };
        // Where Windows still has the pad open, its speaker stays shut.
        if !self.shut || crate::haptics::shuts() {
            return r;
        }
        let mut r = r.unwrap_or_else(|| self.light_only(None, false));
        let c = common(&r).unwrap_or(1);
        put_speaker(&mut r, c, self.speaker.unwrap_or(LOUDEST));
        Some(r)
    }

    /// The layer's own colour and player lights, where the pad has ours; None: it has not.
    fn lights_back(&self) -> Option<Vec<u8>> {
        let light = self.light_due(None);
        (light.is_some() || self.leds.is_some()).then(|| self.with_leds(self.light_only(light, false)))
    }

    /// `r` with the layer's own player lights, where the pad has ours.
    fn with_leds(&self, mut r: Vec<u8>) -> Vec<u8> {
        if let Some(leds) = self.leds_due(None) {
            let c = common(&r).unwrap_or(1);
            put_leds(&mut r, c, leds, self.dims);
        }
        r
    }

    /// The pad has the farewell.
    fn said_bye(&mut self) {
        self.has = self.has.map(|h| h.map(|_| FREE));
        (self.shown, self.redo) = (self.theirs.or(self.shown), false);
        (self.blink, self.alert, self.waits) = (None, None, false);
        (self.leds, self.shut) = (None, false);
    }

    /// The program ends, with the lock held: the report to end with, once (None: it had
    /// ended, or nothing is to be put right).
    fn ending(&mut self) -> Option<Vec<u8>> {
        if ENDED.swap(true, AcqRel) {
            return None;
        }
        self.farewell()
    }

    /// The end's report has gone to the pad (`sent`). While reports made before are still
    /// on their way, it may be overtaken: then nothing is taken as put right, and the
    /// sending thread sends what is still due after them (see [`FLYING`]).
    fn ended(&mut self, sent: bool) {
        self.bye = sent;
        if sent && FLYING.load(Acquire) == 0 {
            self.said_bye();
        }
    }

    /// What the sending thread sends as it ends, after the reports made before the end:
    /// the end's report where none went; else only the layer's colour, where it is still
    /// not on the pad. The triggers are not let go again so late: a new copy may have
    /// set them by then.
    fn last_word(&mut self) -> Option<Vec<u8>> {
        let r = match self.bye {
            false => self.farewell(),
            true if self.own != 0 && !self.last.is_empty() => self.lights_back(),
            true => None,
        };
        self.said_bye();
        r
    }

    /// Takes the pad behind the layer's handle `h` for its own.
    unsafe fn open(&mut self, h: HANDLE, pid: u16, bluetooth: bool) {
        self.close();
        unsafe {
            let (me, mut own) = (GetCurrentProcess(), std::ptr::null_mut());
            if DuplicateHandle(me, h, me, &mut own, 0, 0, DUPLICATE_SAME_ACCESS) != 0 {
                self.own = own as usize;
            }
        }
        (self.layer, self.pid, self.rumbling, self.shut) = (h as usize, pid, true, false);
        tracing::info!("pad: {} over {}", name(pid), if bluetooth { "Bluetooth" } else { "USB" });
    }

    /// Our report `r` may not be with the pad: what it set is due again on the next handle.
    fn lost(&mut self, r: &[u8]) {
        let Some(c) = common(r) else { return };
        if light_of(r, c).is_some() {
            self.redo = true;
        }
        if r[c + 1] & LEDS != 0 {
            self.leds = Some(!0);
        }
        if triggers(r, c) != [None; 2] {
            self.has = [Some([!0; 11]); 2];
        }
    }

    fn close(&mut self) {
        if self.own != 0 {
            self.old.push(self.own);
        }
        // The light bar's colours stay: the layer's comes back on the next handle, and ours
        // is due again on it.
        self.redo |= self.shown.is_some() && self.shown != self.theirs;
        (self.own, self.layer, self.asked, self.has, self.pid) = (0, 0, [FREE; 2], [None; 2], 0);
        self.set_up = false;
        self.leds = self.leds.map(|_| !0);
    }
}

/// The product of the DualSense behind `h` (0: something else). Asked each time:
/// a number of a closed handle can come back as another file's.
unsafe fn pad_of(h: HANDLE) -> u16 {
    if cfg!(feature = "fakepad") {
        return 0x0DF2;
    }
    unsafe {
        if matches!(GetFileType(h), FILE_TYPE_DISK | FILE_TYPE_PIPE) {
            return 0;
        }
        let mut a = HIDD_ATTRIBUTES { Size: size_of::<HIDD_ATTRIBUTES>() as u32, ..Default::default() };
        let ok = HidD_GetAttributes(h, &mut a) && a.VendorID == 0x054C && matches!(a.ProductID, 0x0CE6 | 0x0DF2);
        if ok { a.ProductID } else { 0 }
    }
}

type WriteFn = unsafe extern "system" fn(HANDLE, *const u8, u32, *mut u32, *mut OVERLAPPED) -> i32;
/// The layer's import, and SDL's (a layer may write through it).
static WRITE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// Changed reports wait here until the pad has them: long after the layer's call.
const KEPT: usize = 64;
static ROOM: [AtomicUsize; KEPT] = [const { AtomicUsize::new(0) }; KEPT];
static NEXT: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn write<const N: usize>(h: HANDLE, b: *const u8, n: u32, got: *mut u32, o: *mut OVERLAPPED) -> i32 {
    let _inside = crate::unload::Inside::enter();
    let _timed = crate::cost::Timed::start(crate::cost::Site::Write);
    let real = unsafe { std::mem::transmute::<usize, WriteFn>(WRITE[N].load(Acquire)) };
    // Every file the program writes comes by here: first what costs nothing.
    if b.is_null() || !(33..=LONGEST as u32).contains(&n) || !matches!(unsafe { *b }, 0x02 | 0x31) || ENDED.load(Relaxed) {
        return unsafe { real(h, b, n, got, o) };
    }
    unsafe {
        let error = GetLastError();
        let report = std::slice::from_raw_parts(b, n as usize);
        let pid = pad_of(h);
        let Some(c) = common(report).filter(|_| pid != 0) else {
            SetLastError(error);
            return real(h, b, n, got, o);
        };
        let mut out = lock();
        // It ended while this waited for the lock: the end's report is the last of ours.
        if ENDED.load(Acquire) {
            drop(out);
            SetLastError(error);
            return real(h, b, n, got, o);
        }
        if out.layer != h as usize {
            out.open(h, pid, c == 3);
        }
        let i = NEXT.fetch_add(1, Relaxed) % KEPT;
        let mut room = ROOM[i].load(Acquire);
        if room == 0 {
            room = Box::leak(Box::new([0u8; LONGEST])).as_mut_ptr() as usize;
            ROOM[i].store(room, Release);
        }
        let mine = std::slice::from_raw_parts_mut(room as *mut u8, n as usize);
        mine.copy_from_slice(report);
        out.take(mine, c, &By::live(Instant::now()));
        SetLastError(error);
        if o.is_null() {
            // It waits for the pad: not with the lock.
            FLYING.fetch_add(1, AcqRel);
            drop(out);
            let done = real(h, mine.as_ptr(), n, got, o);
            FLYING.fetch_sub(1, AcqRel);
            return done;
        }
        let done = real(h, mine.as_ptr(), n, got, o);
        let error = GetLastError();
        drop(out);
        SetLastError(error);
        done
    }
}

/// A report that sets nothing, to start from: flags 0 leave the motors alone.
fn blank(bluetooth: bool, length: usize) -> Vec<u8> {
    let mut r = vec![0; length.max(if bluetooth { 78 } else { 48 }).min(LONGEST)];
    if bluetooth {
        (r[0], r[2]) = (0x31, 0x10);
    } else {
        r[0] = 2;
    }
    r
}

/// How long the pad's output reports are (0: not told).
unsafe fn output_length(h: HANDLE) -> usize {
    unsafe { lengths(h).1 }
}

/// The length of the pad's input and output reports (0: not known).
unsafe fn lengths(h: HANDLE) -> (usize, usize) {
    if cfg!(feature = "fakepad") {
        return (64, 64);
    }
    unsafe {
        let mut data = 0;
        if !HidD_GetPreparsedData(h, &mut data) {
            return (0, 0);
        }
        let mut caps: HIDP_CAPS = std::mem::zeroed();
        let ok = HidP_GetCaps(data, &mut caps) == HIDP_STATUS_SUCCESS;
        HidD_FreePreparsedData(data);
        if ok { (usize::from(caps.InputReportByteLength), usize::from(caps.OutputReportByteLength)) } else { (0, 0) }
    }
}

/// The layer has just read `report` from the DualSense `pid` behind `h`. It may
/// write nothing to it until something rumbles; the triggers do not wait for that.
///
/// # Safety
/// `h` is the layer's open handle.
pub(crate) unsafe fn seen(h: HANDLE, pid: u16, report: &[u8]) -> bool {
    let bluetooth = match (report.first(), report.len()) {
        (Some(0x01), 64) => false,
        (Some(0x31), 78..) => true,
        _ => return false,
    };
    // Busy: the next report will do.
    let Ok(mut out) = OUT.try_lock() else { return false };
    if out.own != 0 || out.refused == h as usize || !matches!(pid, 0x0CE6 | 0x0DF2) || ENDED.load(Relaxed) {
        return out.own != 0 && out.layer == h as usize;
    }
    let length = unsafe { output_length(h) };
    if length == 0 {
        out.refused = h as usize;
        return false;
    }
    unsafe { out.open(h, pid, bluetooth) };
    out.last = blank(bluetooth, length);
    out.silent = true;
    true
}

/// The pad, when the layer reads and writes it where no import of its shows it (VODKA
/// since 0.7.7 at times, until it is plugged in again): one of the DualSenses that are
/// plugged in, opened by us.
fn find() {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList,
        SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
    };
    use windows_sys::Win32::Devices::HumanInterfaceDevice::HidD_GetHidGuid;
    use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    if cfg!(feature = "fakepad") {
        return;
    }
    // SAFETY: plain Win32 calls with buffers of their sizes; what is opened and not
    // kept is closed.
    unsafe {
        let mut hid = std::mem::zeroed();
        HidD_GetHidGuid(&mut hid);
        let set = SetupDiGetClassDevsW(&hid, std::ptr::null(), std::ptr::null_mut(), DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
        if set == -1 {
            return;
        }
        for i in 0..64 {
            let mut one: SP_DEVICE_INTERFACE_DATA = std::mem::zeroed();
            one.cbSize = size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
            if SetupDiEnumDeviceInterfaces(set, std::ptr::null(), &hid, i, &mut one) == 0 {
                break;
            }
            // Room for a long path, aligned for the struct.
            let mut room = [0u64; 256];
            let detail = room.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            let ok = SetupDiGetDeviceInterfaceDetailW(set, &one, detail, size_of_val(&room) as u32, std::ptr::null_mut(), std::ptr::null_mut());
            if ok == 0 {
                continue;
            }
            let h = CreateFileW(
                (&raw const (*detail).DevicePath).cast(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            );
            if h == INVALID_HANDLE_VALUE {
                continue;
            }
            let (pid, length) = (pad_of(h), output_length(h));
            let mut out = lock();
            if pid == 0 || length == 0 || out.own != 0 || ENDED.load(Relaxed) {
                drop(out);
                CloseHandle(h);
                continue;
            }
            // Over Bluetooth its reports are the long ones.
            let bluetooth = length > 64;
            tracing::info!("pad: none seen from the layer, so opened by the mod");
            // Kept open: its number is the layer's in `open`, and no other file gets it.
            out.open(h, pid, bluetooth);
            out.last = blank(bluetooth, length);
            out.silent = true;
            break;
        }
        SetupDiDestroyDeviceInfoList(set);
    }
}

/// The mod's own reads of the pad, while the layer's reads do not show it (it opened
/// the pad itself, or the pad is read where no import shows it, as by SDL): its
/// triggers and buttons.
struct Reader {
    /// The handle the reports are sent on; the reads have one of their own.
    of: usize,
    h: HANDLE,
    pid: u16,
    event: HANDLE,
    o: Box<OVERLAPPED>,
    /// One report long: a longer read can bring several at once.
    room: Vec<u8>,
    pending: bool,
}

impl Reader {
    fn open(of: usize, pid: u16) -> Option<Self> {
        use windows_sys::Win32::Foundation::{GENERIC_READ, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, ReOpenFile};
        // SAFETY: our own open handle; what is made here is closed in `drop`.
        unsafe {
            let h = ReOpenFile(of as HANDLE, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, FILE_FLAG_OVERLAPPED);
            if h == INVALID_HANDLE_VALUE || h.is_null() {
                return None;
            }
            let length = lengths(h).0;
            let event = if (10..=1024).contains(&length) { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) } else { std::ptr::null_mut() };
            if event.is_null() {
                CloseHandle(h);
                return None;
            }
            Some(Reader { of, h, pid, event, o: Box::new(std::mem::zeroed()), room: vec![0; length], pending: false })
        }
    }

    /// Takes the reports that have come; false when the pad does not answer.
    fn poll(&mut self) -> bool {
        // SAFETY: our own handle, event, OVERLAPPED and buffer, kept until the read ends.
        unsafe {
            for _ in 0..64 {
                if !self.pending {
                    *self.o = std::mem::zeroed();
                    // The low bit: the end of it is not told to a port.
                    self.o.hEvent = (self.event as usize | 1) as HANDLE;
                    if ReadFile(self.h, self.room.as_mut_ptr(), self.room.len() as u32, std::ptr::null_mut(), &mut *self.o) == 0
                        && GetLastError() != ERROR_IO_PENDING
                    {
                        return false;
                    }
                    self.pending = true;
                }
                let mut got = 0;
                if GetOverlappedResult(self.h, &*self.o, &mut got, 0) == 0 {
                    return GetLastError() == ERROR_IO_INCOMPLETE;
                }
                self.pending = false;
                // Only whole reports, one at a time.
                let size = self.room.len();
                if got as usize == size {
                    crate::pad::own_report(self.pid, &mut self.room);
                }
            }
        }
        true
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        crate::pad::own_ended();
        // SAFETY: our own handles; a read still running is ended before its buffer goes.
        unsafe {
            if self.pending {
                CancelIoEx(self.h, &*self.o);
                let mut got = 0;
                // A driver that never ends the read: its buffer, OVERLAPPED and
                // handles are left as they are rather than freed under it.
                if GetOverlappedResultEx(self.h, &*self.o, &mut got, 200, 0) == 0 && GetLastError() == WAIT_TIMEOUT {
                    std::mem::forget(std::mem::take(&mut self.room));
                    std::mem::forget(std::mem::replace(&mut self.o, Box::new(std::mem::zeroed())));
                    return;
                }
            }
            CloseHandle(self.h);
            CloseHandle(self.event);
        }
    }
}

pub(crate) fn name(pid: u16) -> &'static str {
    if pid == 0x0DF2 { "DualSense Edge" } else { "DualSense" }
}

/// Whether the pad's speaker is shut by us: in a report that is on its way.
pub(crate) fn shut() -> bool {
    lock().shut
}

/// Product of the pad in use (0: none yet) and whether it is on Bluetooth.
pub(crate) fn pad() -> (u16, bool) {
    let out = lock();
    (out.pid, out.last.first() == Some(&0x31))
}

/// Sends `r` and waits for it, `ms` at most.
unsafe fn send(h: usize, r: &[u8], event: HANDLE, ms: u32, issued: impl FnOnce()) -> bool {
    unsafe {
        let mut o: OVERLAPPED = std::mem::zeroed();
        // The low bit: the end of it is not told to a port the layer waits at.
        o.hEvent = (event as usize | 1) as HANDLE;
        let mut put = 0;
        let done = WriteFile(h as HANDLE, r.as_ptr(), r.len() as u32, std::ptr::null_mut(), &mut o) != 0;
        let error = GetLastError();
        issued();
        if done {
            return true;
        }
        if error != ERROR_IO_PENDING {
            return false;
        }
        if WaitForSingleObject(event, ms) != 0 {
            CancelIoEx(h as HANDLE, &o);
        }
        GetOverlappedResult(h as HANDLE, &o, &mut put, 1) != 0
    }
}

fn run() {
    // SAFETY: an event of our own.
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    let mut told = Instant::now();
    let start = Instant::now();
    let mut looked: Option<Instant> = None;
    let mut reader: Option<Reader> = None;
    // A handle whose reads failed: not tried again.
    let mut unread = 0;
    // The handle `unread` is about: a new one (the pad plugged in again, maybe with
    // the same number) is tried again.
    let mut last_own = 0;
    let mut unread_at: Option<Instant> = None;
    let mut own_since = Instant::now();
    let mut said_unread = false;
    let mut owner_at: Option<Instant> = None;
    let mut told_lost = 0;
    while !ENDED.load(Acquire) && !event.is_null() {
        // Whether another mod has the light bar: only while the mod has a use for it.
        if crate::settings::any_light() && owner_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
            owner_at = Some(Instant::now());
            OWNER.store(look_for_owner(), Relaxed);
        }
        // The layer has had time to show its pad; else every 5 s.
        if start.elapsed() >= Duration::from_secs(5) && looked.is_none_or(|at| at.elapsed() >= Duration::from_secs(5)) && lock().own == 0 {
            looked = Some(Instant::now());
            find();
        }
        std::thread::sleep(Duration::from_millis(5));
        crate::swipe::keys();
        crate::fishing::listen();
        if crate::paused() {
            crate::menu::close_for_pause();
        }
        {
            let (own, pid) = {
                let out = lock();
                (out.own, out.pid)
            };
            if own != last_own {
                last_own = own;
                own_since = Instant::now();
                unread = 0;
            }
            // A pad that stopped answering (Bluetooth gone, a handle swapped twice in
            // a pass) is tried again now and then, not never.
            if unread != 0 && unread_at.is_some_and(|at: Instant| at.elapsed() >= Duration::from_secs(3)) {
                unread = 0;
            }
            if reader.as_ref().is_some_and(|r| r.of != own) {
                reader = None;
            }
            // 2 s with this handle and no read of the layer's: not at the start, before the
            // layer has read at all.
            if reader.is_none() && own != 0 && own != unread && own_since.elapsed() >= Duration::from_secs(2) && !crate::pad::layer_reads(2000) {
                reader = Reader::open(own, pid);
                if reader.is_some() {
                    tracing::info!("pad: its triggers and buttons read by the mod too");
                } else {
                    unread = own;
                    unread_at = Some(Instant::now());
                    if !said_unread {
                        said_unread = true;
                        tracing::info!("pad: it cannot be read by the mod");
                    }
                }
            }
            if let Some(r) = &mut reader
                && !r.poll()
            {
                unread = r.of;
                unread_at = Some(Instant::now());
                reader = None;
                if !said_unread {
                    said_unread = true;
                    tracing::info!("pad: the mod's own reads ended; tried again every 3 s");
                }
            }
        }
        let (h, due) = {
            let mut out = lock();
            for h in out.old.drain(..) {
                // SAFETY: our own handle, used nowhere any more.
                unsafe { CloseHandle(h as HANDLE) };
            }
            // What the game is at is read only where a report could be sent.
            let can = out.own != 0 && !out.last.is_empty() && !ENDED.load(Acquire);
            let due = if can { out.due(&By::live(Instant::now())) } else { None };
            if due.is_some() {
                FLYING.fetch_add(1, AcqRel);
            }
            (out.own, due)
        };
        if let Some(r) = due {
            let sent = unsafe { send(h, &r, event, 200, || _ = FLYING.fetch_sub(1, AcqRel)) };
            if !sent {
                let mut out = lock();
                if out.own == h {
                    if out.silent {
                        out.refused = out.layer;
                    }
                    tracing::info!("pad: gone, or it does not answer");
                    out.close();
                    out.lost(&r);
                }
            }
        }
        if told.elapsed().as_secs() >= 30 {
            told = Instant::now();
            let [a, b] = [0, 1].map(|i| COUNTS[i].swap(0, Relaxed));
            let (mutes, lost) = (MUTES.swap(0, Relaxed), LOST.load(Relaxed));
            if a + b + mutes > 0 {
                let muted = if mutes > 0 { format!("; the layer let go {mutes} times, ours waited") } else { String::new() };
                let again = if lost > told_lost { format!("; a trigger had let go of ours {} times, sent again", lost - told_lost) } else { String::new() };
                told_lost = lost;
                tracing::info!("30 s: {a} of the layer's reports changed, {b} sent{muted}{again}");
            }
            if let Some(line) = crate::cost::line() {
                tracing::info!("30 s: {line}");
            }
        }
    }
    crate::swipe::keys_up();
    if event.is_null() {
        return;
    }
    // Ended: what `leave` or `end` could not put right (the lock was taken, or a report
    // made before was still on its way and may have come after theirs) is put right
    // here, once those reports are with the pad. Nothing is made after the end.
    let until = Instant::now() + Duration::from_millis(300);
    while FLYING.load(Acquire) != 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1));
    }
    let (h, last) = {
        let mut out = lock();
        (out.own, out.last_word())
    };
    if let Some(r) = last {
        unsafe { send(h, &r, event, 200, || ()) };
    }
}

/// Lets both triggers go for good: the program ends.
pub(crate) fn end() {
    // Other threads may be gone with the lock held.
    let Some(mut out) = lock_soon() else {
        ENDED.store(true, Release);
        return;
    };
    // The layer's colour back too, where it blinked.
    let Some(r) = out.ending() else { return };
    let sent = unsafe {
        let event = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
        send(out.own, &r, event, 100, || ())
    };
    out.ended(sent);
}

type TerminateFn = unsafe extern "system" fn(HANDLE, u32) -> i32;
static TERMINATE: AtomicUsize = AtomicUsize::new(0);
unsafe extern "system" fn terminate(process: HANDLE, code: u32) -> i32 {
    let _inside = crate::unload::Inside::enter();
    if process as isize == -1 {
        crate::haptics::end();
        end();
    }
    unsafe { std::mem::transmute::<usize, TerminateFn>(TERMINATE.load(Acquire))(process, code) }
}

/// The layer's colour, from a copy that left this process to the next (`pid r g b`).
const COLOUR: &str = "ENHANCED_TRIGGERS_COLOUR";
/// The player lights as the layer had set them, told the same way (`pid lights`).
const LIGHTS: &str = "ENHANCED_TRIGGERS_LIGHTS";
fn told_leds() -> Option<u8> {
    let told = std::env::var(LIGHTS).ok()?;
    let (pid, leds) = told.split_once(' ')?;
    (pid.parse() == Ok(std::process::id())).then(|| leds.parse().ok())?
}

fn told_colour() -> Option<[u8; 3]> {
    let told = std::env::var(COLOUR).ok()?;
    let mut n = told.split(' ').map(|n| n.parse::<u32>().ok());
    if n.next()?? != std::process::id() {
        return None;
    }
    let mut next = || u8::try_from(n.next()??).ok();
    Some([next()?, next()?, next()?])
}

/// Looks at what the layer (and SDL) writes from now on; false when nothing can be.
pub(crate) fn install() -> bool {
    {
        let mut out = lock();
        out.theirs = told_colour();
        out.leds_theirs = told_leds().unwrap_or(0);
        out.dims = out.leds_theirs >> light::LEVEL != 0;
    }
    // SAFETY: loaded images; each stand-in has its function's signature, and this
    // module stays while a slot leads to it (see unload.rs).
    let any = unsafe {
        let exe = GetModuleHandleW(std::ptr::null()) as usize;
        let sdl = GetModuleHandleA(c"SDL3.dll".as_ptr().cast()) as usize;
        if let Some(slot) = import(exe, b"TerminateProcess") {
            redirect(slot, terminate as *const () as usize, &TERMINATE);
        }
        let to = [write::<0> as *const () as usize, write::<1> as *const () as usize];
        let mut any = false;
        for (i, base) in [exe, sdl].into_iter().enumerate() {
            if base != 0 && let Some(slot) = import(base, b"WriteFile") {
                any |= redirect(slot, to[i], &WRITE[i]);
            }
        }
        any
    };
    if any {
        *THREAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::thread::spawn(run));
    }
    any
}

/// The thread that sends on its own.
static THREAD: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

/// The mod leaves a running game (a reload): the reports pass untouched from now on,
/// the sending thread ends, and both triggers are let go without waiting for the pad;
/// a new copy sets them again.
pub(crate) fn leave() {
    // Not waited for: then the sending thread puts it right as it ends.
    let Some(mut out) = lock_soon() else {
        ENDED.store(true, Release);
        return;
    };
    // The next copy is told the layer's colour: a layer may set it only when it changes.
    if let Some([r, g, b]) = out.theirs.filter(|_| !out.assumed) {
        // SAFETY: the process's own environment, as any program sets it.
        unsafe { std::env::set_var(COLOUR, format!("{} {r} {g} {b}", std::process::id())) };
    }
    // SAFETY: as above.
    unsafe { std::env::set_var(LIGHTS, format!("{} {}", std::process::id(), out.leds_theirs)) };
    // The layer's colour back too, where it blinked.
    let Some(r) = out.ending() else { return };
    let r = r.leak();
    // SAFETY: our own handle; the report and the OVERLAPPED stay for good, as the
    // write may end after this module has gone.
    let sent = unsafe {
        let event = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
        if event.is_null() {
            return;
        }
        let o: &'static mut OVERLAPPED = Box::leak(Box::new(std::mem::zeroed()));
        o.hEvent = (event as usize | 1) as HANDLE;
        WriteFile(out.own as HANDLE, r.as_ptr(), r.len() as u32, std::ptr::null_mut(), o) != 0 || GetLastError() == ERROR_IO_PENDING
    };
    out.ended(sent);
}

/// Waits for the sending thread to end, after `leave`.
pub(crate) fn join() {
    let thread = THREAD.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(thread) = thread {
        let _ = thread.join();
    }
}

/// Closes our own handles to the pad: nothing uses them any more.
pub(crate) fn close() {
    let Ok(mut out) = OUT.try_lock() else { return };
    let own = std::mem::take(&mut out.own);
    for h in out.old.drain(..).chain((own != 0).then_some(own)) {
        // SAFETY: our own handle, used nowhere any more.
        unsafe { CloseHandle(h as HANDLE) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blank_report_sets_only_the_triggers() {
        for (bluetooth, length, long, c) in [(false, 48, 48, 1), (false, 64, 64, 1), (true, 547, 547, 3), (true, 78, 78, 3)] {
            let r = blank(bluetooth, length);
            assert_eq!((r.len(), common(&r)), (long, Some(c)));
            let out = Out { layer: 1, own: 1, last: r, pid: 0x0DF2, silent: true, ..Out::new() };
            let r = out.again([FREE; 2], true, None);
            assert_eq!((r[c], r[c + 1], r[c + 2], r[c + 3], r[c + 10], r[c + 21]), (12, 0, 0, 0, 5, 5));
            if bluetooth {
                assert_eq!(r[74..78], crc32(&[&[0xA2], &r[..74]]).to_le_bytes());
            }
        }
    }

    /// A launcher's light bar (LarpMoreBetter's dynamic light, issue #5) is not sent
    /// again with the triggers: no light flags, neither set.
    #[test]
    fn the_layers_lights_are_left_alone() {
        for (bluetooth, length, c) in [(false, 48, 1), (false, 64, 1), (true, 78, 3), (true, 547, 3)] {
            let mut last = blank(bluetooth, length);
            (last[c], last[c + 1], last[c + 38], last[c + 42]) = (0xFF, 0xFF, 0x07, 0x02);
            let out = Out { layer: 1, own: 1, last, pid: 0x0DF2, silent: true, ..Out::new() };
            let r = out.again([FREE; 2], true, None);
            assert_eq!((r[c] & !0x0F, r[c + 1], r[c + 38]), (0, 0, 0x04), "{bluetooth} {length}: the rumble's flag kept");
        }
    }

    fn with(last: Vec<u8>) -> Out {
        Out { layer: 1, own: 1, last, pid: 0x0DF2, ..Out::new() }
    }

    const SIZES: [(u8, usize, usize); 4] = [(2, 48, 1), (2, 64, 1), (0x31, 78, 3), (0x31, 547, 3)];

    /// A layer's report that sets the light bar (10, 20, 30), and a player light.
    fn lit(id: u8, len: usize, c: usize) -> Vec<u8> {
        let mut r: Vec<u8> = (0..len).map(|i| i as u8).collect();
        (r[0], r[c], r[c + 1]) = (id, 0x03, 0x14);
        r[c + 44..c + 47].copy_from_slice(&[10, 20, 30]);
        seal(&mut r, c);
        r
    }

    /// In the layer's own report only the colour changes (issue #5's blink).
    #[test]
    fn the_blink_changes_only_the_layers_colour() {
        for (id, len, c) in SIZES {
            let mut out = with(blank(id == 0x31, len));
            let mut r = lit(id, len, c);
            let was = r.clone();
            out.note(light_of(&r, c).unwrap());
            out.light_in(&mut r, c, Some([0; 3]), Instant::now());
            assert_eq!((out.theirs, out.shown, &r[c + 44..c + 47]), (Some([10, 20, 30]), Some([0; 3]), &[0u8; 3][..]), "{len}");
            for i in 0..len {
                let ours = (c + 44..c + 47).contains(&i) || (c == 3 && (74..78).contains(&i));
                assert!(ours || r[i] == was[i], "{len}: {i}");
            }
            if c == 3 {
                assert_eq!(r[74..78], crc32(&[&[0xA2], &r[..74]]).to_le_bytes());
            }
            // Without its colour flag, a report is left as it is.
            let mut r = lit(id, len, c);
            r[c + 1] = 0x10;
            seal(&mut r, c);
            let was = r.clone();
            out.light_in(&mut r, c, Some([1, 2, 3]), Instant::now());
            assert_eq!((r, out.shown), (was, Some([0; 3])), "{len}");
        }
    }

    #[test]
    fn the_layers_colour_comes_back_once() {
        let mut out = with(blank(false, 64));
        out.note([10, 20, 30]);
        out.shown = Some([10, 20, 30]);
        assert_eq!(out.light_due(None), None);
        assert_eq!(out.light_due(Some([0; 3])), Some([0; 3]));
        out.shown = Some([0; 3]);
        assert_eq!(out.light_due(Some([0; 3])), None, "the pad has it");
        assert_eq!(out.light_due(None), Some([10, 20, 30]), "over: theirs back");
        out.shown = Some([10, 20, 30]);
        assert_eq!(out.light_due(None), None, "once");
        // No colour of the layer's: nothing of ours.
        let out = with(blank(false, 64));
        assert_eq!(out.light_due(None), None);
    }

    /// Full gas in a car, read just now; the light as strong, no other mod, the game's
    /// own triggers: `ms` after `T0`.
    fn full(ms: u64) -> By {
        let now = feel::Now { in_vehicle: true, rolls: crate::ride::Rolls::Forward, pulls: [0, 255], ..feel::Now::default() };
        By { at: t0() + Duration::from_millis(ms), now, want: [None; 2], level: 2, owner: None, fresh: true, rev: None, look: light::Look::default(), craft: None, seen: Default::default(), water: None, plays: None, starry: false, haptics: false, shut: false }
    }

    fn let_go(by: By) -> By {
        By { now: feel::Now { pulls: [0, 100], ..by.now }, ..by }
    }

    fn t0() -> Instant {
        static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *T0.get_or_init(Instant::now)
    }

    /// The tests that touch `ENDED` or `FLYING` one at a time.
    fn serial() -> MutexGuard<'static, ()> {
        static ONE: Mutex<()> = Mutex::new(());
        ONE.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What the sending thread sends from `from` to `to` ms, every 5 ms, as `by` has it.
    fn sent(out: &mut Out, from: u64, to: u64, by: impl Fn(u64) -> By) -> Vec<(u64, Vec<u8>)> {
        (from..to).step_by(5).filter_map(|ms| out.due(&by(ms)).map(|r| (ms, r))).collect()
    }

    /// A pad that has the layer's colour (10, 20, 30), its last report a lit one.
    fn lit_pad(id: u8, len: usize, c: usize) -> Out {
        let mut out = with(lit(id, len, c));
        out.note([10, 20, 30]);
        out.shown = Some([10, 20, 30]);
        out
    }

    /// A layer's reports of any length and with anything in them: nothing is read or written past
    /// their end, and their length stays.
    #[test]
    fn reports_of_any_length() {
        use crate::watch::Seen;
        let _one = serial();
        let mut dice = 7u32;
        let mut roll = || { dice = dice.wrapping_mul(1_103_515_245).wrapping_add(12345); (dice >> 16) as u8 };
        for (id, least) in [(0x02, 33), (0x31, 78)] {
            for len in least..=LONGEST {
                let mut out = with((0..len).map(|i| if i == 0 { id } else { roll() }).collect());
                for n in 0..12u64 {
                    let mut r: Vec<u8> = (0..len).map(|i| if i == 0 { id } else { roll() }).collect();
                    let seen = Seen { stars: roll() % 7, dim: roll() % 3, lost: roll() % 2 == 0, torch: roll() % 2 == 0, ..Seen::default() };
                    let by = By { seen, ..let_go(full(n * 300)) };
                    let c = common(&r).unwrap();
                    out.take(&mut r, c, &by);
                    assert_eq!((r.len(), out.last.len()), (len, len));
                    for by in [by, By { at: by.at + Duration::from_millis(20), ..by }] {
                        assert!(out.due(&by).is_none_or(|r| r.len() == len));
                    }
                }
                assert!(out.farewell().is_none_or(|r| r.len() == len));
            }
        }
    }

    /// Everything the mod does while the game runs, as fast as it goes, with everything in the game
    /// changing all the time: the memory in use does not grow. `SOAK`: for how many seconds.
    #[test]
    fn it_keeps_no_more_memory_the_longer_it_runs() {
        use crate::trigger::{Trigger, group};
        use std::sync::atomic::Ordering::Relaxed;
        let _one = serial();
        crate::settings::reset();
        let start = Instant::now();
        let t = move || start.elapsed().as_millis() as u64;
        // Return values of the natives: a number for each of them that changes with time; the target the
        // player aims at is written to the requested location.
        let api = crate::vh::fake::game(Box::new(move |id, cells| {
            let t = t();
            let f = |v: f32| u64::from(v.to_bits());
            Some(match id {
                crate::ammo::PLAYER_PED_ID => [7 + t / 4000 % 2, 1],
                // The aim: a place to put it is given.
                0xF47C_F152_597E_83EE | 0x6637_598F_5199_C222 => {
                    // SAFETY: the mod's own room for it, on this thread.
                    unsafe { (cells[1] as *mut [u64; 2]).write([20 + t / 200 % 16, 1]) };
                    [1, 0]
                }
                // The wanted level, the evasion state, the police case.
                0xF674_0262_543A_CD06 => [t / 700 % 7, 0],
                0x336F_F3B1_61B9_577A => [t / 350 % 4, 0],
                0xC608_3B9E_AAA4_6238 => [(t / 900 % 5).wrapping_sub(1), 0],
                // Health, dead, loading.
                0x158C_3F08_7DC9_7878 => [if t / 800 % 2 == 0 { 50 } else { 200 }, 0],
                0x92E8_F3C3_EA28_A89F => [200, 0],
                0x18AF_B445_82A4_E077 => [u64::from(t / 300 % 5 == 4), 0],
                0x6F9A_64F3_8E2B_40A7 => [u64::from(t / 1000 % 9 == 8), 0],
                // The character being played, the character's profile, the joint profile of both characters.
                0x6BB6_83FC_651C_CE47 => [if t / 4000 % 2 == 0 { 0x072B_3FF4 } else { 0xD058_819F }, 0],
                0xDBC5_FD94_E329_B1B7 => [f(-((t / 500 % 60) as f32)), 0],
                0x6FD0_83FF_CF8D_1155 => [[7, 5, 4, 2][(t / 1500 % 4) as usize], 0],
                0x90E7_41FD_01D3_9097 => [f(20.0 + (t / 600 % 70) as f32), 0],
                // A joint, cocaine or nothing in the player's hand; the parachute.
                0x390A_1492_955C_235D => [[0, 0x6130_5CC2, 0x1AF2_1F22, 0x79EE_BF15, 0x14E9_486F][(t / 500 % 5) as usize], 0],
                0x8336_8649_8630_267D => [(t / 1200 % 5).wrapping_sub(1), 0],
                // Places, speeds and the rest that is a fraction.
                0x6C66_0BB2_5792_A0F9 | 0xBF17_94B1_E83F_8039 => [f((t % 300) as f32) | f(1.0) << 32, f((t % 2000) as f32 / 1000.0)],
                0x5ACC_207E_0494_5AEF | 0x6EAD_60F4_01AD_0CBB | 0xBC4D_DF7E_6F24_0053 => [f((t % 40_000) as f32 / 1000.0), 0],
                0x95BE_623A_0D24_F67E => [f((t % 40_000) as f32 / 1000.0) << 32, 0],
                0x582C_0998_B098_1713 => [t, 0],
                0xDEFC_528D_B7C4_73AB => [t * 2, 0],
                // The vehicle and its model.
                0xE5D1_5782_9F6B_52FE | 0xF4F4_E615_D069_188D => [100 + t / 1500 % 6, 1],
                0x6DEF_2C9A_2589_560C => [crate::models::VEHICLES[(t / 1500 % 90) as usize], 0],
                // Any other: yes and no in turn, each at its own pace.
                id => [(t / (90 + id % 400)) & 1, 0],
            })
        }));
        let guns = [(0, 0), (crate::trigger::K17, group::PISTOL), (0x241C_85A2, group::SMG), (0x298D_4E30, group::RIFLE), (crate::trigger::BULLHEAD, group::LAUNCHER), (0xCCCA_787D, 0), (crate::trigger::STICKY, group::THROWN)];
        let lift = Some(Trigger::MultiFeedback(crate::gym::LIFT));
        // Every language's texts are kept once they are used.
        for lang in 0..crate::lang::CODES.len() {
            crate::settings::step(crate::settings::LANGUAGE, i32::from(lang > 0));
            crate::lang::tr("off");
        }
        crate::settings::to_default(crate::settings::LANGUAGE);
        let mut out = lit_pad(2, 64, 1);
        let mut report = [0u8; 64];
        let (mut frames, mut spent, mut dice) = (0u64, Duration::ZERO, 1u32);
        let mut frame = |frames: u64| {
            let t = t();
            let driving = t / 3000 % 2 == 1;
            let gun = guns[(t / 1100 % 7) as usize];
            let titles = if t / 2500 % 4 == 3 { [lift; 2] } else { [None, Some(Trigger::Off)] };
            crate::title::as_if(driving, gun, titles);
            // The pad's report: both triggers up and down, the buttons now and then.
            (report[0], report[5], report[6]) = (1, if t / 700 % 2 == 0 { 255 } else { 0 }, (t / 4 % 256) as u8);
            report[8] = 8 | if t / 400 % 3 == 0 { 0x20 } else { 0 };
            crate::pad::own_report(0x0DF2, &mut report);
            // The menu, open for some time and worked with the keys, its settings changed.
            dice = dice.wrapping_mul(1_103_515_245).wrapping_add(12345);
            if frames % 97 == 0 {
                crate::menu::key([0x72, 0x26, 0x28, 0x28, 0x25, 0x27, 0x0D, 0x08][(dice >> 16) as usize % 8], false, false);
            }
            crate::menu::frame(&api);
            let (weapon, is_gun) = crate::title::gun();
            crate::ammo::poll(&api, weapon, is_gun);
            crate::pace::poll(&api, is_gun);
            crate::ride::poll(&api, driving);
            crate::gym::poll(&api);
            crate::fishing::poll(&api, weapon);
            crate::chute::poll(&api, driving);
            crate::hands::poll(&api, weapon, driving);
            crate::watch::poll(&api);
            crate::hits::poll(&api);
            crate::update::poll(&api);
            // The sending thread's part, and a report of the layer's now and then.
            let at = Instant::now();
            let _ = out.due(&By::live(at));
            spent += at.elapsed();
            if frames % 8 == 0 {
                let mut r = lit(2, 64, 1);
                out.take(&mut r, 1, &By::live(Instant::now()));
            }
            // The tests' own notes.
            crate::vh::fake::DRAWN.lock().unwrap().clear();
            crate::lang::MISSING.lock().unwrap().clear();
        };
        let mut until = |ms: u64, least: &mut isize| {
            while start.elapsed() < Duration::from_millis(ms) {
                frame(frames);
                frames += 1;
                if frames % 16 == 0 {
                    *least = (*least).min(crate::heap::LIVE.load(Relaxed));
                }
            }
        };
        let all = std::env::var("SOAK").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(3) * 1000;
        let mut least = [isize::MAX; 4];
        until(all / 3, &mut least[0]);
        until(all / 3 + all / 9 * 2, &mut least[1]);
        until(all / 3 + all / 9 * 4, &mut least[2]);
        until(all, &mut least[3]);
        eprintln!("{frames} frames in {:.0} s; memory in use at the least, by the time: {least:?} bytes; the sending thread's look takes {:.2} us", all as f32 / 1000.0, spent.as_secs_f64() * 1e6 / frames as f64);
        assert!(least[3] - least[1] < 20_000, "{least:?}");
        crate::settings::reset();
        crate::title::as_if(false, (0, 0), [None; 2]);
    }

    /// Sequence from an in-game log: during a chase the player kills someone, and the profile changes 77 ms
    /// later. After the red of the kill the light bar is dark, then shows the colour of the new profile
    /// slowly, three times, dark in between; the police colours continue after it.
    #[test]
    fn another_profile_stands_out_in_a_chase() {
        use crate::watch::{Police, Seen};
        let _one = serial();
        crate::settings::reset();
        let order = crate::settings::light_look().order;
        for first in (0..500u64).step_by(20) {
            let mut flashes = crate::hits::Flashes::NONE;
            let told: Vec<_> = (0..9000u64)
                .map(|ms| {
                    match ms.checked_sub(3000 + first) {
                        Some(0) => flashes.add(ms, light::Flash::Killed, false),
                        Some(77) => flashes.add(ms, light::Flash::Hardened, true),
                        _ => {}
                    }
                    flashes.at(ms)
                })
                .collect();
            let look = light::Look { order, base: Some([0; 3]), ..light::Look::default() };
            let mut out = lit_pad(2, 64, 1);
            let r = sent(&mut out, 0, 9000, |ms| By { look, seen: Seen { police: Police::See, stars: 4, flash: told[ms as usize], ..Seen::default() }, ..let_go(full(ms)) });
            let all: Vec<_> = r.iter().filter_map(|(ms, r)| light_of(r, 1).map(|c| (*ms, c))).collect();
            let orange = light::Look::default().flash[light::Flash::Hardened as usize];
            let on: Vec<_> = all.windows(2).filter(|w| w[0].1 == orange).map(|w| (w[0].0, w[1].0 - w[0].0)).collect();
            assert!(on.len() == 3 && on.iter().all(|o| (700..=760).contains(&o.1)), "{first}: {on:?} {all:?}");
            let dark = |until: u64| all.windows(2).any(|w| w[0].1 == [0; 3] && w[1].0 == until && until - w[0].0 >= 180);
            assert!(on.iter().all(|o| dark(o.0)), "{first}: dark before each: {all:?}");
            assert!(on[2].0 + on[2].1 - on[0].0 > 2800 && all.last().is_some_and(|l| l.0 > 8700 && l.1 != [0; 3]), "{first}: {all:?}");
        }
    }

    /// Another program's report lets the triggers go: by the pad's own word ours are sent again.
    /// Only a word that has proved right counts, and not for ever.
    #[test]
    fn what_the_pad_lost_is_sent_again() {
        let _one = serial();
        let [push, more] = [(5, 1), (1, 3)].map(|(position, strength)| Some(crate::trigger::encode(crate::trigger::Trigger::Feedback { position, strength })));
        for (id, len, c) in SIZES {
            let by = |ms, want, plays| By { want: [want; 2], plays, ..let_go(By { level: 0, ..full(ms) }) };
            let both = |r: &[(u64, Vec<u8>)], want: Option<Bytes>| r.iter().all(|(_, r)| triggers(r, c) == [want; 2]);
            // A pad that never says it plays anything: sent once each, and left alone.
            let mut out = lit_pad(id, len, c);
            for (n, want) in [push, more, push, more].into_iter().enumerate() {
                let n = n as u64 * 1000;
                assert_eq!(sent(&mut out, n, n + 1000, |ms| by(ms, want, Some([0; 2]))).len(), 1, "{len}");
            }
            // One that tells nothing at all.
            assert_eq!(sent(&mut out, 4000, 5000, |ms| by(ms, push, None)).len(), 1);
            // One that is right: sent once each, too.
            let mut out = lit_pad(id, len, c);
            for (n, want) in [push, more].into_iter().enumerate() {
                let n = n as u64 * 1000;
                assert_eq!(sent(&mut out, n, n + 1000, |ms| by(ms, want, Some([1; 2]))).len(), 1, "{len}");
            }
            // Somebody lets them go at every frame, 30 ms apart: back within a moment each time.
            let from = 2000;
            let lost = std::cell::Cell::new(true);
            let mut on = 0;
            let mut again = 0;
            for ms in (from..from + 3000).step_by(5) {
                if ms % 30 == 0 {
                    lost.set(true);
                }
                if let Some(r) = out.due(&by(ms, more, Some([u8::from(!lost.get()); 2]))) {
                    assert!(both(&[(ms, r)], more), "{len}");
                    lost.set(false);
                    again += 1;
                }
                on += u32::from(!lost.get());
            }
            assert!(again > 50 && on > 200, "{len}: {again} times, on in {on} of 600 looks");
            // What is not lost is not sent; and one trigger alone: both are in the report.
            sent(&mut out, 5000, 5100, |ms| by(ms, more, Some([1; 2])));
            assert!(sent(&mut out, 5100, 6000, |ms| by(ms, more, Some([1; 2]))).is_empty());
            let r = sent(&mut out, 6000, 6015, |ms| by(ms, more, Some([1, 0])));
            assert!(r.len() == 1 && both(&r, more), "{len}");
            // It says no for good: not for ever.
            sent(&mut out, 6100, 6200, |ms| by(ms, more, Some([1; 2])));
            let r = sent(&mut out, 6200, 20_000, |ms| by(ms, more, Some([0; 2])));
            assert!((5..=20).contains(&r.len()), "{len}: {}", r.len());
            // Free triggers cannot be let go.
            let free = Some(FREE);
            assert_eq!(sent(&mut out, 20_000, 21_000, |ms| by(ms, free, Some([0; 2]))).len(), 1, "{len}");
            // One trigger confirms and the other never does (its stop set short, say): that one is
            // left alone after a while, whatever the first says.
            let mut out = lit_pad(id, len, c);
            sent(&mut out, 0, 1000, |ms| by(ms, push, Some([1; 2])));
            sent(&mut out, 1000, 2000, |ms| by(ms, more, Some([1; 2])));
            assert!(sent(&mut out, 2000, 12_000, |ms| by(ms, more, Some([1, 0]))).len() <= 20, "{len}");
            assert!(sent(&mut out, 12_000, 22_000, |ms| by(ms, more, Some([1, 0]))).is_empty(), "{len}");
            // The triggers not ours ("unchanged"): whatever the pad says, nothing.
            let mut out = lit_pad(id, len, c);
            sent(&mut out, 0, 1000, |ms| by(ms, push, Some([1; 2])));
            sent(&mut out, 1000, 2000, |ms| by(ms, more, Some([1; 2])));
            sent(&mut out, 2000, 2100, |ms| by(ms, None, Some([1; 2])));
            assert!(sent(&mut out, 2100, 5000, |ms| by(ms, None, Some([0; 2]))).is_empty(), "{len}");
        }
    }

    #[test]
    fn it_blinks_only_in_the_layers_colour() {
        let ms = |ms| full(ms);
        let mut out = with(blank(true, 78));
        out.note([0; 3]);
        assert_eq!(out.blinking(&ms(0)), None, "black");
        out.note([10, 20, 30]);
        assert_eq!(out.blinking(&By { level: 0, ..ms(0) }), None, "off");
        assert_eq!(out.blinking(&By { owner: Some("DualSense PS5"), ..ms(0) }), None, "another mod's bar");
        assert_eq!(out.blinking(&By { fresh: false, ..ms(0) }), None, "the pedals not read just now");
        out.own = 0;
        assert_eq!(out.blinking(&ms(0)), None, "no handle of our own to put it back on");
        out.own = 1;
        assert_eq!(out.blinking(&ms(0)), Some([0; 3]), "dark first");
        assert_eq!(out.blinking(&ms(249)), Some([0; 3]));
        assert_eq!(out.blinking(&ms(260)), Some([10, 20, 30]));
        assert_eq!(out.blinking(&By { level: 1, ..ms(515) }), Some([0; 3]), "as dark as it began");
        assert_eq!(out.blinking(&let_go(ms(600))), Some([0; 3]), "let go: dark until the least gap is over");
        assert_eq!(out.blinking(&let_go(ms(745))), None, "let go");
        assert_eq!(out.blink, None);
        assert_eq!(out.blinking(&By { level: 1, ..ms(1000) }), Some([6, 12, 18]), "dimmed");
    }

    /// The layer set no colour (observed with VODKA): the pad's default blue is used, and restored afterwards.
    #[test]
    fn without_the_layers_colour_it_blinks_blue() {
        let _one = serial();
        for (id, len, c) in SIZES {
            let mut last = blank(id == 0x31, len);
            last[c + 1] = 0;
            let mut out = with(last);
            assert!(sent(&mut out, 0, 500, |ms| By { level: 0, ..full(ms) }).is_empty(), "off: nothing is sent");
            let r = sent(&mut out, 1000, 1600, full);
            let colours: Vec<_> = r.iter().map(|(_, r)| light_of(r, c).unwrap()).collect();
            assert_eq!(colours, [[0; 3], light::DEFAULT, [0; 3]], "{len}");
            let setups: Vec<_> = r.iter().map(|(_, r)| (r[c + 38] & 0x02, r[c], r[c + 41])).collect();
            assert_eq!((setups[0], setups[1].0, setups[2].0), ((2, 0, 2), 0, 0), "{len}: the bar taken over once, the motors left");
            let r = sent(&mut out, 1600, 2500, |ms| let_go(full(ms)));
            assert_eq!(r.len(), 1);
            assert_eq!(light_of(&r[0].1, c), Some(light::DEFAULT));
            // The layer's own colour, once it sets one, is the one from then on.
            out.note([9, 8, 7]);
            assert_eq!((out.theirs, out.assumed), (Some([9, 8, 7]), false));
        }
    }

    /// Let go in the dark half: the layer's colour comes back, once, not before the least gap.
    #[test]
    fn let_go_while_dark_brings_its_colour_back_once() {
        let _one = serial();
        for (id, len, c) in SIZES {
            let mut out = lit_pad(id, len, c);
            let r = sent(&mut out, 0, 100, full);
            // Dark, after the layer's moment.
            assert_eq!(r.len(), 1, "{len}");
            assert_eq!((r[0].0, light_of(&r[0].1, c)), (10, Some([0; 3])));
            let r = sent(&mut out, 100, 1000, |ms| let_go(full(ms)));
            assert_eq!(r.len(), 1, "{len}: {:?}", r.iter().map(|r| r.0).collect::<Vec<_>>());
            assert!(r[0].0 >= 200, "{}", r[0].0);
            assert_eq!(light_of(&r[0].1, c), Some([10, 20, 30]));
            assert_eq!(out.shown, Some([10, 20, 30]));
        }
    }

    /// Whatever ends the blink in its dark half, the layer's colour comes back.
    #[test]
    fn the_colour_comes_back_however_the_blink_ends() {
        let _one = serial();
        let ends: [fn(By) -> By; 4] = [
            |by| By { level: 0, ..by },
            |by| By { owner: Some("DualSense PS5"), ..by },
            |by| By { fresh: false, ..by },
            let_go,
        ];
        for (i, end) in ends.into_iter().enumerate() {
            let mut out = lit_pad(0x31, 78, 3);
            assert_eq!(sent(&mut out, 0, 50, full).len(), 1);
            assert_eq!(out.shown, Some([0; 3]));
            let r = sent(&mut out, 50, 1000, |ms| end(full(ms)));
            assert_eq!(r.len(), 1, "{i}");
            assert_eq!(light_of(&r[0].1, 3), Some([10, 20, 30]), "{i}");
            assert_eq!(r[0].1[74..78], crc32(&[&[0xA2], &r[0].1[..74]]).to_le_bytes());
        }
    }

    /// The layer changes its colour mid-blink: that one comes back.
    #[test]
    fn a_new_colour_mid_blink_is_the_one_that_comes_back() {
        let _one = serial();
        for (id, len, c) in SIZES {
            let mut out = lit_pad(id, len, c);
            assert_eq!(sent(&mut out, 0, 50, full).len(), 1);
            // The layer's report in the dark half, with its new colour: dark too.
            let mut r = lit(id, len, c);
            put_light(&mut r, c, [70, 80, 90]);
            out.take(&mut r, c, &full(60));
            assert_eq!((light_of(&r, c), out.theirs, out.shown), (Some([0; 3]), Some([70, 80, 90]), Some([0; 3])), "{len}");
            let r = sent(&mut out, 100, 1000, |ms| let_go(full(ms)));
            assert_eq!(r.len(), 1, "{len}");
            assert_eq!(light_of(&r[0].1, c), Some([70, 80, 90]), "{len}");
        }
    }

    /// The engine's speed: its colours, the shift light in red, and the layer's colour back.
    #[test]
    fn the_bar_follows_the_engine() {
        let _one = serial();
        let rev = |ms: u64, t: Option<f32>, near: Option<f32>| By { rev: Some(light::Rev { t, near, flat: None }), ..full(ms) };
        for (id, len, c) in SIZES {
            // The colours, from idle to the redline in a second: yellow, orange, then red, in few reports.
            let mut out = lit_pad(id, len, c);
            let r = sent(&mut out, 0, 1000, |ms| rev(ms, Some(ms as f32 / 1000.0), None));
            assert!((6..=14).contains(&r.len()), "{len}: {}", r.len());
            assert_eq!((light_of(&r[0].1, c), light_of(&r.last().unwrap().1, c)), (Some([108, 74, 0]), Some(light::RED)));
            assert!(r[1].0 > 440, "the same all through the low revs");
            assert!(r.iter().all(|(_, r)| r[c + 1] == 0x04 && light_of(r, c) != Some([0; 3])), "full gas does not blink beside it");
            // Steady: nothing more. Out of the car: the layer's colour, once.
            assert!(sent(&mut out, 1000, 3000, |ms| rev(ms, Some(0.99), None)).is_empty());
            let r = sent(&mut out, 3000, 4000, |ms| let_go(full(ms)));
            assert_eq!((r.len(), light_of(&r[0].1, c)), (1, Some([10, 20, 30])), "{len}");
            // The shift light alone: red at once, then dark and red in turn, then theirs.
            let mut out = lit_pad(id, len, c);
            assert!(sent(&mut out, 0, 500, |ms| rev(ms, None, Some(0.80))).is_empty());
            let r = sent(&mut out, 500, 1400, |ms| rev(ms, None, Some(0.95)));
            let colours: Vec<_> = r.iter().map(|(_, r)| light_of(r, c).unwrap()).collect();
            assert_eq!(colours, [light::RED, [0; 3], light::RED, [0; 3]], "{len}");
            assert!(r.windows(2).all(|w| w[1].0 - w[0].0 >= 220), "{len}: under 3 a second");
            let r = sent(&mut out, 1400, 2500, |ms| rev(ms, None, Some(0.50)));
            assert_eq!((r.len(), light_of(&r[0].1, c)), (1, Some([10, 20, 30])), "{len}");
            // Without gears it shines steadily: once on, once off.
            let mut out = lit_pad(id, len, c);
            let flat = |ms: u64, share: f32| By { rev: Some(light::Rev { t: None, near: None, flat: Some(share) }), ..let_go(full(ms)) };
            assert!(sent(&mut out, 0, 500, |ms| flat(ms, 0.8)).is_empty(), "{len}");
            let r = sent(&mut out, 500, 2500, |ms| flat(ms, 0.97));
            assert_eq!((r.len(), light_of(&r[0].1, c)), (1, Some(light::RED)), "{len}");
            let r = sent(&mut out, 2500, 3500, |ms| flat(ms, 0.5));
            assert_eq!((r.len(), light_of(&r[0].1, c)), (1, Some([10, 20, 30])), "{len}");
            // It only dims where that is chosen, whatever the pedals' blink is set to.
            let mut out = lit_pad(id, len, c);
            let r = sent(&mut out, 0, 300, |ms| By { look: light::Look { shift_level: 1, ..light::Look::default() }, ..rev(ms, None, Some(0.95)) });
            assert_eq!(light_of(&r[1].1, c), Some([63, 0, 0]), "{len}");
            // The brake blinks in the engine's colour.
            let by_low = light::tint(0.45, light::Look::default().revs);
            let mut out = lit_pad(id, len, c);
            let braked = |ms| By { now: feel::Now { pulls: [255, 0], titles: [Some(crate::trigger::Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1])), None], ..full(0).now }, ..rev(ms, Some(0.45), None) };
            let r = sent(&mut out, 0, 400, braked);
            let colours: Vec<_> = r.iter().map(|(_, r)| light_of(r, c).unwrap()).collect();
            assert_eq!(colours, [[0; 3], by_low], "{len}");
        }
        // Another mod has the bar: nothing.
        let mut out = lit_pad(2, 64, 1);
        assert!(sent(&mut out, 0, 1000, |ms| By { owner: Some("DualSense+"), ..rev(ms, Some(1.0), Some(1.0)) }).is_empty());
    }

    /// With the stars on, no star is no light: the layer's number of the player looks like one.
    #[test]
    fn no_star_is_no_small_light() {
        let _one = serial();
        for (id, len, c) in SIZES {
            let leds = |r: &[u8]| (r[c + 1] & LEDS != 0).then(|| r[c + 43] & 0x1F);
            let free = |ms| By { starry: true, ..let_go(full(ms)) };
            let mut out = lit_pad(id, len, c);
            out.leds_theirs = 4;
            let r = sent(&mut out, 0, 1000, free);
            assert_eq!((r.len(), leds(&r[0].1)), (1, Some(0)), "{len}: off, once");
            // The layer sets its number again: not with it.
            let mut r = blank(id == 0x31, len);
            (r[c + 1], r[c + 43]) = (LEDS, 4);
            out.take(&mut r, c, &free(1100));
            assert_eq!(leds(&r), Some(0), "{len}");
            let two = |ms| By { seen: crate::watch::Seen { stars: 2, ..Default::default() }, ..free(ms) };
            assert_eq!(leds(&sent(&mut out, 1200, 1400, two)[0].1), Some(0b11000), "{len}");
            assert_eq!(leds(&sent(&mut out, 1400, 1600, free)[0].1), Some(0), "{len}: over");
            // The option off: the number is back.
            assert_eq!(leds(&sent(&mut out, 1600, 1800, |ms| let_go(full(ms)))[0].1), Some(4), "{len}");
        }
    }

    /// A default colour of one's own: shown whenever nothing else is, and what the pedals
    /// blink in; the layer's comes back as it is off again, or as the mod leaves.
    #[test]
    fn the_default_colour_stands_for_the_layers() {
        let _one = serial();
        let mine = [255, 30, 120];
        let look = light::Look { base: Some(mine), ..light::Look::default() };
        for (id, len, c) in SIZES {
            let colours = |r: &[(u64, Vec<u8>)]| r.iter().map(|(_, r)| light_of(r, c).unwrap()).collect::<Vec<_>>();
            let mut out = lit_pad(id, len, c);
            let idle = |ms| By { look, ..let_go(full(ms)) };
            assert_eq!(colours(&sent(&mut out, 0, 1000, idle)), [mine], "{len}: once");
            // The layer sends its own again: ours is put in it.
            let mut r = lit(id, len, c);
            out.take(&mut r, c, &idle(1000));
            assert_eq!((light_of(&r, c), out.theirs), (Some(mine), Some([10, 20, 30])), "{len}");
            let r = sent(&mut out, 1010, 1600, |ms| By { look, ..full(ms) });
            assert_eq!(colours(&r)[..2], [[0; 3], mine], "{len}: blinks in it");
            assert_eq!(colours(&sent(&mut out, 1600, 2600, idle)).last().unwrap_or(&mine), &mine, "{len}");
            assert_eq!(colours(&out.farewell().map(|r| (0, r)).into_iter().collect::<Vec<_>>()), [[10, 20, 30]], "{len}: the mod leaves");
            assert_eq!(colours(&sent(&mut out, 2600, 3600, |ms| let_go(full(ms)))), [[10, 20, 30]], "{len}: off again");
            // Under the flashlight, whatever the order.
            let torch = |ms| By { seen: crate::watch::Seen { torch: true, ..Default::default() }, ..idle(ms) };
            assert_eq!(colours(&sent(&mut out, 4000, 5000, torch)), [light::PALETTE[12]], "{len}");
        }
        // Dark: chosen, not the layer's.
        let mut out = lit_pad(2, 64, 1);
        let look = light::Look { base: Some([0; 3]), gas: Some([0; 3]), ..look };
        let r = sent(&mut out, 0, 1000, |ms| By { look, ..full(ms) });
        assert_eq!((r.len(), light_of(&r[0].1, 1)), (1, Some([0; 3])), "off: it does not blink");
        // The launcher's colour is the launcher's, on a dark bar too.
        let r = sent(&mut out, 1000, 2000, |ms| By { look: light::Look { gas: None, ..look }, ..full(ms) });
        assert_eq!(r.iter().take(3).map(|r| light_of(&r.1, 1).unwrap()).collect::<Vec<_>>(), [[10, 20, 30], [0; 3], [10, 20, 30]]);
        let r = sent(&mut out, 2000, 2600, |ms| By { look: light::Look { gas: Some([0, 255, 0]), ..look }, ..full(ms) });
        assert_eq!(light_of(&r[0].1, 1), Some([0, 255, 0]));
        let mut out = lit_pad(2, 64, 1);
        assert!(sent(&mut out, 0, 1000, |ms| By { look, owner: Some("DualSense+"), ..let_go(full(ms)) }).is_empty());
    }

    /// Their hearts beat on the bar while they hold hands: only where nothing else is shown, and
    /// in time with the one in R2 also when the bar comes back to them.
    #[test]
    fn two_hearts_beat_where_nothing_else_is_shown() {
        use crate::watch::Seen;
        let _one = serial();
        let (pink, cyan, base, torch) = (light::PALETTE[11], light::PALETTE[6], [0, 0, 255], light::PALETTE[12]);
        let look = light::Look { base: Some(base), ..light::Look::default() };
        for (id, len, c) in SIZES {
            let mut out = lit_pad(id, len, c);
            // What the bar shows at each time.
            let mut shown: Vec<(u64, [u8; 3])> = Vec::new();
            let mut on = |from: u64, to: u64, by: &dyn Fn(u64) -> By| shown.extend(sent(&mut out, from, to, by).iter().map(|(ms, r)| (*ms, light_of(r, c).unwrap())));
            let idle = |ms| By { look, ..let_go(full(ms)) };
            let held = |ms: u64| By { seen: Seen { hands: ms.checked_sub(1000), ..Seen::default() }, ..idle(ms) };
            on(0, 1000, &idle);
            on(1000, 4000, &held);
            // The flashlight comes before them.
            on(4000, 5350, &|ms| By { seen: Seen { torch: true, ..held(ms).seen }, ..held(ms) });
            on(5350, 8000, &held);
            on(8000, 9000, &idle);
            let at = |ms| shown.iter().rev().find(|s| s.0 <= ms).unwrap().1;
            for s in [1000, 2000, 3000, 6000, 7000] {
                assert_eq!((at(s + 20), at(s + 300), at(s + 900)), (pink, cyan, [0; 3]), "{len}, second {s}");
            }
            assert_eq!((at(990), at(5000), at(8900)), (base, torch, base), "{len}");
            // Not over a pause menu.
            let mut out = lit_pad(id, len, c);
            let paused = |ms| By { now: feel::Now { paused: true, ..held(ms).now }, ..held(ms) };
            assert!(sent(&mut out, 1000, 3000, paused).iter().all(|(_, r)| light_of(r, c).is_none_or(|rgb| rgb == base)), "{len}");
        }
    }

    /// The wanted stars on the player lights, apart from the bar; the layer's come back.
    #[test]
    fn the_stars_are_on_the_player_lights() {
        use crate::watch::Seen;
        let _one = serial();
        let leds = |r: &[u8], c: usize| (r[c + 1] & LEDS != 0).then(|| r[c + 43] & 0x1F);
        let stars = |ms, stars, lost| By { seen: Seen { stars, lost, ..Seen::default() }, ..let_go(full(ms)) };
        for (id, len, c) in SIZES {
            let mut out = lit_pad(id, len, c);
            // The layer's own light 1, in its first report.
            let mut r = lit(id, len, c);
            r[c + 43] = 0x04;
            out.take(&mut r, c, &stars(0, 0, false));
            assert_eq!(leds(&r, c), Some(4), "{len}: as it is");
            assert!(sent(&mut out, 0, 1000, |ms| stars(ms, 0, false)).is_empty());
            let r = sent(&mut out, 1000, 3000, |ms| stars(ms, 3, false));
            assert_eq!(r.len(), 1, "{len}: once");
            let one = &r[0].1;
            assert_eq!((leds(one, c), light_of(one, c), one[c + 1], one[c] & 0x0C), (Some(0b11100), None, LEDS, 0), "{len}: nothing else in it");
            if c == 3 {
                assert_eq!(one[74..78], crc32(&[&[0xA2], &one[..74]]).to_le_bytes());
            }
            // The layer's report meanwhile: the stars in it.
            let mut r = lit(id, len, c);
            r[c + 43] = 0x04;
            out.take(&mut r, c, &stars(3000, 3, false));
            assert_eq!((leds(&r, c), light_of(&r, c)), (Some(0b11100), Some([10, 20, 30])), "{len}");
            // Lost: all blink, slowly.
            let r = sent(&mut out, 3010, 6800, |ms| stars(ms, 3, true));
            assert_eq!(r.iter().map(|(_, r)| leds(r, c).unwrap()).collect::<Vec<_>>(), [0, 0b11100, 0], "{len}");
            // The mod would leave now: the layer's again.
            assert_eq!(leds(&out.farewell().unwrap(), c), Some(4), "{len}");
            let r = sent(&mut out, 6800, 7000, |ms| stars(ms, 0, false));
            assert_eq!((r.len(), leds(&r[0].1, c)), (1, Some(4)), "{len}: over");
            assert!(out.farewell().is_none(), "{len}");
            // Lost on the way: sent again.
            let r = sent(&mut out, 7000, 7100, |ms| stars(ms, 5, false));
            out.lost(&r[0].1);
            let r = sent(&mut out, 7100, 7200, |ms| stars(ms, 5, false));
            assert_eq!((r.len(), leds(&r[0].1, c)), (1, Some(31)), "{len}");
            // Reported only: at half their brightness; whole again as the police come, and as it is over.
            let level = |r: &[u8]| (r[c + 38] & 0x01 != 0).then(|| r[c + 42]);
            assert_eq!(level(&r[0].1), Some(0), "{len}: full, whatever the pad had");
            let mut out = lit_pad(id, len, c);
            let dimmed = |ms, dim| By { seen: Seen { stars: 2, dim, ..Seen::default() }, ..stars(ms, 0, false) };
            let dim = |ms| dimmed(ms, 2);
            let a = sent(&mut out, 0, 500, dim);
            assert_eq!((a.len(), leds(&a[0].1, c), level(&a[0].1), light_of(&a[0].1, c)), (1, Some(0b11000), Some(2), None), "{len}");
            assert_eq!(level(&out.farewell().unwrap()), Some(0), "{len}");
            // Into the inner circle and out again: only their brightness changes.
            let mut near = with(out.last.clone());
            sent(&mut near, 0, 100, dim);
            let a = [sent(&mut near, 100, 200, |ms| dimmed(ms, 1)), sent(&mut near, 200, 300, dim)];
            assert_eq!(a.map(|a| (a.len(), leds(&a[0].1, c), level(&a[0].1))), [(1, Some(0b11000), Some(1)), (1, Some(0b11000), Some(2))], "{len}");
            let a = sent(&mut out, 500, 1000, |ms| stars(ms, 2, false));
            assert_eq!((a.len(), leds(&a[0].1, c), level(&a[0].1)), (1, Some(0b11000), Some(0)), "{len}");
            // Dim again, and the layer sets its own lights just as it is over, or its brightness
            // alone meanwhile: neither is left as it should not be.
            sent(&mut out, 1000, 1500, dim);
            let report = |flags: [u8; 2], bright| { let mut r = lit(id, len, c); (r[c + 1], r[c + 38], r[c + 42], r[c + 43]) = (flags[0], flags[1], bright, 0x04); r };
            let mut r = report([0, 0x01], 1);
            out.take(&mut r, c, &dim(1500));
            assert_eq!((leds(&r, c), level(&r)), (Some(0b11000), Some(2)), "{len}: ours stays");
            let mut r = report([LEDS, 0], 9);
            out.take(&mut r, c, &stars(1505, 0, false));
            assert_eq!((leds(&r, c), level(&r)), (Some(4), Some(1)), "{len}: its lights, as bright as it had them");
            assert!(out.farewell().is_none(), "{len}");
            // Nothing dimmed yet: the layer's reports are left as they are.
            let mut out = lit_pad(id, len, c);
            let mut r = report([LEDS, 0x01], 2);
            let was = r.clone();
            seal(&mut r, c);
            out.take(&mut r, c, &stars(0, 0, false));
            assert_eq!(r[..c + 47], was[..c + 47], "{len}");
            // A layer that has them dim: the stars are bright all the same, and its own come back.
            let a = sent(&mut out, 5, 100, |ms| stars(ms, 3, false));
            assert_eq!((a.len(), leds(&a[0].1, c), level(&a[0].1)), (1, Some(0b11100), Some(0)), "{len}");
            let a = sent(&mut out, 100, 200, |ms| stars(ms, 0, false));
            assert_eq!((a.len(), leds(&a[0].1, c), level(&a[0].1)), (1, Some(4), Some(2)), "{len}");
            // Beside the bar's own effect.
            let mut out = lit_pad(id, len, c);
            let r = sent(&mut out, 0, 100, |ms| By { seen: Seen { torch: true, stars: 2, ..Seen::default() }, ..stars(ms, 0, false) });
            assert_eq!((r.len(), leds(&r[0].1, c), light_of(&r[0].1, c)), (1, Some(0b11000), Some(light::PALETTE[12])), "{len}");
        }
        // A report too short for the lights, another mod's bar, the pause: nothing.
        let mut out = with(vec![2; 40]);
        assert!(sent(&mut out, 0, 1000, |ms| stars(ms, 3, false)).is_empty());
        let mut out = lit_pad(2, 64, 1);
        assert!(sent(&mut out, 0, 1000, |ms| By { owner: Some("DualSense+"), ..stars(ms, 3, false) }).is_empty());
        assert!(sent(&mut out, 1000, 2000, |ms| By { now: feel::Now { paused: true, ..full(0).now }, ..stars(ms, 3, false) }).is_empty());
    }

    /// The brightness: on the layer's own colour, on every effect, and gone with the mod.
    #[test]
    fn the_brightness_is_on_whatever_the_bar_shows() {
        use crate::watch::Seen;
        let _one = serial();
        let colours = |r: &[(u64, Vec<u8>)], c| r.iter().map(|(_, r)| light_of(r, c).unwrap()).collect::<Vec<_>>();
        for (id, len, c) in SIZES {
            let at = |bright, base| light::Look { bright, base, ..light::Look::default() };
            let idle = |ms, look| By { look, ..let_go(full(ms)) };
            let mut out = lit_pad(id, len, c);
            // The layer's colour, (10, 20, 30): as it is, then with a quarter of its light, once.
            assert!(sent(&mut out, 0, 500, |ms| idle(ms, at(100, None))).is_empty(), "{len}");
            assert_eq!(colours(&sent(&mut out, 500, 1500, |ms| idle(ms, at(50, None))), c), [[3, 5, 8]], "{len}");
            // Its next report, another colour in it: that one dimmed, and known as it is.
            let mut r = lit(id, len, c);
            r[c + 44..c + 47].copy_from_slice(&[200, 100, 0]);
            out.take(&mut r, c, &idle(1500, at(50, None)));
            assert_eq!((light_of(&r, c), out.theirs), (Some([50, 25, 0]), Some([200, 100, 0])), "{len}");
            // The mod leaves: as bright as the layer has it.
            assert_eq!(out.farewell().and_then(|r| light_of(&r, c)), Some([200, 100, 0]), "{len}");
            // An effect, and the default colour after it; nothing is dimmed twice.
            let red = |ms, look| By { seen: Seen { torch: true, ..Seen::default() }, ..idle(ms, light::Look { torch: [200; 3], ..look }) };
            assert_eq!(colours(&sent(&mut out, 1600, 2600, |ms| red(ms, at(50, Some([0, 0, 200])))), c), [[50; 3]], "{len}");
            assert_eq!(colours(&sent(&mut out, 2600, 3600, |ms| idle(ms, at(50, Some([0, 0, 200])))), c), [[0, 0, 50]], "{len}");
            assert_eq!(colours(&sent(&mut out, 3600, 4600, |ms| idle(ms, at(0, None))), c), [[0; 3]], "{len}: 0%");
            assert_eq!(colours(&sent(&mut out, 4600, 5600, |ms| idle(ms, at(100, None))), c), [[200, 100, 0]], "{len}: 100%, the layer's");
            // Another mod's bar is not dimmed.
            assert!(sent(&mut out, 5600, 6600, |ms| By { owner: Some("DualSense+"), ..idle(ms, at(20, None)) }).is_empty(), "{len}");
        }
        // A blink keeps its pace and its share: only the light is less.
        let run = |bright| {
            let mut out = lit_pad(2, 64, 1);
            let look = light::Look { bright, gas: Some([200, 0, 0]), ..light::Look::default() };
            sent(&mut out, 0, 3000, |ms| By { look, ..full(ms) }).iter().map(|(ms, r)| (*ms, light_of(r, 1).unwrap()[0])).collect::<Vec<_>>()
        };
        let (all, half) = (run(100), run(50));
        assert!(all.len() > 8 && half == all.iter().map(|&(ms, v)| (ms, if v == 0 { 0 } else { 50 })).collect::<Vec<_>>(), "{half:?}");
    }

    /// A storm: the default colour goes dark, the flashes over it, and comes back after it.
    #[test]
    fn the_default_colour_goes_dark_with_a_storm() {
        use crate::watch::Seen;
        let _one = serial();
        let colours = |r: &[(u64, Vec<u8>)], c| r.iter().map(|(_, r)| light_of(r, c).unwrap()).collect::<Vec<_>>();
        for (id, len, c) in SIZES {
            for (base, own) in [(None, [160, 80, 0]), (Some([0, 160, 0]), [0, 160, 0])] {
                let look = light::Look { base, bolt: [200; 3], ..light::Look::default() };
                let idle = |ms, storm, bolt| By { look, seen: Seen { storm, bolt, ..Seen::default() }, ..let_go(full(ms)) };
                let mut out = lit_pad(id, len, c);
                (out.theirs, out.shown) = (Some([160, 80, 0]), Some([160, 80, 0]));
                let _ = sent(&mut out, 0, 500, |ms| idle(ms, false, None));
                assert_eq!(out.shown, Some(own), "{len}");
                // Lightning far off, not seen: it fades out within a second and stays dark.
                let r = sent(&mut out, 1000, 9000, |ms| idle(ms, true, None));
                let went = colours(&r, c);
                assert!(r.len() <= 16 && r.last().unwrap().0 <= 2010 && went.last() == Some(&[0; 3]), "{len}: {went:?}");
                assert!(went.windows(2).all(|w| (0..3).all(|i| w[1][i] <= w[0][i])), "{len}: {went:?}");
                // One that is seen: white, fading into the dark, and nothing else.
                let r = sent(&mut out, 9000, 12_000, |ms| idle(ms, true, (ms < 9720).then_some((1, true))));
                let flash = colours(&r, c);
                assert!(flash[0] == [200; 3] && flash.last() == Some(&[0; 3]) && flash.iter().all(|f| f[0] == f[1] && f[1] == f[2]), "{len}: {flash:?}");
                // Over: back within three seconds, once, and then left alone.
                let r = sent(&mut out, 40_000, 50_000, |ms| idle(ms, false, None));
                let back = colours(&r, c);
                assert!(r.len() <= 17 && back.last() == Some(&own), "{len}: {back:?}");
                assert!(back.windows(2).all(|w| (0..3).all(|i| w[1][i] >= w[0][i])), "{len}: {back:?}");
                // The first flash of a storm covers the change: the old colour is not seen after it.
                let r = sent(&mut out, 60_000, 63_000, |ms| idle(ms, true, (ms < 60_720).then_some((2, true))));
                let first = colours(&r, c);
                assert!(first[0] == [200; 3] && first.last() == Some(&[0; 3]) && first.iter().all(|f| f[0] == f[1] && f[1] == f[2]), "{len}: {first:?}");
                // An effect meanwhile is as ever, the dark after it.
                let torch = |ms| By { seen: Seen { storm: true, torch: true, ..Seen::default() }, ..idle(ms, true, None) };
                assert_eq!(colours(&sent(&mut out, 63_000, 64_000, torch), c), [light::PALETTE[12]], "{len}");
                assert_eq!(colours(&sent(&mut out, 64_000, 65_000, |ms| idle(ms, true, None)), c), [[0; 3]], "{len}");
                assert_eq!(out.farewell().and_then(|r| light_of(&r, c)), Some([160, 80, 0]), "{len}: the mod leaves");
            }
        }
    }

    /// Boats and what flies: the throttle's colours as far as it is pulled, the beacon.
    #[test]
    fn the_throttle_and_the_beacon_are_shown() {
        use crate::light::Craft::{Beacon, Throttle};
        let _one = serial();
        let colours = |r: &[(u64, Vec<u8>)], c| r.iter().map(|(_, r)| light_of(r, c).unwrap()).collect::<Vec<_>>();
        for (id, len, c) in SIZES {
            let look = light::Look { base: Some([0; 3]), throttle: [[200, 0, 0], [0, 0, 200]], beacon: [240, 0, 0], ..light::Look::default() };
            let fly = |ms, craft, pulls| By { look, craft, now: feel::Now { pulls, kind: crate::ride::Kind::Helicopter, ..full(0).now }, ..full(ms) };
            let mut out = lit_pad(id, len, c);
            // Off: dark as on foot, whatever is pulled.
            assert_eq!(colours(&sent(&mut out, 0, 1000, |ms| fly(ms, None, [0, 255])), c), [[0; 3]], "{len}");
            assert!(sent(&mut out, 1000, 2000, |ms| fly(ms, Some(Throttle), [0, 0])).is_empty(), "{len}: not pulled");
            // R2 half, then full: brighter, never darker, and at rest no more reports.
            let half = colours(&sent(&mut out, 2000, 3000, |ms| fly(ms, Some(Throttle), [0, 128])), c);
            let whole = colours(&sent(&mut out, 3000, 4000, |ms| fly(ms, Some(Throttle), [0, 255])), c);
            assert_eq!((half.last(), whole.last()), (Some(&[0, 0, 100]), Some(&[0, 0, 200])), "{len}: {half:?} {whole:?}");
            assert!(half.iter().chain(&whole).collect::<Vec<_>>().windows(2).all(|w| w[0][2] < w[1][2]), "{len}");
            assert!(sent(&mut out, 4000, 6000, |ms| fly(ms, Some(Throttle), [0, 255])).is_empty(), "{len}");
            // L2 instead: its colour over the other within a moment. Let go: dark again.
            assert_eq!(colours(&sent(&mut out, 6000, 6300, |ms| fly(ms, Some(Throttle), [255, 0])), c).last(), Some(&[200, 0, 0]), "{len}");
            let r = colours(&sent(&mut out, 6300, 9000, |ms| fly(ms, Some(Throttle), [0, 0])), c);
            assert!(r.last() == Some(&[0; 3]) && r.len() > 10, "{len}: {r:?}");
            // The beacon: a flash a second, dark in between.
            let r = sent(&mut out, 10_000, 16_000, |ms| fly(ms, Some(Beacon), [0, 255]));
            let rises: Vec<_> = r.iter().filter(|(_, r)| light_of(r, c) == Some([240, 0, 0])).map(|(ms, _)| *ms).collect();
            assert!(rises.len() == 6 && rises.windows(2).all(|w| (990..=1015).contains(&(w[1] - w[0]))), "{len}: {rises:?}");
            // Another mod's bar.
            assert!(sent(&mut lit_pad(id, len, c), 0, 3000, |ms| By { owner: Some("DualSense+"), ..fly(ms, Some(Beacon), [0, 255]) }).is_empty(), "{len}");
        }
    }

    /// The water: its colour instead of the default one, softly; a storm does not reach under it.
    #[test]
    fn the_waters_colour_is_the_bars_ground() {
        use crate::watch::Seen;
        let _one = serial();
        let colours = |r: &[(u64, Vec<u8>)], c| r.iter().map(|(_, r)| light_of(r, c).unwrap()).collect::<Vec<_>>();
        let cyan = [0, 160, 160];
        for (id, len, c) in SIZES {
            for (base, own) in [(None, [10, 20, 30]), (Some([0; 3]), [0; 3])] {
                let look = light::Look { base, bolt: [200; 3], ..light::Look::default() };
                let at = |ms, water: Option<bool>, seen| By { look, water: water.map(|under| (cyan, under)), seen, ..let_go(full(ms)) };
                let storm = Seen { storm: true, ..Seen::default() };
                let mut out = lit_pad(id, len, c);
                let _ = sent(&mut out, 0, 500, |ms| at(ms, None, Seen::default()));
                assert_eq!(out.shown, Some(own), "{len}");
                let r = sent(&mut out, 1000, 3000, |ms| at(ms, Some(true), Seen::default()));
                let went = colours(&r, c);
                assert!(r.len() <= 17 && r.last().unwrap().0 <= 1720 && went.last() == Some(&cyan), "{len}: {went:?}");
                assert!(went.windows(2).all(|w| w[1][1] >= w[0][1]), "{len}: {went:?}");
                // A storm above: nothing of it down there. At the surface it goes dark.
                assert!(sent(&mut out, 3000, 5000, |ms| at(ms, Some(true), storm)).is_empty(), "{len}");
                assert_eq!(colours(&sent(&mut out, 5000, 8000, |ms| at(ms, Some(false), storm)), c).last(), Some(&[0; 3]), "{len}");
                assert_eq!(colours(&sent(&mut out, 8000, 13_000, |ms| at(ms, Some(false), Seen::default())), c).last(), Some(&cyan), "{len}");
                // A lightning over it, and an effect: the water again after them.
                let r = colours(&sent(&mut out, 13_000, 15_000, |ms| at(ms, Some(false), Seen { bolt: (ms < 13_720).then_some((1, true)), ..Seen::default() })), c);
                assert!(r[0] == [200; 3] && r.last() == Some(&cyan), "{len}: {r:?}");
                let r = colours(&sent(&mut out, 15_000, 17_000, |ms| at(ms, Some(false), Seen { torch: ms < 16_000, ..Seen::default() })), c);
                assert_eq!(r, [light::PALETTE[12], cyan], "{len}");
                // Out of it: what was there before, and nothing more.
                let r = sent(&mut out, 17_000, 20_000, |ms| at(ms, None, Seen::default()));
                assert_eq!(colours(&r, c).last(), Some(&own), "{len}");
                assert!(sent(&mut out, 20_000, 22_000, |ms| at(ms, None, Seen::default())).is_empty(), "{len}");
            }
        }
    }

    /// Everything at once and at random, for as long as a day of play has storms: the bar
    /// never flashes more than three times within a second (a flash: the light up and down
    /// again, or down and up, by a tenth of the most there is).
    #[test]
    fn no_mix_of_effects_flashes_faster_than_is_safe() {
        use crate::light::Craft;
        use crate::watch::{Police, Seen};
        let _one = serial();
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut dice = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let mut worst = (0, String::new());
        for run in 0..std::env::var("RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(240) {
            let white = light::PALETTE[12];
            let some = |d: u64| light::PALETTE[d as usize % light::PALETTE.len()];
            let mut order = light::EFFECTS;
            for i in 0..order.len() {
                order.swap(i, dice(13) as usize);
            }
            let bright = [100, 100, 60][dice(3) as usize];
            let look = light::Look {
                base: [None, Some([0; 3]), Some(white), Some(some(dice(16)))][dice(4) as usize],
                gas: Some(white), brake: Some(some(dice(16))), throttle: [white, some(dice(16))], beacon: [white, light::RED][dice(2) as usize],
                flash: std::array::from_fn(|_| some(dice(16))), death: some(dice(16)), who: [some(dice(16)), some(dice(16))], joint: some(dice(16)), cocaine: white,
                shift_level: 1 + dice(2) as u8, bright, order, ..light::Look::default()
            };
            // Each as bright as the bar, or less.
            let mut less = |rgb: [u8; 3]| light::dim(rgb, [100, 100, 50, 20][dice(4) as usize]);
            let look = light::Look { police: look.police.map(&mut less), revs: look.revs.map(&mut less), shift: less(look.shift), flash: look.flash.map(&mut less), hearts: look.hearts.map(&mut less), ..look };
            let craft = [None, None, Some(Craft::Throttle), Some(Craft::Beacon)][dice(4) as usize];
            let revs = craft.is_none() && dice(2) == 0;
            let mut out = lit_pad(2, 64, 1);
            (out.theirs, out.shown) = (Some([0, 0, 64]), Some([0, 0, 64]));
            // Each input holds for a while of its own, short ones too.
            let mut until = [0u64; 14];
            let mut dead = false;
            let mut flashes = crate::hits::Flashes::NONE;
            let (mut police, mut torch, mut weak, mut adrenaline, mut water, mut pulls, mut t, mut healed_at) = (Police::None, false, false, false, None, [0u8; 2], 0.2f32, 0u64);
            let (mut bolt_at, mut bolt_no, mut storm_at) = (0u64, 0u8, 0u64);
            let (mut cocaine, mut smoked_at, mut who, mut who_at) = (false, 0u64, false, 0u64);
            let mut held: Option<u64> = None;
            let light = |rgb| light::Turns::light(rgb)[0];
            let mut lights = vec![(0u64, light([0, 0, 64]))];
            for ms in (2000..32_000).step_by(5) {
                for (i, end) in until.iter_mut().enumerate() {
                    if ms < *end {
                        continue;
                    }
                    *end = ms + [30, 90, 200, 400, 900, 2500][dice(6) as usize] + dice(100);
                    match i {
                        0 => police = [Police::None, Police::None, Police::Begins, Police::See, Police::Search][dice(5) as usize],
                        1 => torch = dice(3) == 0,
                        2 => weak = dice(3) == 0,
                        3 => adrenaline = dice(3) == 0,
                        4 => water = [None, Some((white, false)), Some((light::PALETTE[6], true))][dice(3) as usize],
                        5 | 6 => pulls = [[0, 0], [0, 255], [255, 0], [0, 140]][dice(4) as usize],
                        7 => t = (t + dice(100) as f32 / 100.0 - 0.5).clamp(0.0, 1.0),
                        8 => if dice(6) == 0 { healed_at = ms },
                        9 => cocaine = dice(4) == 0,
                        10 => if dice(4) == 0 { smoked_at = ms },
                        11 => if dice(4) == 0 { (who, who_at) = (dice(2) == 0, ms) },
                        12 => dead = dice(8) == 0,
                        _ => if dice(3) == 0 { flashes.add(ms, light::Flash::ALL[dice(11) as usize], dice(4) == 0) },
                    }
                }
                // As watch.rs tells them: two lightnings a second at most.
                if ms - bolt_at >= 500 && dice(150) == 0 {
                    (bolt_at, bolt_no, storm_at) = (ms, bolt_no.wrapping_add(1), ms);
                }
                if dice(300) == 0 {
                    held = if held.is_none() { Some(ms) } else { None };
                }
                let seen = Seen {
                    hands: held.map(|from| ms - from),
                    police, torch, weak, adrenaline, healed: healed_at > 0 && ms - healed_at < 1500, storm: storm_at > 0 && ms - storm_at < 3000,
                    bolt: (bolt_at > 0 && ms - bolt_at < 720).then_some((bolt_no, bolt_no % 2 == 0)),
                    flash: flashes.at(ms), who: (who_at > 0).then(|| light::who_over(ms - who_at)).flatten().map(|over| (who, over)),
                    dead, joint: (smoked_at > 0).then(|| crate::watch::joint_over(ms - smoked_at)).flatten(), cocaine, ..Seen::default()
                };
                let rev = revs.then_some(light::Rev { t: Some(t), near: Some(t), flat: None });
                let by = By { look, craft, rev, water, seen, now: feel::Now { pulls, ..full(0).now }, ..full(ms) };
                if let Some(rgb) = out.due(&by).and_then(|r| light_of(&r, 1)) {
                    lights.push((ms, light(rgb)));
                }
            }
            // Its turns, each when it is a tenth from the furthest it got.
            let mut turns: Vec<(u64, f32)> = Vec::new();
            let (mut up, mut peak) = (None, lights[0].1);
            for &(ms, v) in &lights[1..] {
                match up {
                    Some(true) if v >= peak => peak = v,
                    Some(false) if v <= peak => peak = v,
                    _ if (v - peak).abs() >= 0.1 => {
                        (up, peak) = (Some(v > peak), v);
                        turns.push((ms, v));
                    }
                    _ => {}
                }
            }
            for (i, first) in turns.iter().enumerate() {
                let n = turns[i..].iter().take_while(|t| t.0 < first.0 + 1000).count();
                if n > worst.0 {
                    worst = (n, format!("run {run}, from {} ms, {craft:?}, revs {revs}, {look:?}: {:?}", first.0, &turns[i..(i + n)]));
                }
            }
        }
        // Three flashes are six turns.
        assert!(worst.0 <= 6, "{} turns within a second: {}", worst.0, worst.1);
    }

    /// What the layer does with the bar is not the guard's matter: it goes to the pad as it
    /// is, but for the second in which one of ours was on.
    #[test]
    fn the_layers_own_flashes_go_through() {
        use crate::watch::Seen;
        let _one = serial();
        for (id, len, c) in SIZES {
            let mut out = lit_pad(id, len, c);
            let idle = |ms, torch| By { seen: Seen { torch, ..Seen::default() }, ..let_go(full(ms)) };
            let mut run = |from: u64, torch: bool| {
                (from..from + 3000).step_by(40).filter(|ms| {
                    let mut r = lit(id, len, c);
                    r[c + 44..c + 47].copy_from_slice(&if ms / 40 % 2 == 0 { [255; 3] } else { [0; 3] });
                    seal(&mut r, c);
                    let was = r.clone();
                    out.take(&mut r, c, &idle(*ms, torch));
                    r != was
                }).count()
            };
            assert_eq!(run(0, false), 0, "{len}: nothing of ours");
            assert!(run(3000, true) > 30, "{len}: the flashlight's over it");
            assert!(run(6000, false) < 25, "{len}: a second at most");
            assert_eq!(run(9000, false), 0, "{len}");
        }
    }

    /// The guard against too many flashes is for what several effects do together: each on
    /// its own is slow enough without it.
    #[test]
    fn one_effect_alone_is_never_held_back() {
        use crate::watch::{Police, Seen};
        let _one = serial();
        let idle = |ms, seen| By { seen, ..let_go(full(ms)) };
        let driving = |ms: u64, pulls, near| By { rev: Some(light::Rev { t: Some(0.95), near, flat: None }), now: feel::Now { pulls, ..full(0).now }, look: light::Look { shift_level: 2, ..light::Look::default() }, ..full(ms) };
        let all: [(&str, &dyn Fn(u64) -> By); 17] = [
            ("a chase", &|ms| idle(ms, Seen { police: if ms < 1360 { Police::Begins } else { Police::See }, ..Seen::default() })),
            ("the search", &|ms| idle(ms, Seen { police: Police::Search, ..Seen::default() })),
            ("lightning after lightning", &|ms| idle(ms, Seen { bolt: Some(((ms / 500) as u8, ms / 500 % 2 == 0)), ..Seen::default() })),
            ("low health", &|ms| idle(ms, Seen { weak: true, ..Seen::default() })),
            ("healed", &|ms| idle(ms, Seen { healed: ms % 3000 < 1500, ..Seen::default() })),
            ("death", &|ms| idle(ms, Seen { dead: true, ..Seen::default() })),
            ("a flash", &|ms| idle(ms, Seen { flash: (ms % 2000 < light::FLASH).then_some(((ms / 2000) as u8, light::Flash::Killed, false)), ..Seen::default() })),
            ("a long flash", &|ms| idle(ms, Seen { flash: (ms % 5000 < light::Flash::ProfileDown.pace(true).lasts()).then_some(((ms / 5000) as u8, light::Flash::ProfileDown, true)), ..Seen::default() })),
            ("cocaine", &|ms| idle(ms, Seen { cocaine: ms % 9000 < 6500, adrenaline: ms % 9000 >= 3000, ..Seen::default() })),
            ("a joint", &|ms| idle(ms, Seen { joint: crate::watch::joint_over(ms % 4_000), ..Seen::default() })),
            ("switched", &|ms| idle(ms, Seen { who: light::who_over(ms % 5000).map(|over| (ms % 10_000 < 5000, over)), ..Seen::default() })),
            ("adrenaline", &|ms| idle(ms, Seen { adrenaline: true, ..Seen::default() })),
            ("full gas", &full),
            ("full brake", &|ms| By { now: feel::Now { pulls: [255, 0], ..full(0).now }, ..full(ms) }),
            ("the shift light", &|ms| driving(ms, [0, 200], Some(1.0))),
            ("the beacon", &|ms| By { craft: Some(light::Craft::Beacon), ..idle(ms, Seen::default()) }),
            ("the throttle", &|ms| By { craft: Some(light::Craft::Throttle), ..driving(ms, [[0, 255], [255, 0]][(ms / 400 % 2) as usize], None) }),
        ];
        for (name, by) in all {
            let run = |guarded: bool| {
                let mut out = lit_pad(2, 64, 1);
                (0..10_000).step_by(5).filter_map(|ms| {
                    if !guarded {
                        out.turns = light::Turns::none(out.shown);
                    }
                    out.due(&by(ms)).and_then(|r| light_of(&r, 1)).map(|rgb| (ms, rgb))
                }).collect::<Vec<_>>()
            };
            let as_meant = run(false);
            assert!(!as_meant.is_empty(), "{name}");
            assert_eq!(run(true), as_meant, "{name}");
        }
    }

    /// A steady colour is there again on a new handle, and after a report the pad did not
    /// take; a pad whose bar was never touched stays so.
    #[test]
    fn a_steady_colour_comes_again_on_a_new_handle() {
        let _one = serial();
        let yellow = [255, 255, 0];
        for base in [Some([0, 0, 255]), Some([0; 3]), None] {
            let look = light::Look { base, ..light::Look::default() };
            let idle = |ms| By { look, ..let_go(full(ms)) };
            let mut out = lit_pad(2, 64, 1);
            out.note(yellow);
            out.shown = Some(yellow);
            let first = sent(&mut out, 0, 500, idle);
            assert_eq!(first.first().and_then(|r| light_of(&r.1, 1)), base);
            out.close();
            (out.own, out.layer, out.pid) = (1, 1, 0x0DF2);
            let r = sent(&mut out, 500, 1500, idle);
            assert_eq!((r.len(), r.first().and_then(|r| light_of(&r.1, 1))), (usize::from(base.is_some()), base), "a new handle");
            if let Some((_, r)) = first.first() {
                out.lost(r);
                assert_eq!(sent(&mut out, 1500, 2500, idle).len(), 1, "lost");
            }
            assert!(sent(&mut out, 2500, 3500, idle).is_empty());
        }
    }

    /// `first` in this order, then all the others in theirs.
    fn order(first: &[light::Effect]) -> [light::Effect; light::EFFECTS.len()] {
        let mut all = first.iter().copied().chain(light::EFFECTS.into_iter().filter(|e| !first.contains(e)));
        std::array::from_fn(|_| all.next().unwrap())
    }

    /// Every effect in its place: what is higher is shown, the water's colour too.
    #[test]
    fn the_player_puts_every_effect_in_its_place() {
        use crate::watch::{Police, Seen};
        use light::Effect::*;
        let _one = serial();
        let all = Seen {
            police: Police::See, torch: true, weak: true, adrenaline: true, dead: true, who: Some((true, 0)),
            flash: Some((1, light::Flash::Killed, false)), bolt: Some((1, true)), ..Seen::default()
        };
        let (cyan, magenta, white, red, yellow) = (light::PALETTE[6], light::PALETTE[10], light::PALETTE[12], light::RED, light::PALETTE[2]);
        let look = |first: &[light::Effect]| light::Look { order: order(first), who: [white, magenta], ..light::Look::default() };
        // What is shown after a second of `seen`, in the water or not.
        let shown = |first: &[light::Effect], seen: Seen, water: bool| {
            let mut out = lit_pad(2, 64, 1);
            let r = sent(&mut out, 0, 1500, |ms| By { look: look(first), seen, water: water.then_some((cyan, true)), ..let_go(full(ms)) });
            r.iter().map(|(_, r)| light_of(r, 1).unwrap()).collect::<Vec<_>>()
        };
        assert_eq!(shown(&[Who], all, false), [magenta]);
        assert_eq!(shown(&[Torch], all, false), [white]);
        assert_eq!(shown(&[Adrenaline], all, false), [yellow]);
        assert_eq!(shown(&[Hits], all, false)[0], red);
        assert_eq!(shown(&[Profile, Love, Joint, Torch], all, false), [white], "it is a hit, and no joint: neither has anything to show");
        assert_eq!(shown(&[Police], all, true)[..2], [red, light::PALETTE[8]], "before the water");
        assert_eq!(shown(&[Water], all, true).last(), Some(&cyan), "the water before all of them");
        assert_eq!(shown(&[Water], all, false)[0], shown(&[Dying], all, false)[0], "on land it is no matter");
        assert_eq!(shown(&[Torch, Water], Seen { torch: false, ..all }, true).last(), Some(&cyan));
        assert_eq!(shown(&[Torch, Water], all, true), [white]);
        // In a boat: the driving, or the water's.
        let drive = |first: &[light::Effect]| {
            let mut out = lit_pad(2, 64, 1);
            let r = sent(&mut out, 0, 1500, |ms| By { look: light::Look { gas: Some(magenta), ..look(first) }, water: Some((cyan, false)), ..full(ms) });
            r.iter().map(|(_, r)| light_of(r, 1).unwrap()).collect::<Vec<_>>()
        };
        assert!(drive(&[Drive]).contains(&magenta) && !drive(&[Water]).contains(&magenta));
        assert_eq!(drive(&[Water]).last(), Some(&cyan));
    }

    /// The police: two colours in turn, slower while they search; the player's order.
    #[test]
    fn the_first_effect_with_something_to_show_is_shown() {
        use crate::watch::{Police, Seen};
        use light::Effect::{Drive, Torch, Weak};
        let _one = serial();
        let (red, blue, white, dark) = (light::RED, light::PALETTE[8], light::PALETTE[12], [0; 3]);
        let idle = |ms| let_go(full(ms));
        let see = |ms| By { seen: Seen { police: Police::See, torch: true, ..Seen::default() }, ..idle(ms) };
        let search = |ms| By { seen: Seen { police: Police::Search, ..Seen::default() }, ..idle(ms) };
        let torch = |ms| By { seen: Seen { torch: true, ..Seen::default() }, ..idle(ms) };
        for (id, len, c) in SIZES {
            let colours = |r: &[(u64, Vec<u8>)]| r.iter().map(|(_, r)| light_of(r, c).unwrap()).collect::<Vec<_>>();
            let mut out = lit_pad(id, len, c);
            let r = sent(&mut out, 0, 200, torch);
            assert_eq!(colours(&r), [white], "{len}: steady, sent once");
            let mut all = sent(&mut out, 200, 1200, see);
            assert_eq!(colours(&all)[..4], [red, blue, red, blue], "{len}: before the flashlight");
            let r = sent(&mut out, 1200, 4900, search);
            assert_eq!(colours(&r)[..3], [red, blue, red], "{len}");
            assert!(r.windows(2).skip(1).all(|w| w[1].0 - w[0].0 >= 1190), "{len}: far slower");
            all.extend(r);
            let r = sent(&mut out, 4900, 6300, idle);
            assert_eq!(colours(&r), [[10, 20, 30]], "{len}: theirs, once");
            assert!(all.windows(2).all(|w| w[1].0 - w[0].0 >= 215), "{len}: {:?}", all.iter().map(|a| a.0).collect::<Vec<_>>());
            // It begins: quick changes, then theirs again (nobody there yet).
            let mut out = lit_pad(id, len, c);
            let r = sent(&mut out, 0, 2000, |ms| By { seen: Seen { police: if ms < 1360 { Police::Begins } else { Police::None }, ..Seen::default() }, ..idle(ms) });
            assert_eq!(colours(&r), [red, blue, red, blue, red, blue, red, blue, [10, 20, 30]], "{len}");
            assert!(r.windows(7).all(|w| w[6].0 - w[0].0 > 1000), "{len}: under 3 a second");
            // Or on into the chase, no faster between the two.
            let mut out = lit_pad(id, len, c);
            let r = sent(&mut out, 0, 2500, |ms| By { seen: Seen { police: if ms < 1360 { Police::Begins } else { Police::See }, ..Seen::default() }, ..idle(ms) });
            assert!(colours(&r).chunks(2).all(|p| p[0] == red && p.get(1).is_none_or(|b| *b == blue)), "{len}: always in turn");
            assert!(r.windows(7).all(|w| w[6].0 - w[0].0 > 1000), "{len}");
            // Full gas under the flashlight, as the order has it.
            let mut out = lit_pad(id, len, c);
            let both = |ms| By { seen: torch(0).seen, ..full(ms) };
            assert_eq!(colours(&sent(&mut out, 0, 1000, both)), [white], "{len}");
            let look = light::Look { gas: Some([0, 255, 0]), order: order(&[Drive, Torch, Weak]), ..light::Look::default() };
            let r = sent(&mut out, 1000, 1900, |ms| By { look, ..both(ms) });
            assert_eq!(colours(&r)[..3], [[0, 255, 0], dark, [0, 255, 0]], "{len}: the driving first");
            let r = sent(&mut out, 1900, 3000, |ms| By { look, ..torch(ms) });
            assert_eq!(colours(&r).last(), Some(&white), "{len}: let go, the flashlight again");
            assert_eq!(colours(&sent(&mut out, 3000, 4000, |ms| By { now: feel::Now { paused: true, ..torch(0).now }, ..torch(ms) })), [[10, 20, 30]], "{len}: paused");
        }
        // It changes from one to another and back every few ms: still no faster.
        for every in [20, 45, 60, 100, 130, 170, 210, 240, 300] {
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 8000, |ms| match ms / every % 4 { 0 => see(ms), 1 => search(ms), 2 => torch(ms), _ => By { look: light::Look { gas: Some(blue), ..light::Look::default() }, ..full(ms) } });
        let gaps = r.windows(5).filter(|w| w[4].0 - w[0].0 < 860).count();
        assert_eq!(gaps, 0, "{every}: {:?}", r.iter().map(|a| a.0).collect::<Vec<_>>());
        }
        // Another mod has the bar; the layer sets no colour: the default blue comes back.
        let mut out = lit_pad(2, 64, 1);
        assert!(sent(&mut out, 0, 1000, |ms| By { owner: Some("DualSense+"), ..see(ms) }).is_empty());
        // Lightning: at once and fading, over the colour there was; then that again.
        let mut out = lit_pad(2, 64, 1);
        let look = light::Look { order: order(&[light::Effect::Storm]), ..light::Look::default() };
        let r = sent(&mut out, 0, 3000, |ms| By { look, seen: Seen { bolt: (1000..1720).contains(&ms).then_some((1, true)), adrenaline: ms < 2500, ..Seen::default() }, ..idle(ms) });
        let all: Vec<_> = r.iter().map(|(ms, r)| (*ms, light_of(r, 1).unwrap())).collect();
        let yellow = light::PALETTE[2];
        assert_eq!((all[0].1, all[1].1), (yellow, white), "{all:?}");
        assert!((1000..1020).contains(&all[1].0) && (10..=15).contains(&all.len()), "{all:?}");
        assert_eq!(all.last().unwrap().1, [10, 20, 30]);
        assert!(all[2..].windows(2).all(|w| w[1].1[2] <= w[0].1[2] || w[1].1 == [10, 20, 30]), "it only fades: {all:?}");
        // Dead, police still present: six heartbeats, dark while the player lies dead, then the police effect.
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 9000, |ms| By { seen: Seen { dead: ms < 7000, police: if ms < 7000 { Police::See } else { Police::None }, ..Seen::default() }, ..idle(ms) });
        let all: Vec<_> = r.iter().map(|(ms, r)| (*ms, light_of(r, 1).unwrap())).collect();
        assert!(all.iter().all(|(ms, c)| *ms >= 7000 || c[1] == 0 && c[2] == 0), "{all:?}");
        let rises = all.windows(2).filter(|w| w[0].1 == [0; 3] && w[1].1 != [0; 3] && w[1].0 < 7000).count();
        assert_eq!((rises, all.last().unwrap().1), (5, [10, 20, 30]), "{all:?}");
        // Switched to Lucia: her colour, then softly theirs; the police wait.
        let mut out = lit_pad(0x31, 78, 3);
        let r = sent(&mut out, 0, 3000, |ms| By { seen: Seen { who: light::who_over(ms).map(|over| (true, over)), ..Seen::default() }, ..idle(ms) });
        assert_eq!(light_of(&r[0].1, 3), Some(light::PALETTE[10]));
        assert!(r[1].0 >= 1400 && (6..=12).contains(&r.len()), "{}", r.len());
        assert_eq!(light_of(&r.last().unwrap().1, 3), Some([10, 20, 30]));
        // The player was driving as the other character and is on foot now: Lucia's colour fades to the dark
        // state that follows it, not to the engine colour of that car.
        let who = |ms: u64| Seen { who: ms.checked_sub(1000).and_then(light::who_over).map(|over| (true, over)), ..Seen::default() };
        let dark = light::Look { base: Some([0; 3]), ..light::Look::default() };
        let mut out = lit_pad(2, 64, 1);
        let rev = Some(light::Rev { t: Some(0.6), near: None, flat: None });
        let r = sent(&mut out, 0, 4000, |ms| By { look: dark, rev: rev.filter(|_| ms < 1000), seen: who(ms), ..idle(ms) });
        let all: Vec<_> = r.iter().map(|(ms, r)| (*ms, light_of(r, 1).unwrap())).filter(|(ms, _)| *ms >= 1000).collect();
        assert_eq!((all[0].1, all.last().unwrap().1), (light::PALETTE[10], [0; 3]), "{all:?}");
        assert!(all.windows(2).all(|w| (0..3).all(|i| w[1].1[i] <= w[0].1[i])), "it only fades: {all:?}");
        // In another car: to the colour of that one's engine.
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 4000, |ms| By { look: dark, rev: Some(light::Rev { t: Some(if ms < 1000 { 0.1 } else { 0.6 }), near: None, flat: None }), seen: who(ms), ..idle(ms) });
        let of = |t| light::tint(t, dark.revs);
        let last = light_of(&r[r.len() - 2].1, 1).unwrap();
        assert!(light_of(&r.last().unwrap().1, 1) == Some(of(0.6)) && (0..3).all(|i| last[i].abs_diff(of(0.6)[i]) <= 30), "{last:?}");
        // Hers stays: no change at all as it is over.
        let look = light::Look { base: Some(light::PALETTE[10]), ..dark };
        let his = light::Look { base: Some(light::PALETTE[7]), ..dark };
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 4000, |ms| By { look: if ms < 1000 { his } else { look }, seen: who(ms), ..idle(ms) });
        assert_eq!(r.iter().map(|r| light_of(&r.1, 1).unwrap()).collect::<Vec<_>>(), [light::PALETTE[7], light::PALETTE[10]]);
        // Shot down, then dead, and a violent action: each its colour, then dark, and what was there comes
        // back only after the last.
        let mut flashes = crate::hits::Flashes::NONE;
        flashes.add(1000, light::Flash::Down, false);
        let mut told = std::collections::HashMap::new();
        for ms in (1000..5000u64).step_by(5) {
            if ms == 1300 {
                flashes.add(ms, light::Flash::Killed, false);
                flashes.add(ms, light::Flash::ProfileDown, false);
            }
            told.insert(ms, flashes.at(ms));
        }
        let orange = light::Look { base: Some(light::PALETTE[1]), ..light::Look::default() };
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 5000, |ms| By { look: orange, seen: Seen { flash: told.get(&ms).copied().flatten(), ..Seen::default() }, ..idle(ms) });
        let all: Vec<_> = r.iter().map(|(ms, r)| (*ms, light_of(r, 1).unwrap())).collect();
        let at = |rgb| all.iter().find(|a| a.1 == rgb).map(|a| a.0);
        let [down, killed, bad] = [light::PALETTE[2], light::RED, light::PALETTE[9]].map(|c| at(c).unwrap());
        assert!((1000..=1010).contains(&down) && (1450..=1460).contains(&killed) && (1900..=1910).contains(&bad), "{all:?}");
        assert!(!all.iter().any(|&(ms, c)| (1000..2380).contains(&ms) && c[1] > 0 && c[0] / 3 > c[1] && c[2] == 0), "nothing of the orange between them: {all:?}");
        assert_eq!((all[0].1, all.last().unwrap().1), (light::PALETTE[1], light::PALETTE[1]));
        assert!(all.last().unwrap().0 < 2620, "{all:?}");
        // A hug: its colour for over a second, dark, then what was there; a whole level: three times.
        for (long, lit, over) in [(false, 1, 2400..2480), (true, 3, 3900..4000)] {
            let mut flashes = crate::hits::Flashes::NONE;
            flashes.add(1000, light::Flash::LoveUp, long);
            let told: Vec<_> = (0..5000).map(|ms| (ms >= 1000).then(|| flashes.at(ms)).flatten()).collect();
            let mut out = lit_pad(2, 64, 1);
            let r = sent(&mut out, 0, 5000, |ms| By { look: orange, seen: Seen { flash: told[ms as usize], ..Seen::default() }, ..idle(ms) });
            let all: Vec<_> = r.iter().map(|(ms, r)| (*ms, light_of(r, 1).unwrap())).collect();
            let full: Vec<u64> = all.windows(2).filter(|w| w[0].1 == light::PALETTE[11]).map(|w| w[1].0 - w[0].0).collect();
            assert!(full.len() == lit && full.iter().all(|t| (if long { 595..=610 } else { 1075..=1090 }).contains(t)), "{full:?} {all:?}");
            assert!(over.contains(&all.last().unwrap().0) && all.last().unwrap().1 == light::PALETTE[1] && all.iter().any(|a| a.1 == [0; 3]), "{all:?}");
        }
        // Healed: green, once, then theirs.
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 3000, |ms| By { seen: Seen { healed: ms < 1500, police: Police::None, ..Seen::default() }, ..idle(ms) });
        assert_eq!(r.iter().map(|r| light_of(&r.1, 1).unwrap()).collect::<Vec<_>>(), [[0, 255, 0], [10, 20, 30]]);
        // Low health: a pulse, in few reports.
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 1600, |ms| By { seen: Seen { weak: true, police: Police::See, torch: true, ..Seen::default() }, ..idle(ms) });
        assert!((10..=21).contains(&r.len()) && light_of(&r[0].1, 1) == Some(red) && r.iter().any(|(_, r)| light_of(r, 1) == Some([26, 0, 0])), "{}", r.len());
    }

    /// Colours of one's own: lit first, in turn with dark, each pedal its own, then theirs.
    #[test]
    fn it_blinks_in_the_colours_chosen() {
        let _one = serial();
        let look = light::Look { gas: Some([0, 255, 0]), brake: Some([255, 0, 0]), ..light::Look::default() };
        for (id, len, c) in SIZES {
            let colours = |r: &[(u64, Vec<u8>)]| r.iter().map(|(_, r)| light_of(r, c).unwrap()).collect::<Vec<_>>();
            let mut out = lit_pad(id, len, c);
            let gas = |ms| By { look, ..full(ms) };
            let mut all = sent(&mut out, 0, 600, gas);
            assert_eq!(colours(&all), [[0, 255, 0], [0; 3], [0, 255, 0]], "{len}");
            let brake = crate::trigger::Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1]);
            let r = sent(&mut out, 600, 1200, |ms| By { now: feel::Now { pulls: [255, 0], titles: [Some(brake), None], ..full(0).now }, ..gas(ms) });
            assert_eq!(colours(&r)[..2], [[0; 3], [255, 0, 0]], "{len}: the brake's from its next lit half");
            all.extend(r);
            let r = sent(&mut out, 1200, 2200, |ms| let_go(gas(ms)));
            assert_eq!(colours(&r), [[10, 20, 30]], "{len}: theirs, once");
            all.extend(r);
            assert!(all.windows(2).all(|w| w[1].0 - w[0].0 >= 215), "{len}: {:?}", all.iter().map(|a| a.0).collect::<Vec<_>>());
            // A bar the layer keeps black blinks too, and is black again.
            let mut out = lit_pad(id, len, c);
            out.note([0; 3]);
            out.shown = Some([0; 3]);
            assert_eq!(colours(&sent(&mut out, 0, 100, gas)), [[0, 255, 0]]);
            assert_eq!(colours(&sent(&mut out, 100, 900, |ms| let_go(gas(ms)))), [[0; 3]]);
        }
    }

    /// The pad did not take it: the colour and the triggers are due again.
    #[test]
    fn a_lost_report_is_made_good() {
        let _one = serial();
        for (id, len, c) in SIZES {
            let mut out = lit_pad(id, len, c);
            assert_eq!(sent(&mut out, 0, 50, full).len(), 1, "dark");
            let r = sent(&mut out, 300, 700, |ms| let_go(full(ms)));
            assert_eq!(light_of(&r[0].1, c), Some([10, 20, 30]), "{len}");
            out.lost(&r[0].1);
            let r = sent(&mut out, 700, 1500, |ms| let_go(full(ms)));
            assert_eq!((r.len(), light_of(&r[0].1, c)), (1, Some([10, 20, 30])), "{len}: once more, once");
        }
    }

    #[test]
    fn nothing_of_ours_where_nothing_changed() {
        let _one = serial();
        for (id, len, c) in SIZES {
            let mut out = lit_pad(id, len, c);
            assert!(sent(&mut out, 0, 2000, |ms| let_go(full(ms))).is_empty(), "{len}");
            assert!(sent(&mut out, 0, 2000, |ms| By { level: 0, ..full(ms) }).is_empty(), "{len}");
        }
        // Another mod has the bar, and no colour from the layer: nothing either.
        let mut out = with(blank(false, 64));
        assert!(sent(&mut out, 0, 2000, |ms| By { owner: Some("DualSense PS5"), ..full(ms) }).is_empty());
        assert_eq!(out.theirs, None);
    }

    /// A report that only changes the colour keeps the rumble as the layer last asked for
    /// it, flags and bytes: without its flags the pad stops it. The triggers are not sent again.
    #[test]
    fn a_colour_alone_leaves_the_motors_alone() {
        let _one = serial();
        for (id, len, c) in SIZES {
            let mut last = lit(id, len, c);
            (last[c], last[c + 2], last[c + 3], last[c + 38]) = (0x03 | 0x0C, 0x80, 0x40, 0x07);
            seal(&mut last, c);
            let mut out = with(last.clone());
            out.note([10, 20, 30]);
            out.shown = Some([10, 20, 30]);
            let r = sent(&mut out, 0, 50, full);
            assert_eq!(r.len(), 1);
            let r = &r[0].1;
            assert_eq!((r[c], r[c + 1], r[c + 38] & 0x07), (3, 0x04, 0x04), "{len}: a rumble goes on");
            assert_eq!((r[c + 2], r[c + 3]), (0x80, 0x40), "{len}: the motor bytes as they were");
            assert_eq!(light_of(r, c), Some([0; 3]));
            for i in 0..len {
                let ours = [c, c + 1, c + 38].contains(&i) || (c + 44..c + 47).contains(&i) || (c == 3 && (74..78).contains(&i));
                assert!(ours || r[i] == last[i], "{len}: {i}");
            }
            if c == 3 {
                assert_eq!(r[74..78], crc32(&[&[0xA2], &r[..74]]).to_le_bytes());
            }
        }
    }

    /// The triggers and the colour changed in one of the layer's reports: its Bluetooth
    /// checksum is still right.
    #[test]
    fn the_checksum_is_right_with_both_changed() {
        let _one = serial();
        let a = [0x21, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        for len in [78, 547] {
            let mut out = lit_pad(0x31, len, 3);
            let mut r = lit(0x31, len, 3);
            out.take(&mut r, 3, &By { want: [None, Some(a)], ..full(0) });
            assert_eq!((triggers(&r, 3), light_of(&r, 3)), ([None, Some(a)], Some([0; 3])), "{len}");
            assert_eq!(r[74..78], crc32(&[&[0xA2], &r[..74]]).to_le_bytes(), "{len}");
        }
    }

    /// While the haptics play, neither the launcher's reports nor ours ask the pad for its ordinary
    /// rumble (the pad would mute them); once they end the launcher's is back on the pad, once.
    #[test]
    fn no_rumble_is_asked_for_while_the_haptics_play() {
        let _one = serial();
        for (id, len, c) in SIZES {
            for newer in [false, true] {
                let asks = |heavy: u8, light: u8| {
                    let mut r = blank(id == 0x31, len);
                    (r[c], r[c + 2], r[c + 3]) = (if newer { 0x02 } else { 0x03 }, light, heavy);
                    r[c + 38] = if newer { 0x04 } else { 0 };
                    seal(&mut r, c);
                    r
                };
                let quiet = |r: &[u8]| {
                    assert_eq!((r[c] & 3, r[c + 38] & 4, r[c + 2], r[c + 3]), (0, 0, 0, 0), "{len} {newer}");
                    assert!(c == 1 || r[74..78] == crc32(&[&[0xA2], &r[..74]]).to_le_bytes());
                };
                let by = |ms, haptics| By { haptics, ..let_go(full(ms)) };
                let mut out = with(blank(id == 0x31, len));
                // Without them: as it is, and nothing of ours.
                let mut r = asks(200, 100);
                out.take(&mut r, c, &by(0, false));
                assert_eq!((r, out.due(&by(5, false)), out.due(&by(50, false))), (asks(200, 100), None, None), "{len} {newer}");
                // They begin: the pad is told at once, and once.
                quiet(&out.due(&by(60, true)).unwrap());
                assert_eq!((out.due(&by(65, true)), out.due(&by(100, true))), (None, None));
                let mut r = asks(50, 0);
                out.take(&mut r, c, &by(110, true));
                quiet(&r);
                assert_eq!((crate::haptics::asked(), out.due(&by(115, true))), ([50.0 / 255.0, 0.0], None));
                // One of ours for the triggers.
                let pull = |ms, haptics| By { want: [Some([0x21; 11]), None], ..by(ms, haptics) };
                assert_eq!(out.due(&pull(120, true)), None, "the launcher is given a moment");
                let r = out.due(&pull(140, true)).unwrap();
                quiet(&r);
                assert_eq!(triggers(&r, c)[0], Some([0x21; 11]));
                // They end: its rumble again, once.
                let r = out.due(&pull(150, false)).unwrap();
                assert_eq!((motors(&r, c), rumbles(&r, c)), ([50.0 / 255.0, 0.0], true), "{len} {newer}");
                assert_eq!((out.due(&pull(155, false)), out.due(&pull(200, false))), (None, None));
                // Nothing to bring back.
                out.take(&mut asks(0, 0), c, &pull(210, true));
                assert_eq!((crate::haptics::asked(), out.due(&pull(215, false)), out.due(&pull(260, false))), ([0.0; 2], None, None));
            }
        }
        // A pad just found: whether it rumbles is not known, so it is told.
        let mut out = with(blank(false, 64));
        let by = |ms| By { haptics: true, ..let_go(full(ms)) };
        assert!(out.due(&by(0)).is_some_and(|r| !rumbles(&r, 1)) && out.due(&by(50)).is_none());
        crate::haptics::motors([0.0; 2]);
    }

    /// Where the haptics need the pad's whole sound output open, its speaker is shut by a report,
    /// whatever the launcher says of it; then it is as loud again as the launcher had it, or as it goes.
    #[test]
    fn the_speaker_is_shut_while_the_output_is_open() {
        let _one = serial();
        for (id, len, c) in SIZES {
            for theirs in [None, Some(0x50)] {
                let by = |ms, shut| By { shut, ..let_go(full(ms)) };
                let speaker = |r: &[u8]| (r[c] & SPEAKER != 0).then_some(r[c + LOUD]);
                let says = |loud: Option<u8>| {
                    let mut r = blank(id == 0x31, len);
                    if let Some(loud) = loud {
                        put_speaker(&mut r, c, loud);
                    }
                    r
                };
                let mut out = with(blank(id == 0x31, len));
                let mut r = says(theirs);
                out.take(&mut r, c, &by(0, false));
                assert_eq!((r, out.due(&by(50, false))), (says(theirs), None), "{len}: nothing of ours without them");
                let r = out.due(&by(60, true)).unwrap();
                assert_eq!((speaker(&r), &r[c + 1..c + LOUD]), (Some(0), &[0u8; 4][..]));
                assert!(c == 1 || r[74..78] == crc32(&[&[0xA2], &r[..74]]).to_le_bytes());
                assert_eq!((out.shut, out.due(&by(65, true)), out.due(&by(100, true))), (true, None, None), "once");
                // The launcher's own, with and without a word on it.
                for (says_so, gets) in [(None, None), (theirs, theirs.map(|_| 0))] {
                    let mut r = says(says_so);
                    out.take(&mut r, c, &by(110, true));
                    assert_eq!((speaker(&r), out.due(&by(115, true))), (gets, None), "{len}");
                }
                // The mod leaves just then, or they end.
                let back = theirs.unwrap_or(LOUDEST);
                assert_eq!(speaker(&out.farewell().unwrap()), Some(back));
                assert_eq!(out.due(&by(120, false)).map(|r| speaker(&r)), Some(Some(back)), "{len}");
                assert_eq!((out.due(&by(125, false)), out.due(&by(200, false)), out.farewell()), (None, None, None));
            }
        }
    }

    /// The end: ENDED is set with the report made, and nothing of ours comes after it.
    #[test]
    fn the_end_puts_the_colour_back_and_ends_everything() {
        let _one = serial();
        let a = [0x21, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        for (id, len, c) in SIZES {
            for stiff in [false, true] {
                ENDED.store(false, Release);
                let mut out = lit_pad(id, len, c);
                let mut last = lit(id, len, c);
                (last[c + 2], last[c + 3]) = (0x80, 0x40);
                out.last = last;
                let by = |ms| By { want: if stiff { [None, Some(a)] } else { [None; 2] }, ..full(ms) };
                assert_eq!(sent(&mut out, 0, 50, by).len(), 1);
                assert_eq!(out.has, if stiff { [Some(FREE), Some(a)] } else { [None; 2] });
                let r = out.ending().expect("the colour back");
                assert!(ENDED.load(Acquire));
                assert_eq!(light_of(&r, c), Some([10, 20, 30]), "{len}");
                if stiff {
                    // The triggers let go, the motors stopped, as before.
                    assert_eq!((triggers(&r, c), r[c + 2], r[c + 3]), ([Some(FREE); 2], 0, 0), "{len}");
                } else {
                    assert_eq!((r[c] & 0x0F, r[c + 2], r[c + 3]), (0, 0x80, 0x40), "{len}: only the colour");
                }
                out.ended(true);
                assert_eq!((out.shown, out.blink), (Some([10, 20, 30]), None));
                assert_eq!(out.ending(), None, "once");
                assert_eq!(out.farewell(), None, "nothing left for the sending thread");
                // Nothing of ours after it, the pedal still full.
                assert!(sent(&mut out, 50, 1000, by).is_empty());
            }
        }
        ENDED.store(false, Release);
    }

    /// The end came while a report made before it was on its way: the sending thread
    /// sends the colour again after it.
    #[test]
    fn the_end_overtaken_is_sent_again() {
        let _one = serial();
        ENDED.store(false, Release);
        let mut out = lit_pad(2, 64, 1);
        assert_eq!(sent(&mut out, 0, 50, full).len(), 1);
        FLYING.fetch_add(1, AcqRel);
        assert!(out.ending().is_some());
        out.ended(true);
        FLYING.fetch_sub(1, AcqRel);
        assert_eq!(out.shown, Some([0; 3]), "not taken as put right");
        let r = out.last_word().expect("again");
        assert_eq!((r[1], r[2], light_of(&r, 1)), (0, 0x04, Some([10, 20, 30])), "only the colour");
        assert_eq!(out.last_word(), None, "once");
        // With our triggers on the pad: still only the colour, the triggers are not let go so late.
        ENDED.store(false, Release);
        let a = [0x21, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        let mut out = lit_pad(2, 64, 1);
        assert_eq!(sent(&mut out, 0, 50, |ms| By { want: [Some(a), None], ..full(ms) }).len(), 1);
        FLYING.fetch_add(1, AcqRel);
        assert!(out.ending().is_some());
        out.ended(true);
        FLYING.fetch_sub(1, AcqRel);
        let r = out.last_word().expect("again");
        assert_eq!((r[1], light_of(&r, 1)), (0, Some([10, 20, 30])));
        // Not sent at all (no lock for `leave`, or the write failed): the whole of it.
        for sent_it in [false, true] {
            ENDED.store(false, Release);
            let mut out = lit_pad(2, 64, 1);
            assert_eq!(sent(&mut out, 0, 50, |ms| By { want: [Some(a), None], ..full(ms) }).len(), 1);
            if sent_it {
                assert!(out.ending().is_some());
                out.ended(false);
            } else {
                // `leave` had no lock: ENDED alone.
                ENDED.store(true, Release);
            }
            let r = out.last_word().expect("the end's report");
            assert_eq!((triggers(&r, 1), light_of(&r, 1)), ([Some(FREE); 2], Some([10, 20, 30])), "{sent_it}");
            assert_eq!(out.last_word(), None);
        }
        ENDED.store(false, Release);
    }

    /// A new handle mid-blink (the layer's, or the pad plugged in again): the layer's
    /// colour comes back on it.
    #[test]
    fn a_new_handle_mid_blink_gets_the_colour_back() {
        let _one = serial();
        let mut out = lit_pad(2, 64, 1);
        assert_eq!(sent(&mut out, 0, 50, full).len(), 1);
        out.close();
        assert_eq!(out.blinking(&full(60)), None, "no handle: no blink");
        (out.own, out.layer, out.last) = (2, 2, blank(false, 64));
        let r = sent(&mut out, 100, 1000, |ms| let_go(full(ms)));
        assert_eq!(r.len(), 1);
        assert_eq!(light_of(&r[0].1, 1), Some([10, 20, 30]));
    }

    /// However the pedals go (pressed, let go, gas and brake in turn, every few ms), no
    /// two changes of the colour come closer than 200 ms: under 3 flashes a second.
    #[test]
    fn the_colour_never_changes_faster_than_the_least_gap() {
        let _one = serial();
        let mut seed = 0x2545_F491_u32;
        let mut rand = move |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % n
        };
        for _ in 0..20 {
            let mut out = lit_pad(2, 64, 1);
            let (mut shown, mut changes) = ([10, 20, 30], vec![]);
            let (mut pulls, mut level, mut ms) = ([0u8, 0u8], 2, 0u64);
            while ms < 20_000 {
                if rand(4) == 0 {
                    pulls = [[0, 0], [255, 0], [0, 255], [255, 255], [220, 0], [0, 220]][rand(6) as usize];
                }
                if rand(50) == 0 {
                    level = rand(3) as u8;
                }
                let base = full(ms);
                let by = By { now: feel::Now { pulls, ..base.now }, level, fresh: rand(20) != 0, ..base };
                let colour = out.blinking(&by).unwrap_or([10, 20, 30]);
                if colour != shown {
                    shown = colour;
                    changes.push(ms);
                }
                ms += 1 + u64::from(rand(9));
            }
            assert!(changes.len() > 20, "{}", changes.len());
            for w in changes.windows(2) {
                assert!(w[1] - w[0] >= 200, "{w:?}");
            }
        }
        // Held full, it blinks steadily: 2 a second at full gas.
        let mut out = lit_pad(2, 64, 1);
        let seq: Vec<_> = (0..1000).map(|ms| out.blinking(&full(ms))).collect();
        let flips: Vec<_> = (1..1000).filter(|&i| seq[i] != seq[i - 1]).collect();
        assert_eq!(flips, [250, 500, 750]);
    }

    #[test]
    fn our_own_report_carries_only_the_colour() {
        for (id, len, c) in SIZES {
            let mut last = blank(id == 0x31, len);
            (last[c], last[c + 1], last[c + 38], last[c + 41], last[c + 42], last[c + 43]) = (0xFF, 0xFF, 0x07, 0x02, 0x02, 0x1F);
            let r = with(last).again([FREE; 2], true, Some([1, 2, 3]));
            assert_eq!((r[c + 1], r[c + 38] & 3, &r[c + 44..c + 47]), (0x04, 0, &[1u8, 2, 3][..]), "{len}");
            if c == 3 {
                assert_eq!(r[74..78], crc32(&[&[0xA2], &r[..74]]).to_le_bytes());
            }
        }
    }

    /// Guns left to the layer: out of the car, with one in hand, the pad gets what the layer has
    /// set for it, by itself where the layer has nothing new to say, and its reports go through as
    /// they are.
    #[test]
    fn a_gun_has_what_the_layer_set_for_it() {
        use crate::trigger::{Options, Style, Trigger, encode, group};
        let _one = serial();
        let set_there = [encode(Trigger::Feedback { position: 2, strength: 2 }), encode(Trigger::Weapon { start: 3, end: 5, strength: 1 })];
        let o = Options { guns: false, ..Options::default() };
        let titles = |l2, r2| [Some(l2), Some(r2)];
        let gun = feel::Now { group: group::RIFLE, titles: titles(Trigger::MultiFeedback([1, 1, 1, 1, 1, 1, 1, 2, 2, 1]), Trigger::Weapon { start: 2, end: 6, strength: 3 }), ..feel::Now::default() };
        let car = feel::Now { in_vehicle: true, titles: titles(Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1]), Trigger::Off), ..gun };
        for (id, len, c) in SIZES {
            let by = |ms, now: feel::Now, o| By { now, want: feel::wanted(&now, Style::Enhanced, o), ..full(ms) };
            let mut out = lit_pad(id, len, c);
            let theirs = || { let mut r = lit(id, len, c); set(&mut r, c, set_there.map(Some)); r };
            let mut r = theirs();
            out.take(&mut r, c, &by(0, car, o));
            let pedals = triggers(&r, c);
            assert!((0..2).all(|i| pedals[i].is_some_and(|b| b != set_there[i])), "{len}: the car's stay the mod's");
            let back = (10..100).find_map(|ms| out.due(&by(ms, gun, o))).expect("sent by itself");
            assert_eq!(triggers(&back, c), set_there.map(Some), "{len}");
            assert!((100..200).all(|ms| out.due(&by(ms, gun, o)).is_none()), "{len}: once");
            let mut r = theirs();
            out.take(&mut r, c, &by(200, gun, o));
            assert_eq!(triggers(&r, c), set_there.map(Some), "{len}: goes through");
            // With the mod's own they are its own.
            let mut r = theirs();
            out.take(&mut r, c, &by(300, gun, Options::default()));
            assert!((0..2).all(|i| triggers(&r, c)[i] != Some(set_there[i])), "{len}");
        }
    }

    #[test]
    fn only_the_triggers_of_a_report_change() {
        let a = [0x21, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        for (id, len, c) in [(2u8, 64usize, 1usize), (2, 48, 1), (0x31, 78, 3), (0x31, 547, 3)] {
            let mut r: Vec<u8> = (0..len).map(|i| i as u8).collect();
            (r[0], r[c]) = (id, 0x03);
            let was = r.clone();
            assert_eq!((common(&r), triggers(&r, c)), (Some(c), [None; 2]));
            set(&mut r, c, [Some(a), None]);
            assert_eq!(triggers(&r, c), [Some(a), None]);
            for i in 0..len {
                let ours = i == c || (c + 21..c + 32).contains(&i) || (c == 3 && (74..78).contains(&i));
                assert!(ours || r[i] == was[i], "{i}");
            }
            if c == 3 {
                assert_eq!(r[74..78], crc32(&[&[0xA2], &r[..74]]).to_le_bytes());
            }
        }
        assert_eq!(crc32(&[b"1234", b"56789"]), 0xCBF4_3926);
        assert!(common(&[2; 32]).is_none() && common(&[0x31; 77]).is_none() && common(&[5; 64]).is_none() && common(&[]).is_none());
    }
}
