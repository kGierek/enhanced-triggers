//! Output to the controller. The layer keeps writing its own reports, in which this mod changes the trigger effects,
//! the light bar colour, the player lights and the fields that affect the haptics. When something has to change while
//! the layer sends nothing, a copy of its last report with the new values is sent.

use std::ffi::c_void;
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
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{CreateEventW, GetCurrentProcess, WaitForSingleObject};

use crate::feel::{self, Bytes, FREE};
use crate::light::{self, Pedal};
use crate::ride::{Kind, Phase};
use crate::loader::{import, redirect, talkers};
use crate::trigger;

const R2: u8 = 4;
const L2: u8 = 8;
/// Flag in the second flag byte of a report: it sets the player lights.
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

/// Offset of the part that USB and Bluetooth reports have in common. None: not a report with trigger effects.
fn common(r: &[u8]) -> Option<usize> {
    match (*r.first()?, r.len()) {
        (0x02, 33..=LONGEST) => Some(1),
        (0x31, 78..=LONGEST) => Some(3),
        _ => None,
    }
}

/// The effects of L2 and R2 in a report. None: the report does not set that trigger.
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

/// Updates the checksum of a Bluetooth report after a change.
fn seal(r: &mut [u8], c: usize) {
    if c == 3 {
        let crc = crc32(&[&[0xA2], &r[..74]]);
        r[74..78].copy_from_slice(&crc.to_le_bytes());
    }
}

/// The light bar colour that report `r` sets, if it sets one.
fn light_of(r: &[u8], c: usize) -> Option<[u8; 3]> {
    (r.len() >= c + 47 && r[c + 1] & 0x04 != 0).then(|| r[c + 44..c + 47].try_into().unwrap())
}

/// Sets the player lights in a report that is long enough to contain them. Their brightness ([`light::LEVEL`]) is set
/// only with `level`; the controller keeps it until it is set again.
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

/// Flags of the ordinary rumble in a report: in the first flag byte, and in the one at offset 38, which newer firmware
/// uses.
const RUMBLE: [u8; 2] = [0x03, 0x04];

/// Whether report `r` makes the controller play its ordinary rumble. It plays no haptics meanwhile.
fn rumbles(r: &[u8], c: usize) -> bool {
    r[c] & RUMBLE[0] != 0 || r.get(c + 38).is_some_and(|f| f & RUMBLE[1] != 0)
}

/// The strengths that report `r` sets for the heavy left motor and the light right one, 0 to 1.
fn motors(r: &[u8], c: usize) -> [f32; 2] {
    let newer = r.get(c + 38).is_some_and(|f| f & RUMBLE[1] != 0);
    if !newer && r[c] & 0x01 == 0 {
        return [0.0; 2];
    }
    [r[c + 3], r[c + 2]].map(|m| f32::from(m) / 255.0)
}

/// Removes the ordinary rumble from report `r`.
fn hush(r: &mut [u8], c: usize) {
    r[c] &= !RUMBLE[0];
    (r[c + 2], r[c + 3]) = (0, 0);
    if let Some(flags) = r.get_mut(c + 38) {
        *flags &= !RUMBLE[1];
    }
    seal(r, c);
}

/// Other fields of a report that mute or attenuate the haptic actuators: the flag in the second flag byte, the offset
/// of the field, and the bits of it that concern the haptics.
/// - Mute and power saving: power saving of the haptics and of the audio, mute of the haptics.
/// - Power reduction ([`POWER`]): the upper half; the lower half is for the trigger motors.
/// - The controller's own low-pass filter.
const QUIETS: [(u8, usize, u8); 3] = [(0x02, 9, 0x04 | 0x08 | 0x80), (0x40, 36, 0xF0), (0x20, 39, 0x01)];

/// Volume of the controller's speaker in a report: its flag in the first flag byte, its offset, and its maximum. Below
/// 0x3D the speaker is silent.
const SPEAKER: u8 = 0x20;
const LOUD: usize = 5;
const LOUDEST: u8 = 0x64;

/// Power reduction of the controller's motors in a report: its flag in the second flag byte, and its offset. The lower
/// half of that byte is for the trigger motors (0 to 7 eighths), the upper half for the actuators of the rumble and the
/// haptics.
const POWERS: u8 = 0x40;
const POWER: usize = 36;
/// The power reduction of the trigger motors is unknown, as a report that set it may not have reached the controller.
const UNSURE: u8 = !0;

fn put_speaker(r: &mut [u8], c: usize, loud: u8) {
    r[c] |= SPEAKER;
    r[c + LOUD] = loud;
    seal(r, c);
}

/// Replaces the light bar colour in a report that sets one; nothing else changes except the checksum.
fn put_light(r: &mut [u8], c: usize, rgb: [u8; 3]) {
    r[c + 44..c + 47].copy_from_slice(&rgb);
    seal(r, c);
}

/// Blinking of the light bar while a pedal is fully pressed or the engine is near its redline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Blink {
    pedal: Pedal,
    /// Whether it is in its dark half; and how dark that half is (see [`light::shade`]).
    dark: bool,
    level: u8,
    /// Its own colour, updated only when the halves change. None: it blinks in the colour that is shown without it.
    lit: Option<[u8; 3]>,
}

/// The state from which a report is generated, read once per report. Tests supply their own.
#[derive(Clone, Copy)]
struct By {
    at: Instant,
    now: feel::Now,
    /// The effects this mod requests for L2 and R2, regardless of whether the layer has released the triggers. None:
    /// left to the layer.
    want: [Option<Bytes>; 2],
    /// The zone of the speed limiter's notch, if R2 has a pedal with it (limiter.rs).
    limited: Option<u8>,
    /// The setting `full_pedal_light`; and the other mod that controls the light bar, if any.
    level: u8,
    owner: Option<&'static str>,
    /// The trigger positions have been read from the controller within the last 500 ms. Otherwise they are outdated,
    /// and the light bar does not blink for a pedal.
    fresh: bool,
    /// The engine's speed, for the light bar (`rpm_light`).
    rev: Option<light::Rev>,
    look: light::Look,
    /// The colour of the option that is selected in the menu: the light bar shows nothing else meanwhile.
    picked: Option<[u8; 3]>,
    /// In a boat or an aircraft: the light bar follows the throttle or acts as a beacon. The other settings are in
    /// `rev`.
    craft: Option<light::Craft>,
    /// The police, the flashlight, low health and the other states that watch.rs provides.
    seen: crate::watch::Seen,
    /// The light bar colour under water, if the player is there.
    water: Option<[u8; 3]>,
    /// The kinds of effect that L2 and R2 play according to the controller (see [`crate::pad::plays`]).
    plays: Option<[u8; 2]>,
    /// The player lights show the wanted stars or the fuel. Without any of it all of them are off, as the light of a player
    /// number would look like a star.
    starry: bool,
    /// The fuel that the player lights show; and the content of the tank for the gauge check, if they take part in it.
    fuel: Option<light::Fuel>,
    tank: Option<light::Fuel>,
    /// For how long the title has been loading (ms), if a light runs over the player lights meanwhile (loads.rs).
    loads: Option<u64>,
    /// The light bar has the colours of the engine speed (`rpm_light`), whether an engine runs or not.
    colours: bool,
    /// The player stands with the handbrake pulled; and the engine runs.
    hand: bool,
    runs: bool,
    /// Whether the lamps of the vehicle's turn signals are lit. None: none is on, or the light bar does not show them.
    signals: Option<bool>,
    /// The haptics play (haptics.rs) and include the rumble: none is requested from the controller then.
    haptics: bool,
    /// The controller's speaker has to be muted, as its audio output is open for the haptics.
    shut: bool,
}

/// The kind that the controller reports for `effect` (see [`crate::pad::plays`]). None: an effect that this mod does
/// not send, or one of the three rarely used modes, which the controller does not report.
fn kind_of(effect: &Bytes) -> Option<u8> {
    match effect[0] {
        0x05 => Some(0),
        0x21 => Some(1),
        0x25 => Some(2),
        0x26 => Some(3),
        _ => None,
    }
}

/// Whether the controller still plays this mod's effects, according to its own status (see [`Out::listen`]).
struct Word {
    /// When the effects were last sent.
    put: Option<Instant>,
    /// Whether the controller has confirmed them since, for L2 and R2.
    heard: [bool; 2],
    /// How often the status was correct, per trigger and kind of effect. It is used only after it has been correct
    /// twice.
    right: [[u8; 4]; 2],
    /// How often each effect was sent again without a confirmation since. After 20 times it is not repeated any more.
    vain: [u8; 2],
    /// The controller has lost an effect: it is sent again at once.
    gone: bool,
}

/// A value that equals no effect, so that the effect is due again.
const GONE: Bytes = [!0; 11];
/// How often a trigger has lost this mod's effect.
static LOST: AtomicU32 = AtomicU32::new(0);

impl By {
    /// Whether an effect of the title is passed on ([`feel::passed`]).
    fn passes(&self) -> bool {
        let own = feel::passed(&self.now);
        own.iter().zip(self.want).any(|(own, want)| own.is_some_and(|e| e != crate::trigger::Trigger::Off) && want.is_some_and(|b| b != FREE))
    }

    fn live(at: Instant) -> By {
        let now = crate::now();
        let now = feel::Now { tale: crate::magic::tell(at, &now), barrel: crate::barrel::tell(at, &now), ..now };
        let options = crate::settings::options();
        let want = feel::wanted(&now, crate::settings::style(), options);
        let enhanced = crate::settings::style() == crate::trigger::Style::Enhanced;
        crate::limiter::shifts(&now, &options, enhanced);
        let limited = crate::limiter::zone(&now, &options).filter(|_| enhanced);
        // With the recoil in the actuators enabled, each round of an automatic weapon pushes R2 back at the
        // controller's maximum strength.
        let want = if now.kick && now.rate.is_some() && crate::haptics::recoil::on() {
            [want[0], crate::haptics::recoil::throws(want[1], crate::trigger::kick(crate::trigger::r2_group(now.group, now.hash), now.shot).0)]
        } else {
            want
        };
        // The effect sequence counts as applied if R2 has its effect, or if it leaves R2 free and the pulses of a
        // reload play there.
        crate::magic::told(now.tale.on[1].is_some_and(|on| want[1] == Some(crate::trigger::encode(on)) || on == crate::trigger::Trigger::Off && now.knocks[1].is_some()));
        let engine = crate::telemetry::engine();
        let (flown, craft) = light::craft(&now, engine, crate::ride::speed_share(), crate::settings::craft_light(&now));
        let rev = light::rev(&now, engine, crate::settings::rpm_light()).or(flown);
        let seen = crate::watch::now();
        let look = crate::settings::light_look();
        // The water is darker the deeper the player dives.
        let water = crate::settings::water_light(&now, seen.under).map(|rgb| match (seen.depth, look.depth) {
            (Some(dm), Some(deepest)) => light::deep(rgb, f32::from(dm) / 10.0, deepest),
            _ => rgb,
        });
        let fuels = crate::settings::fuel_lights().is_some();
        By { at, now, want, limited, level: crate::settings::pedal_light(), owner: owner(), fresh: crate::pad::pulls_fresh(500), rev, look, picked: crate::settings::picked(), craft, seen, water, plays: crate::pad::plays(100).map(|p| p.map(|(kind, _)| kind)), starry: crate::settings::stars() || fuels, fuel: crate::gauge::shown(), tank: if fuels { crate::gauge::level() } else { None }, loads: if crate::settings::loading_light() { crate::loads::since() } else { None }, colours: crate::settings::rpm_light() >= 2, hand: crate::handbrake::lit(), runs: engine.as_ref().is_some_and(light::runs), signals: crate::fittings::signals().filter(|_| crate::settings::signal_light()), haptics: crate::haptics::plays(), shut: crate::haptics::shuts() }
    }
}

/// The gauge check: as an engine starts, the engine speed shown by the light bar runs once to the redline and back.
#[derive(Clone, Copy, Default)]
struct Check {
    /// While an engine is being started: since when it has been standing still, and whether that has lasted for [`STARTS`].
    still: Option<Instant>,
    real: bool,
    /// It has just started, since when, but another effect is shown; and when the check began.
    due: Option<Instant>,
    from: Option<Instant>,
}

/// Longest time for which the gauge check waits for another effect: later, it would no longer belong to the start.
const WAITS: Duration = Duration::from_millis(2500);
/// For how long the engine stands still at least while it is being started. A start is stated for a while for an engine that runs
/// already as well: for that of a motorcycle until the title has an effect for its brake, 0.6 s and more after the player has
/// mounted it.
const STARTS: Duration = Duration::from_millis(200);

struct Out {
    /// The layer's handle, and a handle of this mod to the same controller.
    layer: usize,
    own: usize,
    last: Vec<u8>,
    /// Handles that are no longer needed. They are closed only by the sending thread, or by [`close`] after its end, so
    /// that it never uses a closed one.
    old: Vec<usize>,
    /// The effects of L2 and R2 that the layer last requested, and those that the controller has.
    asked: [Bytes; 2],
    has: [Option<Bytes>; 2],
    /// Whether these include an effect of the title that is passed on unchanged.
    passes: bool,
    /// The brake is pressed: only then is the power of the trigger motors reduced for it with the speed limiter on.
    brakes: bool,
    /// The layer has released the triggers by itself (it ends, or is muted).
    muted: bool,
    /// Since when a change has been waiting to be sent (see [`Out::due`]).
    late: Option<Instant>,
    /// When the title requested a new effect. None after the layer's next report.
    news: Option<Instant>,
    word: Word,
    pid: u16,
    /// The layer has not written to the controller yet: it is known only from the layer's reads, or was opened by
    /// [`find`].
    silent: bool,
    /// A handle known only from the layer's reads that could not be written to; it is not used again.
    refused: usize,
    /// The light bar colour that the layer last set, and the one that the controller last received (`shown`). Both are
    /// kept when the handle changes, so that the layer's colour is restored on the new one.
    theirs: Option<[u8; 3]>,
    /// `theirs` is an assumption, the controller's default blue, as the layer has set no colour. This is usual with
    /// some layers.
    assumed: bool,
    /// The light bar has been taken over from the controller, which controls it by itself until a first report takes it
    /// over.
    set_up: bool,
    shown: Option<[u8; 3]>,
    /// The controller may not have the colour `shown` (a new handle, or a report that did not arrive): it is due again.
    redo: bool,
    blink: Option<Blink>,
    /// The engine speed whose colour is shown, and since when.
    tint: Option<(f32, Instant)>,
    /// In a vehicle without gears: whether the steady light near the redline is on, and since when.
    flat: Option<(bool, Instant)>,
    /// How dark the colour of the engine speed is because of the brake (0 to 1), and the time of that value; and while the ABS
    /// works, whether the colour flashes at the moment, and since when.
    brake: (f32, Option<Instant>),
    flashes: Option<(bool, Instant)>,
    check: Check,
    /// Since when the player lights show the fuel.
    fuelled: Option<Instant>,
    /// The colour that was shown as the engine of the player's car drowned (see [`light::drowns`]).
    drowned: Option<[u8; 3]>,
    /// The blinking of the light bar and of the stars while the police search for the player.
    hunt: Option<light::Hunt>,
    /// The clock of events ([`crate::watch::Seen::event_ms`]) at the start of `alert`.
    event: Option<u64>,
    /// The pedal that is fully pressed.
    full: Option<Pedal>,
    /// Travel of L2 and R2 as shown by the light bar, and its time; which of the two is shown, and since when. The
    /// beacon: its start, and the number of the current flash.
    throttle: ([f32; 2], Option<Instant>),
    side: (usize, Option<Instant>),
    beacon: Option<(Instant, u64)>,
    /// When an effect last changed the colour (see [`light::APART`]).
    changed: Option<Instant>,
    /// The effect that is shown instead of the driving effects, since when, and whether it is in its second half.
    alert: Option<(light::Alert, Instant, bool)>,
    /// The colour that was shown before it, and the one that was shown as it began (see [`light::Alert::colour`]).
    under: Option<[u8; 3]>,
    before: Option<[u8; 3]>,
    /// An effect is waiting to be shown (see [`light::APART`]), while the colour of the driving effects is still on.
    waits: bool,
    /// The metal detector's lamp is shown.
    mirrors: bool,
    /// The player lights: as the layer last set them (0: never), and this mod's while the controller has them. `stars`:
    /// the number of stars, whether the police have lost the player, and since when they have been shown like this.
    leds_theirs: u8,
    leds: Option<u8>,
    /// The brightness of the player lights has been set, or is not the maximum: from then on it is sent together with
    /// them.
    dims: bool,
    stars: Option<(u8, bool, Instant)>,
    /// The turn signals as shown at the moment: whether they are lit, and since when. None: none is on, or an effect of
    /// higher priority is shown.
    signal: Option<(bool, Instant)>,
    /// The colour last selected for the light bar, before the brightness setting is applied; and whether no effect was
    /// active then.
    chosen: Option<[u8; 3]>,
    idle: bool,
    /// The current colour of the light bar without an effect: the default colour, or None for the layer's own.
    bare: Option<[u8; 3]>,
    /// Share of the default colour that remains during a storm (see [`light::calm`]), and the time of this value.
    calm: (f32, Option<Instant>),
    /// Share of the water colour, and the last value of [`By::water`].
    wet: f32,
    water: [u8; 3],
    /// The flash limit, applied as the last step before sending (see [`light::Turns`]); and when the light bar last had
    /// a colour of this mod.
    turns: light::Turns,
    mine: Option<Instant>,
    /// The final report has been sent.
    bye: bool,
    /// The controller may be playing its ordinary rumble: its last report requested it, or is unknown.
    rumbling: bool,
    /// The layer's rumble was removed from the last report: it is due once the haptics end.
    hushed: bool,
    /// This mod has muted the controller's speaker; and the volume last set by the layer (None: never set).
    shut: bool,
    speaker: Option<u8>,
    /// The layer's last values of [`QUIETS`] (None: never set); and whether the controller has them without the bits
    /// that concern the haptics.
    quiets: [Option<u8>; 3],
    opened: bool,
    /// When a report was last sent while the haptics play.
    guarded: Option<Instant>,
    /// Power reduction of the trigger motors ([`POWER`]): in the last report to the controller, and as last requested
    /// by the layer. `others`: the upper half of that byte in the last report that set it.
    cut: u8,
    cut_theirs: u8,
    /// The haptics determine the power (haptics/power.rs), and their level depends on it.
    plans: bool,
    others: u8,
}

/// Time after a new effect of the title within which the layer writes its report (see [`Out::doubts`]).
const UNSEEN: Duration = Duration::from_millis(30);

/// Interval of this mod's own reports while the haptics play and none of the layer's reports is visible to it (the
/// layer writes without using the hooked imports). They end any ordinary rumble that the layer has requested, during
/// which the controller plays no haptics.
const GUARD: Duration = Duration::from_millis(20);

impl Out {
    const fn new() -> Out {
        Out {
            layer: 0,
            own: 0,
            last: Vec::new(),
            old: Vec::new(),
            asked: [FREE; 2],
            has: [None; 2],
            passes: false,
            brakes: false,
            muted: false,
            late: None,
            news: None,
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
            brake: (0.0, None),
            flashes: None,
            check: Check { still: None, real: false, due: None, from: None },
            fuelled: None,
            drowned: None,
            hunt: None,
            event: None,
            full: None,
            throttle: ([0.0; 2], None),
            side: (1, None),
            beacon: None,
            changed: None,
            alert: None,
            under: None,
            before: None,
            waits: false,
            mirrors: false,
            leds_theirs: 0,
            dims: false,
            leds: None,
            stars: None,
            signal: None,
            chosen: None,
            idle: false,
            bare: None,
            calm: (1.0, None),
            wet: 0.0,
            water: [0; 3],
            turns: light::Turns::NEW,
            mine: None,
            bye: false,
            rumbling: true,
            hushed: false,
            shut: false,
            speaker: None,
            quiets: [None; 3],
            opened: false,
            guarded: None,
            cut: 0,
            cut_theirs: 0,
            plans: false,
            others: 0,
        }
    }
}

static OUT: Mutex<Out> = Mutex::new(Out::new());
/// The program ends, or the mod is unloaded: nothing is changed or sent any more. Set with the lock held, if it can be
/// acquired, so that no report created before is sent after the final one.
static ENDED: AtomicBool = AtomicBool::new(false);
/// Number of reports that were created with the lock held and are still on their way: this mod's until their write has
/// been issued, the layer's synchronous ones until it has returned. While there are any, they may arrive after the
/// final report; the sending thread then sends what is due again before it ends (see [`Out::last_word`]).
static FLYING: AtomicU32 = AtomicU32::new(0);
static CHANGED: AtomicBool = AtomicBool::new(false);
/// For the log: the number of changed reports of the layer, and of reports sent by this mod.
static COUNTS: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
/// For the log line every 30 s: how often the layer released both triggers by itself while the title requested an
/// effect, so that this mod's effects were suspended.
static MUTES: AtomicU32 = AtomicU32::new(0);
/// Another mod that controls the light bar: 0 none, 1 DualSense PS5, 2 DualSense+. The sending thread checks for them
/// once a second.
static OWNER: AtomicU8 = AtomicU8::new(0);
/// Messages that are logged only once, as bits: 1 the layer's first colour, 2 no colour from the layer yet, 4 another
/// mod controls the light bar, 8 the layer's colour is black, 16 the light bar follows the engine speed.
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

/// Determines which other mod controls the light bar at the moment (see [`OWNER`]).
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

/// The lock, if it can be acquired within about 1 ms: for the script thread, which must not wait, and for the end of
/// the program, where a thread may have been terminated while holding it.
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

/// Called when the title has requested a new effect for a trigger.
pub(crate) fn title_changed() {
    CHANGED.store(true, Release);
}

/// For how long the full power is requested by an effect that half of it cannot give (ms). It is there about 50 ms after the request, so a gear
/// change requests it with its first phase, in which the trigger is released.
const PULSE: u32 = 120;

impl Out {
    /// The effects requested for the triggers (None: the layer's own, also while the layer has released the triggers);
    /// and the power reduction of the trigger motors for which they are computed.
    fn wanted(&mut self, by: &By) -> ([Option<Bytes>; 2], u8) {
        if CHANGED.swap(false, AcqRel) {
            (self.muted, self.news) = (false, Some(by.at));
        }
        feel::note(&by.now, by.want, self.muted);
        let theirs = self.muted || by.want == [None; 2];
        // An effect that is passed on unchanged keeps the full power of the motors.
        let can = !theirs && self.can_cut() && !by.passes();
        // A change of the power moves the trigger under a finger that rests on the notch of the speed limiter. With a notch on R2, that trigger alone
        // determines the power while the brake is not pressed, which counts as released again at half of its position.
        self.brakes = by.now.pulls[0] >= if self.brakes { crate::limiter::PRESSED / 2 } else { crate::limiter::PRESSED };
        let alone = by.limited.is_some() && !self.brakes;
        let counts = if alone { [Some(FREE), by.want[1]] } else { by.want };
        // The actuators in the grips lose power together with these motors. In a vehicle, where light resistances are the
        // rule, the haptics therefore determine when the power changes.
        let needs = if can { trigger::needs(counts) } else { trigger::Needs::Full };
        let lets_go = |slot: usize| by.want[slot] == Some(FREE);
        let shifts = matches!(by.now.shift, Some((crate::ride::Phase::Release, _))) && (lets_go(1) || !alone && lets_go(0));
        if can && by.now.in_vehicle && (needs == trigger::Needs::Full || shifts) {
            // The plan changes the power for lasting effects only: a short, strong pulse requests it.
            crate::haptics::power::full(PULSE);
        }
        let needs = if by.limited.is_some() && needs == trigger::Needs::Any { trigger::Needs::Full } else { needs };
        // The plan also applies to effects that need the full power, and while there are none: the haptics are amplified until
        // they have changed it.
        let half = crate::haptics::power::plan(by.now.in_vehicle.then_some(needs), by.limited.is_some()).filter(|_| self.can_cut());
        self.plans = half.is_some();
        let is = if theirs {
            ([None; 2], if half == Some(true) { trigger::HALF } else { self.cut_theirs })
        } else {
            trigger::powered(by.want, half.unwrap_or(needs == trigger::Needs::Half))
        };
        crate::limiter::note(&by.now, by.limited, (is.0[1], is.1));
        is
    }

    /// Whether the layer's reports are long enough to contain [`POWER`].
    fn can_cut(&self) -> bool {
        common(&self.last).is_some_and(|c| self.last.len() > c + POWER)
    }

    /// Last change to a report `r` that is about to be sent: sets the power reduction of the trigger motors to `cut`,
    /// for which the effects are computed, regardless of the layer's value. The other half of that byte keeps its last
    /// value.
    fn cut_in(&mut self, r: &mut [u8], c: usize, cut: u8) {
        if r.len() <= c + POWER {
            return;
        }
        let told = r[c + 1] & POWERS != 0;
        if told {
            self.others = r[c + POWER] & 0xF0;
        }
        if self.cut != cut || told && r[c + POWER] & 0x0F != cut {
            r[c + 1] |= POWERS;
            r[c + POWER] = self.others | cut;
            seal(r, c);
            static SAID: AtomicBool = AtomicBool::new(false);
            if cut != self.cut_theirs && !SAID.swap(true, Relaxed) {
                tracing::info!("pad: trigger motors {}% weaker than full, the launcher has {}%: for the present effects", u32::from(cut) * 25 / 2, u32::from(self.cut_theirs) * 25 / 2);
            }
        }
        self.cut = cut;
    }

    /// Changes a report `r` of the layer to the one that is sent in its place.
    fn take(&mut self, r: &mut [u8], c: usize, by: &By) {
        let layer = triggers(r, c);
        // Both triggers are released although the title still requests an effect.
        let now = &by.now;
        let title = now.titles.iter().flatten().any(|t| *t != crate::trigger::Trigger::Off);
        CHANGED.store(false, Release);
        self.news = None;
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
        for (theirs, (flag, at, _)) in self.quiets.iter_mut().zip(QUIETS) {
            if r[c + 1] & flag != 0 {
                *theirs = r.get(c + at).copied();
            }
        }
        if r[c + 1] & POWERS != 0 && r.len() > c + POWER {
            self.cut_theirs = r[c + POWER] & 0x0F;
        }
        let (want, cut) = self.wanted(by);
        let to = std::array::from_fn(|i| match want[i] {
            Some(b) => Some(b),
            // Restores the layer's own effect if the controller has a different one, i.e. one of this mod.
            None => (layer[i].is_none() && self.has[i].is_some_and(|h| h != self.asked[i])).then_some(self.asked[i]),
        });
        if to != [None; 2] {
            set(r, c, to);
            COUNTS[0].fetch_add(1, Relaxed);
        }
        for i in 0..2 {
            self.has[i] = to[i].or(layer[i]).or(self.has[i]);
        }
        self.passes = by.passes();
        if to != [None; 2] || layer != [None; 2] {
            (self.word.put, self.word.heard, self.word.gone) = (Some(by.at), [false; 2], false);
        }
        // The layer's colour is stored first, as the blinking uses it.
        if let Some(rgb) = light_of(r, c) {
            self.note(rgb);
        }
        let blink = self.blinking(by);
        self.light_in(r, c, blink, by.at);
        let (lights, level) = if r.len() >= c + 47 { (r[c + 1] & LEDS != 0, r[c + 38] & 0x01 != 0) } else { (false, false) };
        // Values above 2 are not a brightness.
        if level && r[c + 42] < 3 {
            self.leds_theirs = self.leds_theirs & 0x3F | r[c + 42] << light::LEVEL;
            // Some layers do not use the full brightness: the stars are then sent with a brightness of their own.
            self.dims |= r[c + 42] != 0;
        }
        if lights {
            self.leds_theirs = self.leds_theirs & !0x3F | r[c + 43] & 0x3F;
        }
        // A report that sets only the brightness would change that of this mod's lights, so they are sent with it.
        if lights || level && self.dims && self.leds.is_some() {
            self.leds = self.starry(by);
            // Without lights of this mod: the layer's own, together with their brightness, which this report may not
            // contain.
            if let Some(leds) = self.leds.or(self.dims.then_some(self.leds_theirs)) {
                put_leds(r, c, leds, self.dims);
            }
        }
        self.haptics_in(r, c, by);
        self.cut_in(r, c, cut);
    }

    /// Adapts a report `r` to the haptics just before it is sent. While they play, the ordinary rumble and everything
    /// else that mutes or attenuates them is removed. The speaker is muted while that is necessary, and restored
    /// afterwards.
    fn haptics_in(&mut self, r: &mut [u8], c: usize, by: &By) {
        self.hushed = by.haptics && rumbles(r, c);
        if self.hushed {
            hush(r, c);
        }
        self.put_quiets(r, c, by.haptics);
        self.opened = by.haptics;
        self.guarded = by.haptics.then_some(by.at);
        if by.haptics && self.silent {
            static GUARDS: AtomicU32 = AtomicU32::new(0);
            if GUARDS.fetch_add(1, Relaxed) == 100 {
                tracing::info!("pad: no report of the launcher has been detected yet: the mod sends one every {} ms, so that no rumble mutes the haptics", GUARD.as_millis());
            }
        }
        self.rumbling = rumbles(r, c);
        if by.shut && (!self.shut || r[c] & SPEAKER != 0) {
            put_speaker(r, c, 0);
        } else if self.shut && !by.shut && r[c] & SPEAKER == 0 {
            put_speaker(r, c, self.speaker.unwrap_or(LOUDEST));
        }
        self.shut = by.shut;
    }

    /// Whether the values of [`QUIETS`] have to be sent because the haptics have started or ended.
    fn quiets_due(&self, haptics: bool) -> bool {
        self.opened != haptics && self.quiets.iter().zip(QUIETS).any(|(theirs, (_, _, part))| theirs.is_some_and(|q| q & part != 0))
    }

    /// Writes the layer's values of [`QUIETS`] into report `r`, if it sets them itself or if it is the first one since
    /// the haptics started or ended: without the bits that concern the haptics while they play, and unchanged
    /// afterwards.
    fn put_quiets(&self, r: &mut [u8], c: usize, haptics: bool) {
        for (theirs, (flag, at, part)) in self.quiets.into_iter().zip(QUIETS) {
            let Some(theirs) = theirs.filter(|q| q & part != 0 && r.len() > c + at) else { continue };
            if r[c + 1] & flag == 0 && self.opened == haptics {
                continue;
            }
            r[c + 1] |= flag;
            r[c + at] = if haptics { theirs & !part } else { theirs };
            seal(r, c);
            static SAID: AtomicBool = AtomicBool::new(false);
            if haptics && !SAID.swap(true, Relaxed) {
                tracing::info!("pad: the launcher's reports mute or weaken the haptics ({flag:#04x}: {theirs:#04x}): not while the mod's haptics play");
            }
        }
    }

    /// Whether a report is due for the haptics: to end the rumble when they start, or to restore the layer's when they
    /// end; and likewise for [`QUIETS`] and the speaker. While they play and the layer's own reports are not visible,
    /// one is due every [`GUARD`].
    fn haptics_due(&self, by: &By) -> bool {
        let Some(c) = common(&self.last) else { return false };
        let guard = self.silent && self.guarded.is_none_or(|at| by.at.saturating_duration_since(at) >= GUARD);
        by.shut != self.shut || self.quiets_due(by.haptics) || if by.haptics { self.rumbling || guard } else { self.hushed && motors(&self.last, c) != [0.0; 2] }
    }

    /// The player lights for the state `by`. None: the layer's own.
    fn starry(&mut self, by: &By) -> Option<u8> {
        let seen = by.seen;
        let ours = self.own != 0 && by.owner.is_none();
        // Not where the layer's own player lights are not known, as they could not be restored, unless this mod sets them anyway.
        if let Some(leds) = by.loads.filter(|_| ours && (by.starry || self.leds_theirs != 0)).and_then(light::runner) {
            (self.stars, self.fuelled, self.dims) = (None, None, true);
            return Some(leds);
        }
        if !ours || by.now.paused || seen.stars == 0 {
            self.stars = None;
            let fuel = if ours && !by.now.paused { self.fuel(by) } else { None };
            return fuel.or((ours && by.starry).then_some(light::AT_ONCE));
        }
        self.fuelled = None;
        let since = match self.stars {
            Some((n, lost, since)) if (n, lost) == (seen.stars, seen.lost) => since,
            _ => by.at,
        };
        self.stars = Some((seen.stars, seen.lost, since));
        // The controller keeps a brightness until another one is set, even one that was set by a game that crashed.
        self.dims = true;
        // While the police search, the stars blink together with the light bar.
        let dark = self.hunts(by).filter(|_| seen.lost).map(|hunt| hunt.second);
        Some(light::stars(seen.stars, dark, by.at.saturating_duration_since(since)) | seen.dim << light::LEVEL)
    }

    /// The player lights as the fuel gauge, and during the gauge check. None: there is nothing to show.
    fn fuel(&mut self, by: &By) -> Option<u8> {
        // As for the stars: the brightness is stated, in case another program has reduced it.
        if let Some((ms, tank)) = self.checked(by.at).zip(by.tank) {
            (self.dims, self.fuelled) = (true, None);
            return Some(light::gauge(light::drops(ms, tank.lit())));
        }
        let Some(fuel) = by.fuel else {
            self.fuelled = None;
            return None;
        };
        self.dims = true;
        let since = *self.fuelled.get_or_insert(by.at);
        Some(fuel.lights(by.at.saturating_duration_since(since)))
    }

    /// Time since the gauge check began (ms), while it goes on.
    fn checked(&self, at: Instant) -> Option<u64> {
        let ms = at.saturating_duration_since(self.check.from?).as_millis() as u64;
        light::swept(ms).map(|_| ms)
    }

    /// Watches the start of an engine for the gauge check: it is due as soon as the engine of a car or a motorcycle has started
    /// while the player sits in it. An engine that is running already has no start.
    fn starts(&mut self, by: &By) {
        let now = &by.now;
        let there = by.look.gauges && now.in_vehicle && !now.paused && !now.jetski && matches!(now.kind, Kind::Other | Kind::Motorcycle);
        let starting = there && now.starting.is_some();
        self.check.still = if starting && !by.runs { self.check.still.or(Some(by.at)) } else { None };
        let real = self.check.real || self.check.still.is_some_and(|since| by.at.saturating_duration_since(since) >= STARTS);
        if !there || starting {
            (self.check.due, self.check.from) = (None, None);
        } else if self.check.real {
            (self.check.due, self.check.from) = (Some(by.at), None);
        }
        self.check.real = starting && real;
        self.check.due = self.check.due.filter(|due| by.at.saturating_duration_since(*due) < WAITS);
        self.check.from = self.check.from.filter(|_| self.checked(by.at).is_some());
    }

    /// The common clock of the light bar and the stars while the police search for the player.
    fn hunts(&mut self, by: &By) -> Option<light::Hunt> {
        let apart = by.seen.apart.filter(|_| by.look.edge.is_some());
        let searches = by.seen.lost || by.seen.police == crate::watch::Police::Search;
        self.hunt = searches.then(|| self.hunt.map_or(light::Hunt::new(apart, by.at), |hunt| hunt.at(by.at, apart)));
        self.hunt
    }

    /// Brightness of the colour of the engine speed while the player brakes (percent). None: a flash of the ABS.
    fn braked(&mut self, by: &By) -> Option<u8> {
        let passed = self.brake.1.map_or(0.0, |at| by.at.saturating_duration_since(at).as_secs_f32());
        let Some(how) = by.look.braking else {
            (self.brake, self.flashes) = ((0.0, None), None);
            return Some(100);
        };
        let pressed = if by.fresh { light::brakes(&by.now) } else { None };
        let abs = how.flashes && by.now.abs && pressed.is_some();
        self.brake = (if abs { 1.0 } else { light::braked(self.brake.0, pressed.unwrap_or(0.0), passed) }, Some(by.at));
        // A phase that has begun lasts to its end.
        self.flashes = match self.flashes {
            Some((lit, from)) if by.at.saturating_duration_since(from) < light::FLASHES => Some((lit, from)),
            was if abs => Some((was.is_none_or(|(lit, _)| !lit), by.at)),
            _ => None,
        };
        match self.flashes {
            Some((true, _)) => None,
            _ => Some((100.0 - f32::from(100 - light::BRAKED_TO) * self.brake.0).round() as u8),
        }
    }

    /// The player lights that a report of this mod has to set (see [`Out::light_due`]).
    fn leds_due(&self, ours: Option<u8>) -> Option<u8> {
        match ours {
            Some(leds) => (self.leds != Some(leds)).then_some(leds),
            None => self.leds.map(|_| self.leds_theirs),
        }
    }

    /// Stores the light bar colour set by the layer.
    fn note(&mut self, rgb: [u8; 3]) {
        if (self.theirs.is_none() || self.assumed) && say_once(1) {
            tracing::info!("light bar: the layer's colour is {}, {}, {}", rgb[0], rgb[1], rgb[2]);
        }
        (self.theirs, self.assumed) = (Some(rgb), false);
    }

    /// The light bar colour for the state `by` (None: the layer's own): that of the first active effect in the
    /// configured order, at the configured brightness.
    fn blinking(&mut self, by: &By) -> Option<[u8; 3]> {
        let ours = self.own != 0 && by.owner.is_none();
        let base = self.base(by, ours);
        self.bare = base;
        if self.idle {
            // An effect that starts now begins from the current default colour: a flash of lightning fades to the
            // darkness during the storm, not to the colour before it.
            self.chosen = base;
        }
        let effect = self.choose(by);
        // The effect after a colour from the menu does not begin from that colour either.
        self.idle = effect.is_none() || by.picked.is_some();
        self.chosen = effect.or(base);
        let dimmed = ours && by.look.bright < 100;
        if dimmed && self.theirs.is_none() {
            (self.theirs, self.assumed) = (Some(light::DEFAULT), true);
        }
        // The brightness is applied only to the output: all stored colours are at full brightness.
        let out = match self.chosen.or(self.theirs.filter(|_| dimmed)) {
            Some(rgb) if dimmed => Some(light::dim(rgb, by.look.bright)),
            _ => self.chosen,
        };
        if !ours || self.mine.is_none_or(|t| by.at.saturating_duration_since(t) > Duration::from_secs(1)) {
            // The layer's own colours are not limited, however fast they flash.
            self.turns = light::Turns::none(self.shown.or(self.theirs));
            if !ours || out.is_none() {
                return out;
            }
        }
        self.mine = out.map(|_| by.at).or(self.mine);
        if self.mirrors && by.look.exact {
            // As configured, the lamp is not limited. The count of flashes starts anew after it.
            self.turns = light::Turns::none(out.or(self.shown));
            return out;
        }
        // A change that would flash too fast is delayed, whatever its source.
        match out.or(self.theirs) {
            Some(rgb) if self.turns.then(rgb, by.at).is_none() => self.shown,
            _ => out,
        }
    }

    /// Notes that the controller receives this colour.
    fn show(&mut self, rgb: [u8; 3], at: Instant) {
        self.turns = self.turns.then(rgb, at).unwrap_or(self.turns);
        self.shown = Some(rgb);
    }

    /// The light bar without an effect: the default colour, None where it is the layer's own; and the water colour while the player is
    /// under water. During a storm it goes dark, if that is enabled, and returns after it; a storm has no effect under water.
    fn base(&mut self, by: &By, ours: bool) -> Option<[u8; 3]> {
        let passed = self.calm.1.map_or(0.0, |t| by.at.saturating_duration_since(t).as_secs_f32());
        let calm = light::calm(self.calm.0, passed, by.seen.storm, by.seen.bolt.is_some());
        self.calm = (calm, Some(by.at));
        self.wet = light::soaked(self.wet, passed, by.water.is_some());
        self.water = by.water.unwrap_or(self.water);
        let base = by.look.base.filter(|_| ours);
        // In steps of 1/16, as each step needs a report of its own.
        let [calm, wet] = [calm, self.wet].map(|v| (v * 16.0).round() / 16.0);
        let as_it_is = !ours || calm >= 1.0 && wet <= 0.0;
        if (base.is_some() || !as_it_is) && self.theirs.is_none() {
            // The colour to restore when the setting is disabled or the mod is unloaded.
            (self.theirs, self.assumed) = (Some(light::DEFAULT), true);
        }
        if as_it_is {
            return base;
        }
        let land = base.or(self.theirs).unwrap_or([0; 3]).map(|v| f32::from(v) * calm);
        Some(light::mix(land, self.water.map(f32::from), wet))
    }

    fn choose(&mut self, by: &By) -> Option<[u8; 3]> {
        self.starts(by);
        let signal = self.signal.take();
        if let Some(rgb) = by.picked.filter(|_| self.own != 0 && by.owner.is_none()) {
            self.mirrors = false;
            self.alone();
            return Some(rgb);
        }
        let alerts = self.own != 0 && by.owner.is_none() && !by.now.paused;
        // Under water the light bar has the water colour without an effect (see [`Out::base`]): effects that come after it
        // in the order are not shown.
        let order = by.look.order.split(|e| by.water.is_some() && *e == light::Effect::Water).next().unwrap_or(&[]);
        let drive = order.iter().position(|e| *e == light::Effect::Drive);
        let first = |of: &[light::Effect]| if alerts { of.iter().find_map(|e| light::Alert::of(*e, by.seen)) } else { None };
        let (before, after) = order.split_at(drive.unwrap_or(order.len()));
        // The turn signals have the priority of the driving effects, but only the flashlight, the flame of a molotov cocktail
        // and holding hands come after them, whatever the order.
        let last = |e: &light::Effect| matches!(e, light::Effect::Torch | light::Effect::Flame);
        let rests = alerts && after.iter().all(|e| last(e) || first(&[*e]).is_none());
        let signals = by.signals.filter(|_| rests && drive.is_some());
        // The headlights of an oncoming vehicle: as the turn signals, but ahead of all driving effects.
        let beams = by.seen.beams.filter(|_| rests).map(|(n, _, bright)| light::Alert::Beams(n, bright));
        let (before, after) = (first(before), first(after));
        // The metal detector's lamp is mirrored without delay, ahead of every effect except death and a flashbang.
        self.mirrors = false;
        if let Some(lamp) = by.seen.lamp.filter(|_| alerts && !by.seen.dead && by.seen.dazed.is_none() && by.seen.shock.is_none()) {
            return Some(self.mirror(lamp));
        }
        // The flash of a flashbang and a stun take precedence over the whole order, except for the player's death.
        let shock = by.seen.shock.map(|(n, _, over)| light::Alert::Shock(n, over));
        let before = by.seen.dazed.map(light::Alert::Dazed).or(shock).filter(|_| alerts && !by.seen.dead).or(before).or(beams);
        // Holding hands has the lowest priority: every other effect takes precedence.
        let after = after.or(by.seen.hands.filter(|_| alerts).map(|(_, over)| light::Alert::Hands(over)));
        if let Some(a) = before {
            return Some(self.alarm(by, a));
        }
        // The next effect waits until the current colour has been shown for the minimum time.
        if (self.alert.is_some() || self.waits) && self.own != 0 && !self.may(by.at) {
            self.signal = signal.filter(|_| signals.is_some());
            return after.map(|a| self.alarm(by, a)).or(self.chosen);
        }
        let waited = std::mem::take(&mut self.waits);
        if after.is_none() && (self.alert.take().is_some() || waited) {
            self.changed = Some(by.at);
        }
        if drive.is_none() {
            (self.blink, self.tint, self.beacon) = (None, None, None);
        } else {
            let drives = self.driving(by);
            if let Some(rgb) = self.signal(by, signals, signal).or(drives) {
                if self.alert.take().is_some() {
                    self.changed = Some(by.at);
                }
                return Some(rgb);
            }
        }
        after.map(|a| self.alarm(by, a))
    }

    /// The colour for the hazard lights `now`, after `was` (see [`Out::signal`]): amber while the lamps are lit, dark between
    /// the flashes. None: they are off. The shift light and the blinking for a pedal take precedence. Two changes are at
    /// least [`light::QUICK`] apart.
    fn signal(&mut self, by: &By, now: Option<bool>, was: Option<(bool, Instant)>) -> Option<[u8; 3]> {
        let lit = now.filter(|_| self.blink.is_none() && !self.flat.is_some_and(|f| f.0))?;
        let (lit, since) = match was {
            Some((was, at)) if was == lit || by.at.saturating_duration_since(at) < Duration::from_millis(light::QUICK) => (was, at),
            _ => (lit, by.at),
        };
        self.signal = Some((lit, since));
        if self.theirs.is_none() {
            // The colour to restore afterwards.
            (self.theirs, self.assumed) = (Some(light::DEFAULT), true);
        }
        Some(if lit { light::AMBER } else { [0; 3] })
    }

    /// The colour of the metal detector's lamp.
    fn mirror(&mut self, lamp: crate::detector::Lamp) -> [u8; 3] {
        self.mirrors = true;
        self.alone();
        lamp.colour()
    }

    /// A colour that is no effect of the order takes the light bar: every effect ends here and starts anew afterwards.
    fn alone(&mut self) {
        (self.blink, self.tint, self.beacon, self.alert) = (None, None, None, None);
        self.waits = false;
        self.restored();
    }

    /// Whether the colour may change again (see [`light::APART`]).
    fn may(&self, at: Instant) -> bool {
        self.changed.is_none_or(|t| at.saturating_duration_since(t) >= light::APART)
    }

    /// Shows the effect `a` and returns its colour; or the current colour while `a` has to wait (see [`light::APART`]).
    fn alarm(&mut self, by: &By, a: light::Alert) -> [u8; 3] {
        // An alert that fades out gradually fades to what follows it. What was shown before may be the engine
        // colour of a car the player is no longer in, or the other character's colour, which persists.
        let next = (a.over() > 0 && self.alert.is_none_or(|(was, ..)| was != a)).then(|| self.driving(by).or(self.bare));
        // The state of the search as it is shown: a new distance applies from the next half period on.
        let hunt = if matches!(a, light::Alert::Search(_)) { self.hunts(by) } else { None };
        let a = hunt.map_or(a, |hunt| light::Alert::Search(hunt.apart));
        // The driving effects end here and start anew afterwards.
        (self.blink, self.tint, self.beacon) = (None, None, None);
        if self.theirs.is_none() {
            // The colour to restore afterwards.
            (self.theirs, self.assumed) = (Some(light::DEFAULT), true);
        }
        let (since, second) = match self.alert {
            Some((was, since, _)) if was.is(a) && hunt.is_some() => (since, hunt.is_some_and(|hunt| hunt.second)),
            Some((was, since, second)) if was.is(a) => {
                let turn = a.half().is_some_and(|half| self.changed.is_none_or(|t| by.at.saturating_duration_since(t) >= half));
                (since, second != turn)
            }
            // Another effect waits until the current colour has been shown for the minimum time. The flash of headlights would be
            // over by then; beams.rs and the flash limit keep these apart.
            _ if !self.may(by.at) && !matches!(a, light::Alert::Beams(..)) => {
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
                self.before = self.chosen.or(self.theirs);
                // After several flashes of lightning or several short flashes in a row, the colour before the first one
                // is restored.
                if !matches!((was, a), (Some((light::Alert::Bolt(..), ..)), light::Alert::Bolt(..)) | (Some((light::Alert::Flash(..), ..)), light::Alert::Flash(..))) {
                    self.under = self.chosen.or(self.theirs);
                }
                self.event = by.seen.event_ms;
                if hunt.is_some() {
                    // The stars start anew together with the light bar.
                    self.hunt = hunt.map(|hunt| light::Hunt::new(hunt.apart, by.at));
                }
                (by.at, false)
            }
        };
        self.waits = false;
        if let Some(next) = next {
            self.under = next.or(self.theirs);
        }
        if self.alert.is_none_or(|(was, _, half)| a.steps(was) || half != second) {
            self.changed = Some(by.at);
        }
        self.alert = Some((a, since, second));
        if a == light::Alert::Weak {
            let shown = by.at.saturating_duration_since(since);
            let calm = light::calms(by.seen.hurt.unwrap_or(u64::MAX).min(shown.as_millis() as u64));
            let rgb = by.seen.beat.map_or_else(|| a.colour(&by.look, second, shown, [[0; 3]; 2]), |(ms, every)| light::throb(by.look.weak, Duration::from_millis(ms), every));
            return rgb.map(|v| (f32::from(v) * calm).round() as u8);
        }
        // The heartbeats are synchronized with R2 (holding hands) or with the actuators (death, adrenaline), not with
        // the start of the effect on the light bar; the flame begins when the rag is lit, and the shock with the stun. Short
        // flashes are timed by the game's time.
        let since = match a {
            light::Alert::Shock(..) => by.seen.shock.map(|(_, ms, _)| ms),
            light::Alert::Beams(..) => by.seen.beams.map(|(_, ms, _)| ms),
            light::Alert::Flash(..) => by.seen.event_ms.zip(self.event).map(|(now, from)| now.saturating_sub(from)),
            light::Alert::Hands(_) => by.seen.hands.map(|(ms, _)| ms),
            light::Alert::Flame(..) => by.seen.flame.map(|(_, ms, _)| ms),
            light::Alert::Death => by.seen.dying,
            light::Alert::Air(_) => by.seen.air.map(|(ms, _)| ms),
            // Steady colour while there is no heartbeat.
            light::Alert::Adrenaline => Some(by.seen.adrenaline_ms.unwrap_or(u64::MAX)),
            _ => None,
        }
        .map_or_else(|| by.at.saturating_duration_since(since), Duration::from_millis);
        // The colour of the water changes with the depth meanwhile.
        let under = if matches!(a, light::Alert::Air(_)) { self.bare.or(self.theirs) } else { self.under };
        a.colour(&by.look, second, since, [self.before, under].map(|rgb| rgb.unwrap_or([0; 3])))
    }

    /// In a boat or an aircraft: the colours of the throttle over the colour without an effect, or the beacon.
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
                // The minimum time until the next effect counts from this flash.
                self.changed = Some(by.at);
            }
            self.beacon = Some((since, now));
            return Some(light::beacon(by.look.beacon, under, ms));
        }
        let pulls = if by.fresh { by.now.pulls } else { [0; 2] };
        let (was, at) = self.throttle;
        let pulled = light::pulled(was, pulls, at.map_or(0.0, |t| by.at.saturating_duration_since(t).as_secs_f32()));
        self.throttle = (pulled, Some(by.at));
        // The trigger with the longer travel is shown. The change between the two is limited, so that the colours do
        // not flicker when they are pulled in quick alternation.
        let side = usize::from(pulls[1] > pulls[0]);
        if pulls[0] != pulls[1] && side != self.side.0 && self.side.1.is_none_or(|t| by.at.saturating_duration_since(t) >= light::SIDES) {
            self.side = (side, Some(by.at));
        }
        light::throttle(pulled, self.side.0, by.look.throttle, under)
    }

    /// The engine of the player's car has drowned `ms` ago: its last colour turns into that of the water and goes out.
    fn drowns(&mut self, by: &By, ms: u64) -> [u8; 3] {
        /// Each step of the colour needs a report of its own (ms).
        const STEPS: u64 = 40;
        self.restored();
        let from = *self.drowned.get_or_insert(self.chosen.or(self.theirs).unwrap_or([0; 3]));
        // The effects of a running engine end here.
        (self.blink, self.tint, self.flat, self.flashes, self.brake) = (None, None, None, None, (0.0, None));
        light::drowns(from, by.look.water, Duration::from_millis(ms / STEPS * STEPS))
    }

    /// The colour of the driving effects: that of the blinking while it is active, otherwise that of the engine speed;
    /// or that of [`Out::craft`].
    fn driving(&mut self, by: &By) -> Option<[u8; 3]> {
        if let Some(craft) = by.craft.filter(|_| self.own != 0 && by.owner.is_none()) {
            return self.craft(by, craft);
        }
        (self.throttle, self.beacon) = (([0.0; 2], None), None);
        if let Some(ms) = by.seen.sinks.filter(|_| self.own != 0 && by.owner.is_none() && !by.now.paused) {
            return Some(self.drowns(by, ms));
        }
        self.drowned = None;
        let rev = by.rev.filter(|_| self.own != 0 && by.owner.is_none());
        self.tint = rev.and_then(|r| r.t).map(|t| match self.tint {
            Some((was, at)) if (t - was).abs() < light::APART_T || by.at.saturating_duration_since(at) < light::STEP => (was, at),
            _ => (t, by.at),
        });
        if rev.is_some() && say_once(16) {
            tracing::info!("light bar: follows the engine's speed");
        }
        if rev.is_some() && self.theirs.is_none() {
            // The colour to restore afterwards.
            (self.theirs, self.assumed) = (Some(light::DEFAULT), true);
        }
        // No shift light while the player brakes.
        let bright = self.braked(by);
        let rev = if self.brake.0 > 0.0 { rev.map(|r| light::Rev { near: None, flat: None, ..r }) } else { rev };
        let was = self.flat.is_some_and(|f| f.0);
        self.flat = rev.and_then(|r| r.flat).map(|share| match self.flat {
            Some((on, at)) if on == light::over(share, was) || by.at.saturating_duration_since(at) < light::APART => (on, at),
            _ => (light::over(share, was), by.at),
        });
        // The handbrake of a stationary vehicle has the place of the low revs, from which the colours of higher revs take over;
        // without the colours of the engine speed it is shown alone.
        let hand = by.look.handbrake.filter(|_| by.hand && self.own != 0 && by.owner.is_none());
        let revs = hand.map_or(by.look.revs, |rgb| [rgb, by.look.revs[1], by.look.revs[2]]);
        if self.own != 0 && by.owner.is_none() && (by.runs || by.now.drive.runs) && self.check.due.take().is_some() {
            self.check.from = Some(by.at);
        }
        let swept = self.checked(by.at).and_then(light::swept);
        if let Some(t) = swept.filter(|_| by.colours) {
            // The gauges run through their range once, whatever the engine does.
            self.blink = None;
            self.restored();
            return Some(light::tint(t, revs));
        }
        let base = match self.flat {
            Some((true, _)) => Some(by.look.shift),
            _ => self.tint.map(|t| light::tint(t.0, revs)).map(|rgb| match bright {
                _ if hand.is_some() => rgb,
                Some(bright) => light::dim(rgb, bright),
                None => light::dim(light::full(rgb), light::FLASHED),
            }),
        };
        let base = base.or_else(|| {
            hand.filter(|_| by.runs).inspect(|_| self.restored())
        });
        let shown = self.blink_over(by, rev, base.or(by.look.base)).or(base);
        // A gear change on the gas (as in feel.rs): dark for as long as R2 is released by its effect, which may be off.
        let [l2, r2] = by.now.pulls;
        let gas = by.fresh && r2 > 25 && r2 >= l2;
        let cut = by.look.cuts && self.tint.is_some() && gas && matches!(by.now.shift, Some((Phase::Release, _)));
        if cut { Some([0; 3]) } else { shown }
    }

    /// Notes the colour that has to be restored after an effect of this mod, if the layer has set none.
    fn restored(&mut self) {
        if self.theirs.is_none() {
            (self.theirs, self.assumed) = (Some(light::DEFAULT), true);
        }
    }

    /// The light bar colour while a pedal is fully pressed or the engine is near its redline, over `base` (None: the
    /// layer's own colour). It does not blink (None)
    /// - while another mod controls the light bar,
    /// - if the colour to blink in is black,
    /// - for a pedal while the trigger positions are outdated,
    /// - without a handle of this mod, on which the colour could be restored.
    ///
    /// Two changes are at least [`light::APART`] apart: the dark half lasts at least that long, even if the blinking is
    /// to end.
    fn blink_over(&mut self, by: &By, rev: Option<light::Rev>, base: Option<[u8; 3]>) -> Option<[u8; 3]> {
        if self.own == 0 {
            self.blink = None;
            return None;
        }
        let p = if by.level == 0 || !by.fresh { None } else { light::pedal(&by.now, self.full) };
        self.full = p;
        // While the light bar shows the engine speed, full throttle does not blink. The brake takes precedence over the
        // shift light.
        let p = p.filter(|p| *p != Pedal::Gas || rev.is_none());
        let shift = light::shift(rev, self.blink.is_some_and(|b| b.pedal == Pedal::Shift));
        let p = p.or(shift.then_some(Pedal::Shift));
        if p.is_some() && self.theirs.is_none() && by.owner.is_none() {
            if say_once(2) {
                tracing::info!("light bar: no colour from the layer, so it blinks in the pad's default blue");
            }
            (self.theirs, self.assumed) = (Some(light::DEFAULT), true);
        }
        // If the default colour is configured as black, a pedal without a colour of its own blinks in the layer's
        // colour.
        let dark = base == Some([0; 3]) && self.tint.is_none();
        let theirs = self.theirs.filter(|rgb| dark && *rgb != [0; 3]);
        let of = |p: Pedal| by.look.of(p).or(theirs);
        // The colour to blink in: the configured one, otherwise the one that is shown without the blinking.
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
                self.blink = Some(Blink { pedal, dark: of(pedal).is_none(), level: if pedal == Pedal::Shift { light::SHIFT_LEVEL } else { by.level }, lit: of(pedal) });
                self.changed = Some(by.at);
            }
            // In the bright half the colour is the one that is shown without the blinking: it ends without a change.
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
            // The degree of darkness stays as it was at the start of the blinking.
            (Some(mut b), Some(pedal)) => {
                b.pedal = pedal;
                if since.is_none_or(|s| s >= light::half(pedal)) {
                    b.dark = !b.dark;
                    // The colour of another pedal is taken over only when the halves change.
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

    /// The layer's own report `r`: if it sets the light bar, its colour is replaced by `blink`.
    fn light_in(&mut self, r: &mut [u8], c: usize, blink: Option<[u8; 3]>, at: Instant) {
        let Some(rgb) = light_of(r, c) else { return };
        if let Some(b) = blink.filter(|b| *b != rgb) {
            put_light(r, c, b);
        }
        self.show(blink.unwrap_or(rgb), at);
        self.redo = false;
    }

    /// The colour that a report of this mod has to set: `blink` if the controller shows a different one, and the
    /// layer's colour once `blink` is None.
    fn light_due(&self, blink: Option<[u8; 3]>) -> Option<[u8; 3]> {
        if self.redo {
            return blink.or(self.theirs);
        }
        match blink {
            Some(b) => (self.shown != Some(b)).then_some(b),
            None => self.theirs.filter(|t| self.shown.is_some_and(|s| s != *t)),
        }
    }

    /// Every report of the controller states what its triggers are playing. A report from another program can clear
    /// this mod's effects: they are due again then.
    fn listen(&mut self, by: &By) {
        // Time for the effects to reach the controller and to appear in its status. A confirmation may arrive earlier.
        let wait = Duration::from_millis(if self.last.first() == Some(&0x31) { 40 } else { 15 });
        let Some((plays, put)) = by.plays.zip(self.word.put) else { return };
        let settled = by.at.saturating_duration_since(put) >= wait;
        for i in 0..2 {
            // A free trigger is checked as well: with an effect it has one of another writer.
            let Some(kind) = self.has[i].as_ref().and_then(kind_of).filter(|_| by.want[i].is_some()) else { continue };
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
                    let what = if kind == 0 { "has an effect that is not the mod's" } else { "released the mod's effect by itself" };
                    tracing::info!("pad: {} {what} (it was to have {kind}, it plays {}): sent again", ["L2", "R2"][i], plays[i]);
                }
            }
        }
    }

    /// The report that this mod has to send by itself, if one is due.
    fn due(&mut self, by: &By) -> Option<Vec<u8>> {
        if ENDED.load(Acquire) || self.own == 0 || self.last.is_empty() {
            return None;
        }
        self.listen(by);
        let (want, cut) = self.wanted(by);
        if self.news.is_some_and(|at| by.at.saturating_duration_since(at) >= UNSEEN) {
            self.news = None;
            if want.iter().all(Option::is_some) {
                self.doubts();
            }
        }
        let to: [Bytes; 2] = std::array::from_fn(|i| want[i].unwrap_or(self.asked[i]));
        let blink = self.blinking(by);
        let light = self.light_due(blink);
        // Both triggers are sent together with the power of their motors, as the effects are computed for it.
        let triggers = (0..2).any(|i| self.has[i].unwrap_or(FREE) != to[i]) || self.cut != cut && self.can_cut();
        let starry = self.starry(by);
        let leds = self.leds_due(starry).filter(|_| common(&self.last).is_some_and(|c| self.last.len() >= c + 47));
        let haptics = self.haptics_due(by);
        if !triggers && light.is_none() && leds.is_none() && !haptics {
            self.late = None;
            return None;
        }
        // The layer has 10 ms to send a report of its own, which can include the change: usually it sends one after a
        // new effect of the title. Changes to a trigger that only this mod makes are sent at once, as are lost effects,
        // changes for the haptics and the push of a round (at that moment the title removes the gun's pull, and the
        // push is short).
        let moment = Duration::from_millis(10);
        // An effect that is passed on unchanged is sent at once, and so is its end.
        let ours = triggers && self.news.is_none_or(|at| by.at.saturating_duration_since(at) >= moment);
        // The beats of the engine have to keep their rhythm, and the power has to coincide with the level of the haptics.
        let hurry = ours || self.plans && self.cut != cut || triggers && (self.passes || by.passes() || by.now.rev_limit > 0) || by.now.kick || by.now.tale.on[1].is_some() || self.word.gone || haptics;
        if !hurry && by.at.saturating_duration_since(*self.late.get_or_insert(by.at)) < moment {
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
            (self.has, self.passes) = (to.map(Some), by.passes());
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
            // Setup of the light bar, sent once, as Linux and some layers do: the controller hands over the light bar,
            // which is dark for a moment.
            let c = common(&r).unwrap_or(1);
            if r.len() >= c + 47 {
                r[c + 38] |= 0x02;
                r[c + 41] = 0x02;
                seal(&mut r, c);
            }
        }
        let c = common(&r).unwrap_or(1);
        self.haptics_in(&mut r, c, by);
        if self.plans {
            // Stated in each report, in case another program has changed it.
            self.cut = UNSURE;
        }
        self.cut_in(&mut r, c, cut);
        Some(r)
    }

    /// The layer's last report with the trigger effects `to`. Its lights are left out, except for the light bar colour
    /// `light` if there is one. Without `motors` the rumble motors are stopped.
    fn again(&self, to: [Bytes; 2], motors: bool, light: Option<[u8; 3]>) -> Vec<u8> {
        let mut r = self.last.clone();
        let c = common(&r).unwrap_or(1);
        r[c] &= 3;
        r[c + 1] = 0;
        // The light flags at offset 38 (brightness, light bar setup) are cleared as well: otherwise the layer's setup
        // is sent again, which turns off its dynamic light (issue #5). The rumble flag of newer firmware (0x04) stays,
        // like the motors.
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

    /// The layer's last report with nothing new in it but the light bar colour `rgb`: the flags of the triggers and of
    /// the other lights are cleared, so the controller leaves them unchanged. With `motors` the rumble flags stay as
    /// the layer has set them; without them the controller stops a rumble at once. They are cleared when the mod is
    /// unloaded, so that no old rumble starts again.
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

    /// The final report of this mod. If the controller has trigger effects, both triggers are released and the motors
    /// are stopped. Otherwise only the layer's lights are restored, and the motors are not changed. The speaker, the
    /// power of the trigger motors and [`QUIETS`] are restored if necessary. None: nothing has to be restored.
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
        // While the audio output is still open in Windows, the speaker stays muted.
        let speaker = self.shut && !crate::haptics::shuts();
        let cut = self.cut != self.cut_theirs && self.can_cut();
        let quiets = self.quiets_due(false);
        if !speaker && !cut && !quiets {
            return r;
        }
        let mut r = r.unwrap_or_else(|| self.light_only(None, false));
        let c = common(&r).unwrap_or(1);
        if speaker {
            put_speaker(&mut r, c, self.speaker.unwrap_or(LOUDEST));
        }
        self.put_quiets(&mut r, c, false);
        if cut {
            r[c + 1] |= POWERS;
            // The other half of the byte has the layer's value, if that was changed for the haptics.
            let theirs = QUIETS.iter().zip(self.quiets).find(|(quiet, _)| quiet.1 == POWER).and_then(|(_, theirs)| theirs);
            r[c + POWER] = theirs.map_or(self.others, |theirs| theirs & 0xF0) | self.cut_theirs;
            seal(&mut r, c);
        }
        Some(r)
    }

    /// A report that restores the layer's light bar colour and player lights. None: the controller has none of this
    /// mod's.
    fn lights_back(&self) -> Option<Vec<u8>> {
        let light = self.light_due(None);
        (light.is_some() || self.leds.is_some()).then(|| self.with_leds(self.light_only(light, false)))
    }

    /// `r` with the layer's own player lights, if the controller has this mod's.
    fn with_leds(&self, mut r: Vec<u8>) -> Vec<u8> {
        if let Some(leds) = self.leds_due(None) {
            let c = common(&r).unwrap_or(1);
            put_leds(&mut r, c, leds, self.dims);
        }
        r
    }

    /// Notes that the controller has received the final report.
    fn said_bye(&mut self) {
        self.has = self.has.map(|h| h.map(|_| FREE));
        (self.shown, self.redo) = (self.theirs.or(self.shown), false);
        (self.blink, self.alert, self.waits) = (None, None, false);
        (self.leds, self.shut, self.cut, self.opened) = (None, false, self.cut_theirs, false);
    }

    /// The program ends or the mod is unloaded, with the lock held: the final report, once. None: it has already ended,
    /// or nothing has to be restored.
    fn ending(&mut self) -> Option<Vec<u8>> {
        if ENDED.swap(true, AcqRel) {
            return None;
        }
        self.farewell()
    }

    /// Called after the final report; `sent`: whether it was sent. It may overtake reports that were created before it
    /// and are still on their way. In that case nothing counts as restored, and the sending thread sends what is still
    /// due after them (see [`FLYING`]).
    fn ended(&mut self, sent: bool) {
        self.bye = sent;
        if sent && FLYING.load(Acquire) == 0 {
            self.said_bye();
        }
    }

    /// The report that the sending thread sends as it ends, after all reports created before the end: the final report
    /// if none was sent, otherwise only the layer's lights if they are not restored yet. The triggers are not released
    /// again that late, as a new instance of the mod may have set them by then.
    fn last_word(&mut self) -> Option<Vec<u8>> {
        let r = match self.bye {
            false => self.farewell(),
            true if self.own != 0 && !self.last.is_empty() => self.lights_back(),
            true => None,
        };
        self.said_bye();
        r
    }

    /// Takes over the controller behind the layer's handle `h`, through a duplicate of that handle.
    unsafe fn open(&mut self, h: HANDLE, pid: u16, bluetooth: bool) {
        self.close();
        unsafe {
            let (me, mut own) = (GetCurrentProcess(), std::ptr::null_mut());
            if DuplicateHandle(me, h, me, &mut own, 0, 0, DUPLICATE_SAME_ACCESS) != 0 {
                self.own = own as usize;
            }
        }
        (self.layer, self.pid, self.rumbling, self.shut) = (h as usize, pid, true, false);
        // The layer's last values of [`QUIETS`] apply to this controller as well: they are due again while the haptics
        // play.
        self.opened = false;
        tracing::info!("pad: {} over {}", name(pid), if bluetooth { "Bluetooth" } else { "USB" });
    }

    /// The title has requested another effect, and no report of the layer has been seen since. It has nothing to change, or it
    /// has written a report in a way that is not seen, with its own effects: what this mod sets is due once more.
    fn doubts(&mut self) {
        self.has = self.has.map(|h| h.map(|_| GONE));
        self.redo |= self.shown.is_some() && self.shown != self.theirs;
        self.leds = self.leds.map(|_| !0);
        if self.cut != self.cut_theirs {
            self.cut = UNSURE;
        }
    }

    /// The report `r` may not have reached the controller, or not in the order in which it was created: what it set is due
    /// again.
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
        if r[c + 1] & POWERS != 0 {
            self.cut = UNSURE;
        }
    }

    fn close(&mut self) {
        if self.own != 0 {
            self.old.push(self.own);
        }
        // The light bar colours are kept: on the next handle the layer's colour is restored, and this mod's is due
        // again.
        self.redo |= self.shown.is_some() && self.shown != self.theirs;
        (self.own, self.layer, self.asked, self.has, self.pid) = (0, 0, [FREE; 2], [None; 2], 0);
        self.set_up = false;
        self.leds = self.leds.map(|_| !0);
        if self.cut != self.cut_theirs {
            self.cut = UNSURE;
        }
    }
}

/// Product ID of the DualSense behind `h` (0: something else). Queried every time, as the value of a closed handle can
/// be reused for another file.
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
/// `NtWriteFile`: handle, event, completion routine and its argument, status, buffer, length, offset, key.
type NtWriteFn = unsafe extern "system" fn(HANDLE, HANDLE, *const c_void, *const c_void, *mut c_void, *const u8, u32, *const i64, *const u32) -> i32;
/// The original functions of each module that may write to the controller (see `talkers` in loader.rs).
static WRITE: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static NT_WRITE: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
/// Number of reports that this mod has sent.
static SENT: AtomicU32 = AtomicU32::new(0);

/// Number of buffers for changed reports. A buffer has to stay valid until the controller has received the report, long
/// after the layer's call has returned.
const KEPT: usize = 64;
static ROOM: [AtomicUsize; KEPT] = [const { AtomicUsize::new(0) }; KEPT];
static NEXT: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn write<const N: usize>(h: HANDLE, b: *const u8, n: u32, got: *mut u32, o: *mut OVERLAPPED) -> i32 {
    let _inside = crate::unload::Inside::enter();
    let _timed = crate::cost::Timed::start(crate::cost::Site::Write);
    let real = unsafe { std::mem::transmute::<usize, WriteFn>(WRITE[N].load(Acquire)) };
    unsafe { through(h, b, n, o.is_null(), "WriteFile", |b| real(h, b, n, got, o)) }
}

/// The second way in which a layer may write: directly to the kernel, as the standard library of Rust does for its files.
/// Only the calls of the layer itself pass through here, not those of the `WriteFile` of Windows.
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn nt_write<const N: usize>(
    h: HANDLE, event: HANDLE, routine: *const c_void, argument: *const c_void, status: *mut c_void, b: *const u8, n: u32, offset: *const i64, key: *const u32,
) -> i32 {
    let _inside = crate::unload::Inside::enter();
    let _timed = crate::cost::Timed::start(crate::cost::Site::Write);
    let real = unsafe { std::mem::transmute::<usize, NtWriteFn>(NT_WRITE[N].load(Acquire)) };
    unsafe { through(h, b, n, event.is_null(), "NtWriteFile", |b| real(h, event, routine, argument, status, b, n, offset, key)) }
}

/// Passes on a write of `n` bytes at `b` to `h` with `real`, which is given the address of the bytes to write: instead of a
/// report to the controller they are those of the changed one. `waits`: the call may last until the controller has received
/// the report. `by`: the function that was called, for the log.
unsafe fn through<R>(h: HANDLE, b: *const u8, n: u32, waits: bool, by: &'static str, real: impl FnOnce(*const u8) -> R) -> R {
    // Every file write of the program passes through here: the cheapest checks come first.
    if b.is_null() || !(33..=LONGEST as u32).contains(&n) || !matches!(unsafe { *b }, 0x02 | 0x31) || ENDED.load(Relaxed) {
        return real(b);
    }
    unsafe {
        let error = GetLastError();
        let report = std::slice::from_raw_parts(b, n as usize);
        let pid = pad_of(h);
        let Some(c) = common(report).filter(|_| pid != 0) else {
            SetLastError(error);
            return real(b);
        };
        heard(by, report, c);
        let mut out = lock();
        // The end came while this call waited for the lock: the final report has to stay the last one of this mod.
        if ENDED.load(Acquire) {
            drop(out);
            SetLastError(error);
            return real(b);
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
        if waits {
            // The lock is released first.
            let sent = SENT.load(Acquire);
            FLYING.fetch_add(1, AcqRel);
            drop(out);
            let done = real(mine.as_ptr());
            let error = GetLastError();
            FLYING.fetch_sub(1, AcqRel);
            if SENT.load(Acquire) != sent && !ENDED.load(Acquire) {
                // This mod has sent a newer report meanwhile, and it is not known which of the two arrived last: what this
                // one has set is due again.
                lock().lost(mine);
            }
            SetLastError(error);
            return done;
        }
        let done = real(mine.as_ptr());
        let error = GetLastError();
        drop(out);
        SetLastError(error);
        done
    }
}

/// Diagnostic builds only: logs what the layer sets with its report `r`, written with the function `by`: the effects of L2 and
/// R2, the power reduction of the trigger motors and the colour of the light bar. Each combination once.
fn heard(by: &'static str, r: &[u8], c: usize) {
    type What = (&'static str, [Option<Bytes>; 2], Option<u8>, Option<[u8; 3]>);
    static TOLD: Mutex<Vec<What>> = Mutex::new(Vec::new());
    if option_env!("ET_TEST").is_none() {
        return;
    }
    let cut = r.get(c + POWER).filter(|_| r[c + 1] & POWERS != 0).copied();
    let what = (by, triggers(r, c), cut, light_of(r, c));
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if told.len() < 100 && !told.contains(&what) {
        told.push(what);
        let [l2, r2] = what.1.map(|b| b.map_or("not set".to_owned(), |b| format!("{b:02x?}")));
        tracing::info!("TEST pad: the layer writes with {by}: L2 {l2}, R2 {r2}, power {cut:02x?}, light {:?}", what.3);
    }
}

/// A report that sets nothing, as a starting point: with the flags at 0 the motors are not changed either.
fn blank(bluetooth: bool, length: usize) -> Vec<u8> {
    let mut r = vec![0; length.max(if bluetooth { 78 } else { 48 }).min(LONGEST)];
    if bluetooth {
        (r[0], r[2]) = (0x31, 0x10);
    } else {
        r[0] = 2;
    }
    r
}

/// Length of the controller's output reports in bytes (0: unknown).
unsafe fn output_length(h: HANDLE) -> usize {
    unsafe { lengths(h).1 }
}

/// Lengths of the controller's input and output reports in bytes (0: unknown).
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

/// Called when the layer has read `report` from the DualSense `pid` behind `h`. The layer may write nothing to it until
/// the first rumble; the trigger effects do not have to wait for that. Returns whether this is the controller in use.
///
/// # Safety
///
/// `h` is the layer's open handle.
pub(crate) unsafe fn seen(h: HANDLE, pid: u16, report: &[u8]) -> bool {
    let bluetooth = match (report.first(), report.len()) {
        (Some(0x01), 64) => false,
        (Some(0x31), 78..) => true,
        _ => return false,
    };
    // The lock is taken: the next report serves as well.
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

/// Opens one of the connected DualSense controllers. Needed if the layer reads and writes it without using the hooked
/// imports, so that this mod does not see it (at times with some layers, until the controller is reconnected).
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
    // SAFETY: Win32 calls with buffers of the stated sizes; handles that are not kept are closed.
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
            // Buffer for a long path, aligned for the struct.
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
            // Over Bluetooth the output reports are longer than 64 bytes.
            let bluetooth = length > 64;
            tracing::info!("pad: none seen from the layer, so opened by the mod");
            // `h` stays open: `open` stores it in place of the layer's handle, and its value must not be reused for
            // another file.
            out.open(h, pid, bluetooth);
            out.last = blank(bluetooth, length);
            out.silent = true;
            break;
        }
        SetupDiDestroyDeviceInfoList(set);
    }
}

/// Reads the triggers and buttons of the controller while the layer's reads are not visible to this mod (the controller
/// was opened by this mod, or is read without using the hooked imports, as by SDL).
struct Reader {
    /// The handle on which the reports are sent; the reads use one of their own (`h`).
    of: usize,
    h: HANDLE,
    pid: u16,
    event: HANDLE,
    o: Box<OVERLAPPED>,
    /// Exactly one report long, as a longer read can return several at once.
    room: Vec<u8>,
    pending: bool,
}

impl Reader {
    fn open(of: usize, pid: u16) -> Option<Self> {
        use windows_sys::Win32::Foundation::{GENERIC_READ, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, ReOpenFile};
        // SAFETY: this mod's own open handle; the objects created here are closed in `drop`.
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

    /// Processes the reports that have arrived; false if the controller does not respond.
    fn poll(&mut self) -> bool {
        // SAFETY: this mod's own handle, event, OVERLAPPED and buffer, kept until the read ends.
        unsafe {
            for _ in 0..64 {
                if !self.pending {
                    *self.o = std::mem::zeroed();
                    // With the low bit set, the completion is not queued to an I/O completion port.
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
                // Only complete reports, one at a time.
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
        // SAFETY: this mod's own handles; a pending read is cancelled before its buffer is freed.
        unsafe {
            if self.pending {
                CancelIoEx(self.h, &*self.o);
                let mut got = 0;
                // If the driver does not end the read, its buffer, OVERLAPPED and handles are leaked instead of being
                // freed while they are in use.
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

/// Whether this mod has muted the controller's speaker; the report may still be on its way.
pub(crate) fn shut() -> bool {
    lock().shut
}

/// Product ID of the controller in use (0: none yet), and whether it is connected over Bluetooth.
pub(crate) fn pad() -> (u16, bool) {
    let out = lock();
    (out.pid, out.last.first() == Some(&0x31))
}

/// The colour that the light bar of the controller in use has now; None: it is not known.
pub(crate) fn bar() -> Option<[u8; 3]> {
    let out = lock();
    out.shown.or(out.theirs).filter(|_| out.pid != 0)
}

/// Sends `r` and waits for its completion, `ms` at most. `issued` is called as soon as the write has been issued.
unsafe fn send(h: usize, r: &[u8], event: HANDLE, ms: u32, issued: impl FnOnce()) -> bool {
    unsafe {
        let mut o: OVERLAPPED = std::mem::zeroed();
        // With the low bit set, the completion is not queued to an I/O completion port on which the layer waits.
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
    // SAFETY: creates an event for this mod's own use.
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    let mut told = Instant::now();
    let start = Instant::now();
    let mut looked: Option<Instant> = None;
    let mut reader: Option<Reader> = None;
    // A handle whose reads failed: the next attempt is made after 3 s.
    let mut unread = 0;
    // The handle of the last pass. For a new one (the controller was reconnected, possibly with the same value)
    // `unread` is reset.
    let mut last_own = 0;
    let mut unread_at: Option<Instant> = None;
    let mut own_since = Instant::now();
    let mut said_unread = false;
    let mut owner_at: Option<Instant> = None;
    let mut told_lost = 0;
    while !ENDED.load(Acquire) && !event.is_null() {
        // Whether another mod controls the light bar is checked only while a setting of this mod uses it.
        if crate::settings::any_light() && owner_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
            owner_at = Some(Instant::now());
            OWNER.store(look_for_owner(), Relaxed);
        }
        // First after 5 s, so that the layer has time to use its controller, then every 5 s.
        if start.elapsed() >= Duration::from_secs(5) && looked.is_none_or(|at| at.elapsed() >= Duration::from_secs(5)) && lock().own == 0 {
            looked = Some(Instant::now());
            find();
        }
        std::thread::sleep(Duration::from_millis(5));
        crate::swipe::keys();
        crate::fishing::listen();
        crate::jolts::listen();
        if crate::stands_still() {
            crate::menu::close_for_pause();
            crate::panel::out_of_sight();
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
            // A controller that stopped responding (Bluetooth disconnected, or a handle replaced twice within one
            // pass): another attempt every 3 s.
            if unread != 0 && unread_at.is_some_and(|at: Instant| at.elapsed() >= Duration::from_secs(3)) {
                unread = 0;
            }
            if reader.as_ref().is_some_and(|r| r.of != own) {
                reader = None;
            }
            // Only after 2 s with this handle and without a read of the layer: not at the start, before the layer's
            // first read.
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
                // SAFETY: this mod's own handle, which is no longer used.
                unsafe { CloseHandle(h as HANDLE) };
            }
            // The state of the game is read only if a report could be sent.
            let can = out.own != 0 && !out.last.is_empty() && !ENDED.load(Acquire);
            let due = if can { out.due(&By::live(Instant::now())) } else { None };
            if due.is_some() {
                FLYING.fetch_add(1, AcqRel);
                SENT.fetch_add(1, AcqRel);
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
                    tracing::info!("pad: disconnected, or it does not respond");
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
                let muted = if mutes > 0 { format!("; the layer released the triggers {mutes} times, the mod's effects waited") } else { String::new() };
                let again = if lost > told_lost { format!("; a trigger lost the mod's effect {} times, sent again", lost - told_lost) } else { String::new() };
                told_lost = lost;
                tracing::info!("30 s: {a} of the layer's reports changed, {b} sent{muted}{again}");
            }
            if let Some(line) = crate::cost::line() {
                tracing::info!("30 s: {line}");
            }
            if let Some(line) = crate::cost::parts() {
                tracing::info!("TEST script, each time: {line}");
            }
        }
    }
    crate::swipe::keys_up();
    if event.is_null() {
        return;
    }
    // After the end: what `leave` or `end` could not restore (the lock was taken, or an earlier report was still on its
    // way and may have arrived after the final one) is restored here, once those reports have been written. No other
    // report is created after the end.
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

/// Called when the program ends: releases both triggers.
pub(crate) fn end() {
    // Other threads may have been terminated while holding the lock.
    let Some(mut out) = lock_soon() else {
        ENDED.store(true, Release);
        return;
    };
    // Also restores the layer's light bar colour.
    let Some(r) = out.ending() else { return };
    let sent = unsafe {
        let event = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
        send(out.own, &r, event, 100, || ())
    };
    out.ended(sent);
}

/// Environment variable with the layer's colour, from an instance of this mod that was unloaded to the next one in the
/// same process (`pid r g b`).
const COLOUR: &str = "ENHANCED_TRIGGERS_COLOUR";
/// The same for the player lights as set by the layer (`pid lights`).
const LIGHTS: &str = "ENHANCED_TRIGGERS_LIGHTS";
fn told_leds() -> Option<u8> {
    let told = std::env::var(LIGHTS).ok()?;
    let (pid, leds) = told.split_once(' ')?;
    (pid.parse() == Ok(std::process::id())).then(|| leds.parse().ok())?
}

/// The same for the layer's last values of [`QUIETS`] (`pid a b c`, `-` for one that was never set). An instance
/// restores them on the controller when it is unloaded, so the next one has to know them.
const QUIET: &str = "ENHANCED_TRIGGERS_QUIETS";
fn told_quiets(told: &str) -> [Option<u8>; 3] {
    let mut words = told.split(' ');
    let ours = words.next().and_then(|pid| pid.parse().ok()) == Some(std::process::id());
    std::array::from_fn(|_| words.next()?.parse().ok().filter(|_| ours))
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

/// Hooks the writes of the layer and starts the sending thread; false if there is nothing to hook.
pub(crate) fn install() -> bool {
    {
        let mut out = lock();
        out.theirs = told_colour();
        out.leds_theirs = told_leds().unwrap_or(0);
        out.dims = out.leds_theirs >> light::LEVEL != 0;
        out.quiets = told_quiets(&std::env::var(QUIET).unwrap_or_default());
    }
    // SAFETY: loaded images; each replacement has the signature of its function, and this module stays loaded while an
    // import slot points to it (see unload.rs).
    let any = unsafe {
        let to = [write::<0> as *const () as usize, write::<1> as *const () as usize, write::<2> as *const () as usize];
        let nt = [nt_write::<0> as *const () as usize, nt_write::<1> as *const () as usize, nt_write::<2> as *const () as usize];
        let mut any = false;
        for (i, base) in talkers().into_iter().enumerate().filter(|t| t.1 != 0) {
            if let Some(slot) = import(base, b"WriteFile") {
                any |= redirect(slot, to[i], &WRITE[i]);
            }
            if let Some(slot) = import(base, b"NtWriteFile") {
                any |= redirect(slot, nt[i], &NT_WRITE[i]);
            }
        }
        any
    };
    if any {
        *THREAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::thread::spawn(run));
    }
    any
}

/// The thread that sends this mod's own reports.
static THREAD: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

/// The mod is unloaded from a running game (a reload): from now on the reports pass unchanged, the sending thread ends,
/// and both triggers are released without waiting for the controller. A new instance sets them again.
pub(crate) fn leave() {
    // If the lock is taken, the sending thread restores everything as it ends.
    let Some(mut out) = lock_soon() else {
        ENDED.store(true, Release);
        return;
    };
    // The next instance needs the layer's colour, as a layer may set it only when it changes.
    if let Some([r, g, b]) = out.theirs.filter(|_| !out.assumed) {
        // SAFETY: the environment of this process, which may be changed from any thread on Windows.
        unsafe { std::env::set_var(COLOUR, format!("{} {r} {g} {b}", std::process::id())) };
    }
    // SAFETY: as above.
    unsafe { std::env::set_var(LIGHTS, format!("{} {}", std::process::id(), out.leds_theirs)) };
    let [a, b, c] = out.quiets.map(|q| q.map_or("-".to_owned(), |q| q.to_string()));
    // SAFETY: as above.
    unsafe { std::env::set_var(QUIET, format!("{} {a} {b} {c}", std::process::id())) };
    // Also restores the layer's light bar colour.
    let Some(r) = out.ending() else { return };
    let r = r.leak();
    // SAFETY: this mod's own handle; the report and the OVERLAPPED are leaked, as the write may end after this module
    // has been unloaded.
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

/// Closes this mod's own handles to the controller, which are no longer used.
pub(crate) fn close() {
    let Ok(mut out) = OUT.try_lock() else { return };
    let own = std::mem::take(&mut out.own);
    for h in out.old.drain(..).chain((own != 0).then_some(own)) {
        // SAFETY: this mod's own handle, which is no longer used.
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

    /// The light bar settings of a layer (e.g. a dynamic light, issue #5) are not sent again with the triggers: the
    /// light flags are cleared in both flag bytes.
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

    /// A report of the layer that sets the light bar to (10, 20, 30), and the player lights.
    fn lit(id: u8, len: usize, c: usize) -> Vec<u8> {
        let mut r: Vec<u8> = (0..len).map(|i| i as u8).collect();
        (r[0], r[c], r[c + 1]) = (id, 0x03, 0x14);
        r[c + 44..c + 47].copy_from_slice(&[10, 20, 30]);
        seal(&mut r, c);
        r
    }

    /// In the layer's own report only the colour changes (the blinking of issue #5).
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
            // A report without the colour flag is left unchanged.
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
        // Without a colour of the layer nothing is due.
        let out = with(blank(false, 64));
        assert_eq!(out.light_due(None), None);
    }

    /// Full throttle in a car, `ms` after `T0`: the trigger positions are current, the blinking is at the strong level,
    /// no other mod controls the light bar, and the triggers are left to the layer.
    fn full(ms: u64) -> By {
        let now = feel::Now { in_vehicle: true, rolls: crate::ride::Rolls::Forward, pulls: [0, 255], ..feel::Now::default() };
        By { at: t0() + Duration::from_millis(ms), now, want: [None; 2], limited: None, level: 2, owner: None, fresh: true, rev: None, look: light::Look::default(), picked: None, craft: None, seen: Default::default(), water: None, plays: None, starry: false, fuel: None, tank: None, loads: None, colours: false, hand: false, runs: false, signals: None, haptics: false, shut: false }
    }

    fn let_go(by: By) -> By {
        By { now: feel::Now { pulls: [0, 100], ..by.now }, ..by }
    }

    fn t0() -> Instant {
        static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *T0.get_or_init(Instant::now)
    }

    /// Serializes the tests that use `ENDED` or `FLYING`.
    fn serial() -> MutexGuard<'static, ()> {
        static ONE: Mutex<()> = Mutex::new(());
        ONE.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The reports that the sending thread sends from `from` to `to` (ms) for the states `by`, checked every 5 ms.
    fn sent(out: &mut Out, from: u64, to: u64, by: impl Fn(u64) -> By) -> Vec<(u64, Vec<u8>)> {
        (from..to).step_by(5).filter_map(|ms| out.due(&by(ms)).map(|r| (ms, r))).collect()
    }

    /// A controller that has the layer's colour (10, 20, 30), with [`lit`] as its last report.
    fn lit_pad(id: u8, len: usize, c: usize) -> Out {
        let mut out = with(lit(id, len, c));
        out.note([10, 20, 30]);
        out.shown = Some([10, 20, 30]);
        out
    }

    /// Reports of the layer with any length and random content: nothing is read or written past their end, and their
    /// length does not change.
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

    /// Runs everything that the mod does during the game at maximum speed, while all values of the game change
    /// constantly: the memory in use does not grow. Environment variable `SOAK`: duration in seconds (default 3).
    #[test]
    fn it_keeps_no_more_memory_the_longer_it_runs() {
        use crate::trigger::{Trigger, group};
        use std::sync::atomic::Ordering::Relaxed;
        let _one = serial();
        crate::settings::reset();
        let start = Instant::now();
        let t = move || start.elapsed().as_millis() as u64;
        // Return values of the natives: a number for each of them that changes with time; the target at which the
        // player aims is written to the location that the caller provides.
        let api = crate::vh::fake::game(Box::new(move |id, cells| {
            let t = t();
            let f = |v: f32| u64::from(v.to_bits());
            Some(match id {
                crate::ammo::PLAYER_PED_ID => [7 + t / 4000 % 2, 1],
                // The target that the player aims at: the caller provides the location for it.
                0xF47C_F152_597E_83EE | 0x6637_598F_5199_C222 => {
                    // SAFETY: a buffer of the mod, on this thread.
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
                // The current character, its profile, the relationship of the two characters.
                0x6BB6_83FC_651C_CE47 => [if t / 4000 % 2 == 0 { 0x072B_3FF4 } else { 0xD058_819F }, 0],
                0xDBC5_FD94_E329_B1B7 => [f(-((t / 500 % 60) as f32)), 0],
                0x6FD0_83FF_CF8D_1155 => [[7, 5, 4, 2][(t / 1500 % 4) as usize], 0],
                0x90E7_41FD_01D3_9097 => [f(20.0 + (t / 600 % 70) as f32), 0],
                // A joint, cocaine or nothing in the player's hand; the parachute.
                0x390A_1492_955C_235D => [[0, 0x6130_5CC2, 0x1AF2_1F22, 0x79EE_BF15, 0x14E9_486F][(t / 500 % 5) as usize], 0],
                0x8336_8649_8630_267D => [(t / 1200 % 5).wrapping_sub(1), 0],
                // Positions, speeds and other fractional values.
                0x6C66_0BB2_5792_A0F9 | 0xBF17_94B1_E83F_8039 => [f((t % 300) as f32) | f(1.0) << 32, f((t % 2000) as f32 / 1000.0)],
                0x5ACC_207E_0494_5AEF | 0x6EAD_60F4_01AD_0CBB | 0xBC4D_DF7E_6F24_0053 => [f((t % 40_000) as f32 / 1000.0), 0],
                0x95BE_623A_0D24_F67E => [f((t % 40_000) as f32 / 1000.0) << 32, 0],
                0x582C_0998_B098_1713 => [t, 0],
                0xDEFC_528D_B7C4_73AB => [t * 2, 0],
                // The vehicle and its model.
                0xE5D1_5782_9F6B_52FE | 0xF4F4_E615_D069_188D => [100 + t / 1500 % 6, 1],
                0x6DEF_2C9A_2589_560C => [crate::models::VEHICLES[(t / 1500 % 90) as usize], 0],
                // Any other native alternates between 0 and 1, each at a rate of its own.
                id => [(t / (90 + id % 400)) & 1, 0],
            })
        }));
        let guns = [(0, 0), (crate::trigger::K17, group::PISTOL), (0x241C_85A2, group::SMG), (0x298D_4E30, group::RIFLE), (crate::trigger::BULLHEAD, group::LAUNCHER), (0xCCCA_787D, 0), (crate::trigger::STICKY, group::THROWN)];
        let lift = Some(Trigger::MultiFeedback(crate::gym::LIFT));
        // The texts of a language stay in memory once they have been used.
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
            // The controller's report: both triggers are pulled and released, buttons are pressed at times.
            (report[0], report[5], report[6]) = (1, if t / 700 % 2 == 0 { 255 } else { 0 }, (t / 4 % 256) as u8);
            report[8] = 8 | if t / 400 % 3 == 0 { 0x20 } else { 0 };
            crate::pad::own_report(0x0DF2, &mut report);
            // The menu is open at times and operated with the keys, which changes its settings.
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
            // The work of the sending thread, and a report of the layer at times.
            let at = Instant::now();
            let _ = out.due(&By::live(at));
            spent += at.elapsed();
            if frames % 8 == 0 {
                let mut r = lit(2, 64, 1);
                out.take(&mut r, 1, &By::live(Instant::now()));
            }
            // The lists of the test helpers grow with every frame as well.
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
        // The menu may be open at this moment, with a colour selected, which the bar would go on showing.
        crate::menu::close_for_pause();
        crate::settings::reset();
        crate::title::as_if(false, (0, 0), [None; 2]);
        // The last values read depend on the time: whether adrenaline is in effect must not depend on it in the tests that follow.
        crate::watch::as_if_adrenaline(false);
        crate::feel::eases(false, [0; 2]);
    }

    /// During a chase the player kills a person, and the profile changes 77 ms later. After the red of the kill the
    /// light bar is dark, then shows the colour of the new profile slowly, three times, dark in between; the police
    /// colours continue after it.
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

    /// A change to a trigger that only this mod makes is sent at the next check. After a change by the title the layer
    /// has 10 ms for a report of its own, which then contains the effect. If none has been seen after 30 ms, the effect is sent
    /// once more, as the layer may have written its own unseen.
    #[test]
    fn its_own_effects_go_at_once() {
        let _one = serial();
        let [push, more] = [(5, 1), (1, 3)].map(|(position, strength)| Some(crate::trigger::encode(crate::trigger::Trigger::Feedback { position, strength })));
        let by = |ms, want| By { want: [want; 2], ..let_go(By { level: 0, ..full(ms) }) };
        for (id, len, c) in SIZES {
            let when = |r: &[(u64, Vec<u8>)]| r.iter().map(|r| r.0).collect::<Vec<_>>();
            let mut out = lit_pad(id, len, c);
            CHANGED.store(false, Release);
            assert_eq!(when(&sent(&mut out, 0, 500, |ms| by(ms, push))), [0], "{len}: at once, and once");
            assert_eq!(when(&sent(&mut out, 500, 1000, |ms| by(ms, more))), [500], "{len}");
            title_changed();
            assert_eq!(when(&sent(&mut out, 1000, 1500, |ms| by(ms, push))), [1010, 1030], "{len}: the layer first");
            assert_eq!(when(&sent(&mut out, 1500, 2000, |ms| by(ms, more))), [1500], "{len}: and then at once again");
            // The layer's report arrives in time: it contains the effect, and no other one is sent.
            title_changed();
            assert!(sent(&mut out, 2000, 2010, |ms| by(ms, push)).is_empty(), "{len}");
            let mut r = lit(id, len, c);
            out.take(&mut r, c, &by(2007, push));
            assert_eq!(triggers(&r, c), [push; 2], "{len}");
            assert!(sent(&mut out, 2010, 2500, |ms| by(ms, push)).is_empty(), "{len}");
            // The title requested a new effect, but none of this mod's effects changed: a later change is sent at once.
            title_changed();
            let again = sent(&mut out, 2500, 3000, |ms| by(ms, push));
            assert!(when(&again) == [2530] && triggers(&again[0].1, c) == [push; 2], "{len}: in case the layer has written unseen");
            assert_eq!(when(&sent(&mut out, 3000, 3500, |ms| by(ms, more))), [3000], "{len}");
            // The push of a round does not wait, although the title has just removed the gun's pull.
            title_changed();
            let round = |ms| {
                let by = by(ms, push);
                By { now: feel::Now { kick: true, ..by.now }, ..by }
            };
            assert_eq!(when(&sent(&mut out, 3500, 3530, round)), [3500], "{len}");
        }
    }

    /// Effects below the controller's lowest strength need a reduced power of the trigger motors, which is set in the
    /// same report. It is restored with the first report without such an effect, and when the mod is unloaded. The
    /// layer's own value is used only with its own effects; the half of the byte for the other motors always has the
    /// layer's value.
    #[test]
    fn the_motors_are_as_weak_as_what_is_on_them_is_made_for() {
        use crate::trigger::{HALF, Trigger, encode};
        let _one = serial();
        let (soft, light) = (encode(Trigger::Halves([0, 0, 0, 0, 0, 1, 1, 1, 1, 1])), encode(Trigger::Feedback { position: 5, strength: 1 }));
        let power = |r: &[u8], c: usize| (r[c + 1] & POWERS != 0).then(|| r[c + POWER]);
        let by = |ms, want| By { want, ..let_go(By { level: 0, ..full(ms) }) };
        for (id, len, c) in SIZES {
            for theirs in [None, Some(0x00), Some(0x20), Some(0x23)] {
                let says = || {
                    let mut r = blank(id == 0x31, len);
                    if let Some(power) = theirs {
                        (r[c + 1], r[c + POWER]) = (POWERS, power);
                    }
                    seal(&mut r, c);
                    r
                };
                let (high, low) = (theirs.unwrap_or(0) & 0xF0, theirs.unwrap_or(0) & 0x0F);
                let what = format!("{len} {theirs:?}");
                let mut out = with(blank(id == 0x31, len));
                CHANGED.store(false, Release);
                // No effect of this mod: the layer's report is unchanged, and nothing follows it.
                let mut r = says();
                out.take(&mut r, c, &by(0, [None; 2]));
                assert_eq!((r, out.due(&by(5, [None; 2]))), (says(), None), "{what}");
                // Effects with whole steps need full power, which is set only if the layer has reduced it.
                let r = out.due(&by(10, [Some(light); 2])).unwrap();
                assert_eq!((power(&r, c), triggers(&r, c)), ((low != 0).then_some(high), [Some(light); 2]), "{what}");
                assert_eq!(out.due(&by(15, [Some(light); 2])), None, "{what}: once");
                // An effect with half steps: both triggers and the power are in one report. The strength on the other
                // trigger is doubled.
                let twice = encode(Trigger::Feedback { position: 5, strength: 2 });
                let r = out.due(&by(20, [Some(light), Some(soft)])).unwrap();
                assert_eq!((power(&r, c), triggers(&r, c)), (Some(high | HALF), [Some(twice), Some(light)]), "{what}");
                assert!(c == 1 || r[74..78] == crc32(&[&[0xA2], &r[..74]]).to_le_bytes());
                assert_eq!(out.due(&by(25, [Some(light), Some(soft)])), None);
                // A report of the layer meanwhile, with or without a value of its own.
                let mut r = says();
                out.take(&mut r, c, &by(30, [Some(light), Some(soft)]));
                assert_eq!((power(&r, c), triggers(&r, c)), (theirs.map(|_| high | HALF), [Some(twice), Some(light)]), "{what}");
                assert!(c == 1 || r[74..78] == crc32(&[&[0xA2], &r[..74]]).to_le_bytes());
                // The mod is unloaded: the layer's value is restored, and both triggers are released.
                let bye = out.farewell().unwrap();
                assert_eq!((power(&bye, c), triggers(&bye, c)), (Some(high | low), [Some(FREE); 2]), "{what}");
                // A strong effect on the other trigger cannot be doubled: full power, and the reduced one again
                // afterwards.
                let strong = Some(encode(Trigger::Feedback { position: 0, strength: 7 }));
                let r = out.due(&by(40, [strong, Some(soft)])).unwrap();
                assert_eq!((power(&r, c), triggers(&r, c)), (Some(high), [strong, Some(light)]), "{what}");
                assert_eq!(out.due(&by(45, [Some(light), Some(soft)])).map(|r| power(&r, c)), Some(Some(high | HALF)));
                // The report did not reach the controller: the value is sent again on the next handle.
                let r = out.due(&by(50, [Some(soft), Some(light)])).unwrap();
                out.close();
                out.lost(&r);
                (out.own, out.layer) = (1, 1);
                assert_eq!(out.due(&by(55, [Some(soft), Some(light)])).map(|r| power(&r, c)), Some(Some(high | HALF)), "{what}");
                // The layer's own effects again: with the layer's power.
                let r = out.due(&by(60, [None; 2])).unwrap();
                assert_eq!((power(&r, c), triggers(&r, c)), (Some(high | low), [Some(FREE); 2]), "{what}");
                assert_eq!((out.due(&by(65, [None; 2])), out.farewell()), (None, None), "{what}");
            }
        }
        // Reports without this field: the controller's lowest strength.
        let mut out = with(vec![2; 33]);
        let r = out.due(&by(0, [Some(soft); 2])).unwrap();
        assert_eq!((triggers(&r, 1), r.len(), out.due(&by(5, [Some(soft); 2]))), ([Some(light); 2], 33, None));
    }

    /// A report of another program releases the triggers: according to the controller's status this mod's effects are
    /// sent again. Only a status that has proved correct is used, and the number of repetitions is limited.
    #[test]
    fn what_the_pad_lost_is_sent_again() {
        let _one = serial();
        let [push, more] = [(5, 1), (1, 3)].map(|(position, strength)| Some(crate::trigger::encode(crate::trigger::Trigger::Feedback { position, strength })));
        for (id, len, c) in SIZES {
            let by = |ms, want, plays| By { want: [want; 2], plays, ..let_go(By { level: 0, ..full(ms) }) };
            let both = |r: &[(u64, Vec<u8>)], want: Option<Bytes>| r.iter().all(|(_, r)| triggers(r, c) == [want; 2]);
            // A controller that never confirms an effect: each is sent once and not repeated.
            let mut out = lit_pad(id, len, c);
            for (n, want) in [push, more, push, more].into_iter().enumerate() {
                let n = n as u64 * 1000;
                assert_eq!(sent(&mut out, n, n + 1000, |ms| by(ms, want, Some([0; 2]))).len(), 1, "{len}");
            }
            // A controller that reports no status at all.
            assert_eq!(sent(&mut out, 4000, 5000, |ms| by(ms, push, None)).len(), 1);
            // A controller with a correct status: each is sent once as well.
            let mut out = lit_pad(id, len, c);
            for (n, want) in [push, more].into_iter().enumerate() {
                let n = n as u64 * 1000;
                assert_eq!(sent(&mut out, n, n + 1000, |ms| by(ms, want, Some([1; 2]))).len(), 1, "{len}");
            }
            // Another program releases them on every frame, 30 ms apart: they are restored shortly after each time.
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
            // Without a loss nothing is sent. If one trigger loses its effect, the report contains both.
            sent(&mut out, 5000, 5100, |ms| by(ms, more, Some([1; 2])));
            assert!(sent(&mut out, 5100, 6000, |ms| by(ms, more, Some([1; 2]))).is_empty());
            let r = sent(&mut out, 6000, 6015, |ms| by(ms, more, Some([1, 0])));
            assert!(r.len() == 1 && both(&r, more), "{len}");
            // The status stays negative: the repetitions end.
            sent(&mut out, 6100, 6200, |ms| by(ms, more, Some([1; 2])));
            let r = sent(&mut out, 6200, 20_000, |ms| by(ms, more, Some([0; 2])));
            assert!((5..=20).contains(&r.len()), "{len}: {}", r.len());
            // Free triggers cannot lose an effect, but another program can set one: they are released again.
            let free = Some(FREE);
            assert_eq!(sent(&mut out, 20_000, 21_000, |ms| by(ms, free, Some([0; 2]))).len(), 1, "{len}");
            sent(&mut out, 21_000, 22_000, |ms| by(ms, more, Some([1; 2])));
            sent(&mut out, 22_000, 23_000, |ms| by(ms, free, Some([0; 2])));
            let r = sent(&mut out, 23_000, 23_015, |ms| by(ms, free, Some([0, 1])));
            assert!(r.len() == 1 && both(&r, free), "{len}");
            // One trigger confirms and the other never does (e.g. because its travel is limited by the trigger stop):
            // the repetitions for that one end after a while, regardless of the first.
            let mut out = lit_pad(id, len, c);
            sent(&mut out, 0, 1000, |ms| by(ms, push, Some([1; 2])));
            sent(&mut out, 1000, 2000, |ms| by(ms, more, Some([1; 2])));
            assert!(sent(&mut out, 2000, 12_000, |ms| by(ms, more, Some([1, 0]))).len() <= 20, "{len}");
            assert!(sent(&mut out, 12_000, 22_000, |ms| by(ms, more, Some([1, 0]))).is_empty(), "{len}");
            // The triggers are left to the layer (style "unchanged"): nothing is sent, whatever the status.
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

    /// The layer sets no colour, as is the case with some layers: the controller's default blue is used, and restored
    /// afterwards.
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
            // Once the layer sets a colour, that one is used.
            out.note([9, 8, 7]);
            assert_eq!((out.theirs, out.assumed), (Some([9, 8, 7]), false));
        }
    }

    /// Released during the dark half: the layer's colour is restored once, not before the minimum time.
    #[test]
    fn let_go_while_dark_brings_its_colour_back_once() {
        let _one = serial();
        for (id, len, c) in SIZES {
            let mut out = lit_pad(id, len, c);
            let r = sent(&mut out, 0, 100, full);
            // Dark, after the time that the layer has for a report of its own.
            assert_eq!(r.len(), 1, "{len}");
            assert_eq!((r[0].0, light_of(&r[0].1, c)), (10, Some([0; 3])));
            let r = sent(&mut out, 100, 1000, |ms| let_go(full(ms)));
            assert_eq!(r.len(), 1, "{len}: {:?}", r.iter().map(|r| r.0).collect::<Vec<_>>());
            assert!(r[0].0 >= 200, "{}", r[0].0);
            assert_eq!(light_of(&r[0].1, c), Some([10, 20, 30]));
            assert_eq!(out.shown, Some([10, 20, 30]));
        }
    }

    /// Whatever ends the blinking in its dark half, the layer's colour is restored.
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

    /// The layer changes its colour during the blinking: the new one is restored.
    #[test]
    fn a_new_colour_mid_blink_is_the_one_that_comes_back() {
        let _one = serial();
        for (id, len, c) in SIZES {
            let mut out = lit_pad(id, len, c);
            assert_eq!(sent(&mut out, 0, 50, full).len(), 1);
            // A report of the layer during the dark half, with its new colour: dark as well.
            let mut r = lit(id, len, c);
            put_light(&mut r, c, [70, 80, 90]);
            out.take(&mut r, c, &full(60));
            assert_eq!((light_of(&r, c), out.theirs, out.shown), (Some([0; 3]), Some([70, 80, 90]), Some([0; 3])), "{len}");
            let r = sent(&mut out, 100, 1000, |ms| let_go(full(ms)));
            assert_eq!(r.len(), 1, "{len}");
            assert_eq!(light_of(&r[0].1, c), Some([70, 80, 90]), "{len}");
        }
    }

    /// The engine speed: its colours, the shift light in red, and the layer's colour afterwards.
    #[test]
    fn the_bar_follows_the_engine() {
        let _one = serial();
        let rev = |ms: u64, t: Option<f32>, near: Option<f32>| By { rev: Some(light::Rev { t, near, flat: None }), ..full(ms) };
        for (id, len, c) in SIZES {
            // The colours, from idle to the redline within a second: yellow, orange, then red, with few reports.
            let mut out = lit_pad(id, len, c);
            let r = sent(&mut out, 0, 1000, |ms| rev(ms, Some(ms as f32 / 1000.0), None));
            assert!((6..=14).contains(&r.len()), "{len}: {}", r.len());
            assert_eq!((light_of(&r[0].1, c), light_of(&r.last().unwrap().1, c)), (Some([55, 38, 0]), Some(light::RED)));
            assert!(r[1].0 > 440, "the same all through the low revs");
            assert!(r.iter().all(|(_, r)| r[c + 1] == 0x04 && light_of(r, c) != Some([0; 3])), "full gas does not blink beside it");
            // Constant speed: no further report. Out of the car: the layer's colour, once.
            assert!(sent(&mut out, 1000, 3000, |ms| rev(ms, Some(0.99), None)).is_empty());
            let r = sent(&mut out, 3000, 4000, |ms| let_go(full(ms)));
            assert_eq!((r.len(), light_of(&r[0].1, c)), (1, Some([10, 20, 30])), "{len}");
            // The shift light alone: red at once, then dimmed and red in alternation, whatever is configured for the pedals; then the
            // layer's colour.
            let mut out = lit_pad(id, len, c);
            assert!(sent(&mut out, 0, 500, |ms| rev(ms, None, Some(0.80))).is_empty());
            let r = sent(&mut out, 500, 1400, |ms| rev(ms, None, Some(0.95)));
            let colours: Vec<_> = r.iter().map(|(_, r)| light_of(r, c).unwrap()).collect();
            assert_eq!(colours, [light::RED, [63, 0, 0], light::RED, [63, 0, 0]], "{len}");
            assert!(r.windows(2).all(|w| w[1].0 - w[0].0 >= 220), "{len}: under 3 a second");
            let r = sent(&mut out, 1400, 2500, |ms| rev(ms, None, Some(0.50)));
            assert_eq!((r.len(), light_of(&r[0].1, c)), (1, Some([10, 20, 30])), "{len}");
            // Without gears the light is steady: on once, off once.
            let mut out = lit_pad(id, len, c);
            let flat = |ms: u64, share: f32| By { rev: Some(light::Rev { t: None, near: None, flat: Some(share) }), ..let_go(full(ms)) };
            assert!(sent(&mut out, 0, 500, |ms| flat(ms, 0.8)).is_empty(), "{len}");
            let r = sent(&mut out, 500, 2500, |ms| flat(ms, 0.97));
            assert_eq!((r.len(), light_of(&r[0].1, c)), (1, Some(light::RED)), "{len}");
            let r = sent(&mut out, 2500, 3500, |ms| flat(ms, 0.5));
            assert_eq!((r.len(), light_of(&r[0].1, c)), (1, Some([10, 20, 30])), "{len}");
            // The brake blinks in the colour of the engine speed.
            let by_low = light::tint(0.45, light::Look::default().revs);
            let mut out = lit_pad(id, len, c);
            let look = light::Look { braking: None, ..light::Look::default() };
            let braked = |ms| By { look, now: feel::Now { pulls: [255, 0], titles: [Some(crate::trigger::Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1])), None], ..full(0).now }, ..rev(ms, Some(0.45), None) };
            let r = sent(&mut out, 0, 400, braked);
            let colours: Vec<_> = r.iter().map(|(_, r)| light_of(r, c).unwrap()).collect();
            assert_eq!(colours, [[0; 3], by_low], "{len}");
        }
        // Another mod controls the light bar: nothing is sent.
        let mut out = lit_pad(2, 64, 1);
        assert!(sent(&mut out, 0, 1000, |ms| By { owner: Some("DualSense+"), ..rev(ms, Some(1.0), Some(1.0)) }).is_empty());
    }

    /// Colours that the controller has received, with the time of each: `r` without the reports that do not set the light bar.
    fn colours(r: &[(u64, Vec<u8>)]) -> Vec<(u64, [u8; 3])> {
        r.iter().filter_map(|(ms, r)| Some((*ms, light_of(r, 1)?))).collect()
    }

    /// The colour at the time `ms`.
    fn colour_at(all: &[(u64, [u8; 3])], ms: u64) -> [u8; 3] {
        all.iter().rfind(|a| a.0 <= ms).map_or([0; 3], |a| a.1)
    }

    /// The player lights that the controller has received, with the time of each change.
    fn lights(r: &[(u64, Vec<u8>)]) -> Vec<(u64, u8)> {
        r.iter().filter(|(_, r)| r[2] & LEDS != 0).map(|(ms, r)| (*ms, r[44] & 0x1F)).collect()
    }

    /// A car in gear with the engine at the speed `t` (0 to 1) and the pedals pressed to `pulls`, with the default look.
    fn drives(ms: u64, t: f32, pulls: [u8; 2]) -> By {
        const BRAKE: crate::trigger::Trigger = crate::trigger::Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1]);
        let now = feel::Now { in_vehicle: true, titles: [Some(BRAKE), None], rolls: crate::ride::Rolls::Forward, pulls, ..feel::Now::default() };
        By { now, level: 0, colours: true, runs: true, rev: Some(light::Rev { t: Some(t), near: None, flat: None }), ..full(ms) }
    }

    /// Braking makes the colour of the engine speed darker from half of the travel on; with the ABS it flashes.
    #[test]
    fn the_brake_dims_the_engine_speed() {
        let _one = serial();
        let look = light::Look::default();
        let low = light::tint(0.0, look.revs);
        let mut out = lit_pad(2, 64, 1);
        let pressed = |ms: u64| match ms { 0..500 => 120, 500..1500 => 191, 1500..2500 => 255, _ => 0 };
        let all = colours(&sent(&mut out, 0, 4000, |ms| drives(ms, 0.1, [pressed(ms), 0])));
        assert_eq!([400, 1400, 2400, 3900].map(|ms| colour_at(&all, ms)), [low, light::dim(low, 58), light::dim(low, 15), low], "{all:?}");
        // Dark within 0.15 s and back within 0.8 s, apart from the interval between two reports.
        assert!(colour_at(&all, 1600) == light::dim(low, 15) && colour_at(&all, 2900) != low && colour_at(&all, 3330) == low, "{all:?}");
        assert!(all.len() < 60, "{}", all.len());
        // Not in reverse, nor while the wheels spin on the spot, nor with the option off.
        for other in [
            |by: By| By { now: feel::Now { titles: [Some(crate::trigger::Trigger::Off), None], ..by.now }, ..by },
            |by: By| By { now: feel::Now { burnout: true, ..by.now }, ..by },
            |by: By| By { look: light::Look { braking: None, ..by.look }, ..by },
        ] {
            let mut out = lit_pad(2, 64, 1);
            assert_eq!(colours(&sent(&mut out, 0, 1000, |ms| other(drives(ms, 0.1, [255, 0])))).len(), 1);
        }
        // The ABS works from 1 s to 1.7 s: dark at once, though L2 is not at its end, and three phases of 0.3 s, the last one of
        // which goes on after its end.
        let mut out = lit_pad(2, 64, 1);
        let abs = |ms: u64| { let by = drives(ms, 0.1, [200, 0]); By { now: feel::Now { abs: (1000..1700).contains(&ms), ..by.now }, ..by } };
        let all = colours(&sent(&mut out, 0, 4000, abs));
        let [dark, lit, eased] = [light::dim(low, 15), light::dim(light::full(low), 80), light::dim(low, 52)];
        assert_eq!([950, 1100, 1250, 1400, 1550, 1700, 1850, 3000].map(|ms| colour_at(&all, ms)), [eased, lit, lit, dark, dark, lit, lit, eased], "{all:?}");
        let mut out = lit_pad(2, 64, 1);
        let steady = |by: By| By { look: light::Look { braking: Some(light::Braking { flashes: false }), ..by.look }, ..by };
        assert_eq!(colours(&sent(&mut out, 1000, 1700, |ms| steady(abs(ms)))).last().unwrap().1, eased, "without the flashes the ABS changes nothing");
        // No shift light while the player brakes, but as soon as the brake is released.
        let mut out = lit_pad(2, 64, 1);
        let near = |ms: u64| By { rev: Some(light::Rev { t: Some(1.0), near: Some(0.97), flat: None }), ..drives(ms, 1.0, [if ms < 2000 { 200 } else { 0 }, 0]) };
        let all = colours(&sent(&mut out, 0, 4500, near));
        let blinks = |from: u64, to: u64| all.iter().filter(|a| (from..to).contains(&a.0) && a.1 == [63, 0, 0]).count();
        assert_eq!((blinks(0, 2000), blinks(3000, 4500) > 2), (0, true), "{all:?}");
    }

    /// The handbrake has the place of the low revs at a standstill; higher revs take over.
    #[test]
    fn the_handbrake_shines_until_the_engine_speeds_up() {
        let _one = serial();
        let look = light::Look::default();
        let yellow = light::PALETTE[4];
        let hand = |ms, t| By { hand: true, ..drives(ms, t, [0, 0]) };
        for (t, is) in [(0.0, yellow), (0.4, yellow), (0.72, light::PALETTE[2]), (1.0, light::RED), (0.585, light::mix(yellow.map(f32::from), light::PALETTE[2].map(f32::from), 0.5))] {
            let mut out = lit_pad(2, 64, 1);
            assert_eq!(colours(&sent(&mut out, 0, 300, |ms| hand(ms, t))).last().unwrap().1, is, "{t}");
        }
        // Without the colours of the engine speed: alone, while the engine runs. Without its own colour: nothing.
        let alone = |ms, runs| By { hand: true, runs, colours: false, rev: None, ..drives(ms, 0.0, [0, 0]) };
        let mut out = lit_pad(2, 64, 1);
        assert_eq!(colours(&sent(&mut out, 0, 300, |ms| alone(ms, true))).iter().map(|a| a.1).collect::<Vec<_>>(), [yellow]);
        assert_eq!(colours(&sent(&mut out, 300, 600, |ms| By { hand: false, ..alone(ms, true) })).iter().map(|a| a.1).collect::<Vec<_>>(), [[10, 20, 30]], "then the layer's colour");
        let mut out = lit_pad(2, 64, 1);
        assert!(colours(&sent(&mut out, 0, 300, |ms| alone(ms, false))).is_empty());
        let mut out = lit_pad(2, 64, 1);
        let off = |ms| By { look: light::Look { handbrake: None, ..look }, ..hand(ms, 0.0) };
        assert_eq!(colours(&sent(&mut out, 0, 300, off)).last().unwrap().1, light::tint(0.0, look.revs));
    }

    /// As an engine has started, the gauges run through their range once.
    #[test]
    fn the_gauges_are_checked_as_the_engine_starts() {
        use crate::watch::Seen;
        let _one = serial();
        let look = light::Look::default();
        let tank = light::Fuel { share: 390, fills: false };
        // The engine is started for one second; its speed is known shortly after that.
        let starts = |ms: u64, from: u64| {
            let by = drives(ms, 0.1, [0, 0]);
            let starting = (ms < from + 1000).then_some(feel::Start::Car);
            By { now: feel::Now { starting, ..by.now }, runs: ms >= from + 1000, rev: by.rev.filter(|_| ms >= from + 1100), starry: true, tank: Some(tank), fuel: Some(tank), ..by }
        };
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 4000, |ms| starts(ms, 0));
        let (all, leds) = (colours(&r), lights(&r));
        assert_eq!(colour_at(&all, 990), [0; 3], "{all:?}");
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 45);
        for (ms, t) in [(1030, 0.0), (1420, 0.7), (1610, 1.0), (1800, 0.7), (2190, 0.0)] {
            assert!(near(colour_at(&all, ms), light::tint(t, look.revs)), "{ms}: {all:?}");
        }
        assert_eq!(colour_at(&all, 3900), light::tint(0.1, look.revs));
        // The player lights: the fuel, then all at once, then out from the right down to the fuel again.
        assert_eq!(leds.iter().map(|l| l.1).collect::<Vec<_>>(), [0b00011, 0b11111, 0b01111, 0b00111, 0b00011], "{leds:?}");
        assert!((1000..1040).contains(&leds[1].0) && (1780..1850).contains(&leds[2].0) && (2190..2240).contains(&leds[4].0), "{leds:?}");
        // The engine was running already, the option is off, or the player got out during the start: nothing.
        let runs = |by: By| By { now: feel::Now { starting: None, ..by.now }, runs: true, ..by };
        // On a motorcycle a start is stated nevertheless; the engine speed is read a moment after the player has mounted it.
        let mounted = |by: By| By { now: feel::Now { starting: by.now.starting.map(|_| feel::Start::Bike), kind: Kind::Motorcycle, ..by.now }, runs: by.at >= t0() + Duration::from_millis(50), ..by };
        let off = |by: By| By { look: light::Look { gauges: false, ..by.look }, ..by };
        let gone = |by: By| By { now: feel::Now { in_vehicle: by.now.starting.is_some(), ..by.now }, rev: None, fuel: None, tank: None, ..by };
        // A start that the title states for some frames only, and one that is given up.
        let short = |by: By| By { now: feel::Now { starting: by.now.starting.filter(|_| by.at < t0() + Duration::from_millis(60)), ..by.now }, ..by };
        let given_up = |by: By| By { runs: false, rev: None, ..by };
        for other in [runs, mounted, off, gone, short, given_up] {
            let mut out = lit_pad(2, 64, 1);
            let r = sent(&mut out, 0, 3000, |ms| other(starts(ms, 0)));
            assert!(!lights(&r).iter().any(|l| l.1 == 31) && !colours(&r).iter().any(|a| near(a.1, light::RED)), "{r:?}");
        }
        // A car that the police know: the check waits until the warning is over, and the stars have the player lights.
        let mut out = lit_pad(2, 64, 1);
        let warned = |ms: u64| By { seen: Seen { known: (800..1800).contains(&ms), stars: 2, ..Seen::default() }, ..starts(ms, 0) };
        let r = sent(&mut out, 0, 4500, warned);
        let all = colours(&r);
        let police: Vec<_> = all.iter().filter(|a| (800..1800).contains(&a.0)).map(|a| a.1).collect();
        assert_eq!(police, [look.police[0], look.police[1], look.police[0], look.police[1], look.police[0], look.police[1]], "{all:?}");
        assert!(near(colour_at(&all, 2480), light::RED) && colour_at(&all, 4400) == light::tint(0.1, look.revs), "{all:?}");
        assert_eq!(lights(&r).iter().map(|l| l.1).collect::<Vec<_>>(), [0b11000]);
        // Another effect lasts too long: no check afterwards.
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 9000, |ms| By { seen: Seen { police: if ms < 6000 { crate::watch::Police::See } else { crate::watch::Police::None }, ..Seen::default() }, ..starts(ms, 0) });
        assert!(!lights(&r).iter().any(|l| l.1 == 31) && colours(&r).iter().filter(|a| a.0 > 6300).count() == 0);
    }

    /// The light bar is dark for the moment of a gear change on the gas.
    #[test]
    fn a_gear_change_cuts_the_light() {
        let _one = serial();
        let shifts = |ms: u64, pulls: [u8; 2]| {
            let by = drives(ms, 0.6, pulls);
            let shift = match ms { 1000..1070 => Some((Phase::Release, true)), 1070..1115 => Some((Phase::Snap, true)), 1115..1180 => Some((Phase::Buzz, true)), _ => None };
            By { now: feel::Now { shift, ..by.now }, ..by }
        };
        let own = light::tint(0.6, light::Look::default().revs);
        let mut out = lit_pad(2, 64, 1);
        let all = colours(&sent(&mut out, 0, 2000, |ms| shifts(ms, [0, 200])));
        assert_eq!(all.iter().map(|a| a.1).collect::<Vec<_>>(), [own, [0; 3], own]);
        assert!((1000..1015).contains(&all[1].0) && (1070..1085).contains(&all[2].0), "{all:?}");
        // Off the gas, while braking, and with the option off.
        for pulls in [[0, 0], [200, 90]] {
            let mut out = lit_pad(2, 64, 1);
            assert!(!colours(&sent(&mut out, 0, 2000, |ms| shifts(ms, pulls))).iter().any(|a| a.1 == [0; 3]), "{pulls:?}");
        }
        let mut out = lit_pad(2, 64, 1);
        let off = |ms| { let by = shifts(ms, [0, 200]); By { look: light::Look { cuts: false, ..by.look }, ..by } };
        assert_eq!(colours(&sent(&mut out, 0, 2000, off)).len(), 1);
    }

    /// While the police search, the light bar and the stars blink together: slower and darker towards the edge of the area.
    #[test]
    fn the_search_blinks_slower_towards_the_edge() {
        use crate::watch::{Police, Seen};
        let _one = serial();
        let look = light::Look::default();
        let search = |ms: u64, apart: Option<u8>, look| By { look, starry: true, seen: Seen { police: Police::Search, lost: true, stars: 3, apart, ..Seen::default() }, ..let_go(full(ms)) };
        // In the middle until 3 s, then at the edge.
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 12_000, |ms| search(ms, Some(if ms < 3000 { 0 } else { 100 }), look));
        let [first, second] = look.police;
        let is: Vec<_> = colours(&r);
        assert_eq!(is.iter().map(|a| a.1).collect::<Vec<_>>(), [light::dim(first, 80), light::dim(second, 80), light::dim(first, 80), light::dim(second, 20), light::dim(first, 20), light::dim(second, 20), light::dim(first, 20)]);
        let at: Vec<u64> = is.iter().map(|a| a.0).collect();
        for (ms, want) in at.iter().zip([0, 1200, 2400, 3600, 6000, 8400, 10_800]) {
            assert!(ms.abs_diff(want) <= 30, "{at:?}");
        }
        let leds = lights(&r);
        assert_eq!(leds.iter().map(|l| l.1).collect::<Vec<_>>(), [0b11100, 0, 0b11100, 0, 0b11100, 0, 0b11100]);
        assert!(leds.iter().zip(&at).all(|(l, at)| l.0.abs_diff(*at) <= 20), "together: {leds:?} {at:?}");
        // Without a distance, or with the option off: as before.
        for (apart, look) in [(None, look), (Some(100), light::Look { edge: None, ..look })] {
            let mut out = lit_pad(2, 64, 1);
            let all = colours(&sent(&mut out, 0, 4000, |ms| search(ms, apart, look)));
            assert_eq!(all.iter().map(|a| a.1).collect::<Vec<_>>(), [first, second, first, second]);
        }
    }

    /// The headlights of oncoming vehicles: one flash of 200 ms with a soft end each, over the engine speed and the turn signals,
    /// but not over the police.
    #[test]
    fn flashed_headlights_are_answered() {
        use crate::watch::{Police, Seen};
        let _one = serial();
        let look = light::Look { order: light::EFFECTS, ..light::Look::default() };
        let beams = |ms: u64, at: &[(u64, u8)]| at.iter().zip(1u8..).find(|((from, _), _)| (*from..from + light::FLARES).contains(&ms)).map(|(&(from, bright), n)| (n, ms - from, bright));
        let (near, far) = (light::dim(light::PALETTE[21], 100), light::dim(light::PALETTE[21], 55));
        let seen = |ms: u64| Seen { beams: beams(ms, &[(1000, 100), (1400, 55), (3000, 100)]), ..Seen::default() };
        let mut out = lit_pad(2, 64, 1);
        let all = colours(&sent(&mut out, 0, 5000, |ms| By { look, seen: seen(ms), ..let_go(full(ms)) }));
        assert_eq!([1010, 1070, 1390, 1410, 1470, 3010].map(|ms| colour_at(&all, ms)), [near, near, [10, 20, 30], far, far, near], "{all:?}");
        assert!(all.iter().any(|a| (1100..1200).contains(&a.0) && a.1[0] > 20 && a.1[0] < 240), "a soft end: {all:?}");
        assert!(all.last().unwrap().1 == [10, 20, 30] && all.last().unwrap().0 < 3300, "{all:?}");
        // The turn signals and the colours of the engine speed return after it.
        let blinks = |ms: u64| Some(ms / 400 % 2 == 0);
        let mut out = lit_pad(2, 64, 1);
        let all = colours(&sent(&mut out, 0, 5000, |ms| By { look, signals: blinks(ms), seen: Seen { beams: beams(ms, &[(2500, 100)]), ..Seen::default() }, ..let_go(full(ms)) }));
        assert!(colour_at(&all, 2520) == near && all.iter().any(|a| a.0 > 2800 && a.1 == light::AMBER), "{all:?}");
        // During a chase, and while the player dies, it is not shown.
        for seen in [Seen { police: Police::See, stars: 3, ..Seen::default() }, Seen { dead: true, ..Seen::default() }] {
            let mut out = lit_pad(2, 64, 1);
            let all = colours(&sent(&mut out, 0, 3000, |ms| By { look, seen: Seen { beams: beams(ms, &[(1000, 100), (2000, 100)]), ..seen }, ..let_go(full(ms)) }));
            assert!(all.iter().all(|a| a.1 != near), "{all:?}");
        }
    }

    /// Focus, a stun, and flashes in slow motion.
    #[test]
    fn slow_motion_and_a_stun_are_shown() {
        use crate::watch::{Police, Seen};
        let _one = serial();
        let look = light::Look { order: light::EFFECTS, ..light::Look::default() };
        let idle = |ms: u64, seen: Seen| By { look, seen, ..let_go(full(ms)) };
        // Focus runs out within 5 s: ever darker, before adrenaline, after a hit.
        let mut out = lit_pad(2, 64, 1);
        let focus = |ms: u64| Some(Some(100 - (ms / 50).min(100) as u8));
        let flash = |ms: u64| (2000..2700).contains(&ms).then_some((1, light::Flash::Killed, false));
        let all = colours(&sent(&mut out, 0, 5000, |ms| idle(ms, Seen { focus: focus(ms), flash: flash(ms), adrenaline: true, police: Police::Search, ..Seen::default() })));
        assert_eq!((colour_at(&all, 10), colour_at(&all, 4990)), (look.focus, light::dim(look.focus, 15)), "{all:?}");
        assert!(all.iter().any(|a| a.1 == light::RED && a.0 < 2020), "the hit is not held back: {all:?}");
        // The flash of a hit by the clock of the game: three times as long.
        let mut out = lit_pad(2, 64, 1);
        let slow = |ms: u64| Seen { flash: (ms < 2100).then_some((1, light::Flash::Killed, false)), event_ms: Some(5000 + ms / 3), ..Seen::default() };
        let all = colours(&sent(&mut out, 0, 3000, |ms| idle(ms, slow(ms))));
        assert!(colour_at(&all, 850) == light::RED && colour_at(&all, 1400) == [0; 3] && all.last().unwrap().1 == [10, 20, 30], "{all:?}");
        // A stun is shown over everything but death and a flashbang.
        let mut out = lit_pad(2, 64, 1);
        let stun = |ms: u64| (500..2300).contains(&ms).then(|| (0, ms - 500, if ms < 2000 { 0 } else { ((ms - 2000) / 30) as u8 }));
        let all = colours(&sent(&mut out, 0, 4000, |ms| idle(ms, Seen { shock: stun(ms), weak: true, police: Police::See, ..Seen::default() })));
        assert!(all.iter().any(|a| (500..540).contains(&a.0) && a.1[1] > 200), "{all:?}");
        assert!(all.iter().filter(|a| (540..2000).contains(&a.0)).all(|a| a.1[2] > a.1[0]), "{all:?}");
        assert!(all.iter().filter(|a| a.0 > 2400).all(|a| a.1[1] == 0 && a.1[2] == 0), "low health again: {all:?}");
    }

    /// The fuel on the player lights, below the stars, and off on foot.
    #[test]
    fn the_player_lights_are_a_fuel_gauge() {
        use crate::watch::Seen;
        let _one = serial();
        let by = |ms: u64, share: Option<u16>, stars: u8| By { starry: true, fuel: share.map(|share| light::Fuel { share, fills: false }), seen: Seen { stars, ..Seen::default() }, ..let_go(full(ms)) };
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 1000, |ms| by(ms, Some(650), 0));
        assert_eq!((lights(&r)[0].1, r.len(), r[0].1[1 + 38] & 0x01, r[0].1[1 + 42]), (0b01111, 1, 0x01, 0), "once, at full brightness");
        assert_eq!(lights(&sent(&mut out, 1000, 2000, |ms| by(ms, Some(590), 0))).iter().map(|l| l.1).collect::<Vec<_>>(), [0b00111]);
        assert_eq!(lights(&sent(&mut out, 2000, 3000, |ms| by(ms, Some(590), 2))).iter().map(|l| l.1).collect::<Vec<_>>(), [0b11000], "the stars come first");
        assert_eq!(lights(&sent(&mut out, 3000, 7000, |ms| by(ms, Some(60), 0))).iter().map(|l| l.1).collect::<Vec<_>>(), [1, 0, 1, 0], "it blinks once in two seconds");
        assert_eq!(lights(&sent(&mut out, 7000, 9000, |ms| by(ms, None, 0))).iter().map(|l| l.1).collect::<Vec<_>>(), [] as [u8; 0], "dark already");
        assert_eq!(lights(&sent(&mut out, 9000, 9500, |ms| by(ms, Some(1000), 0))).iter().map(|l| l.1).collect::<Vec<_>>(), [31]);
        assert_eq!(lights(&sent(&mut out, 9500, 9900, |ms| by(ms, None, 0))).iter().map(|l| l.1).collect::<Vec<_>>(), [0], "on foot");
    }

    /// With the stars enabled, no light is on without a star: the layer's player number would look like one.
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
            // The layer sets its player number again: it is not shown.
            let mut r = blank(id == 0x31, len);
            (r[c + 1], r[c + 43]) = (LEDS, 4);
            out.take(&mut r, c, &free(1100));
            assert_eq!(leds(&r), Some(0), "{len}");
            let two = |ms| By { seen: crate::watch::Seen { stars: 2, ..Default::default() }, ..free(ms) };
            assert_eq!(leds(&sent(&mut out, 1200, 1400, two)[0].1), Some(0b11000), "{len}");
            assert_eq!(leds(&sent(&mut out, 1400, 1600, free)[0].1), Some(0), "{len}: over");
            // The option is disabled: the player number is restored.
            assert_eq!(leds(&sent(&mut out, 1600, 1800, |ms| let_go(full(ms)))[0].1), Some(4), "{len}");
        }
    }

    /// The turn signals: the light bar is amber while their lamps are lit. The player lights are not changed.
    #[test]
    fn the_turn_signals_are_on_the_bar() {
        use crate::watch::{Police, Seen};
        let _one = serial();
        // The lamps change every 370 ms, lit first.
        let on = |ms: u64| By { signals: Some(ms / 370 % 2 == 0), ..let_go(full(ms)) };
        for (id, len, c) in SIZES {
            let shows = |r: &[(u64, Vec<u8>)]| {
                assert!(r.iter().all(|(_, r)| r[c + 1] & LEDS == 0), "{len}");
                r.iter().map(|(_, r)| light_of(r, c).unwrap()).collect::<Vec<_>>()
            };
            let (amber, theirs) = (light::AMBER, [10, 20, 30]);
            let mut out = lit_pad(id, len, c);
            let r = sent(&mut out, 0, 1300, on);
            assert_eq!(shows(&r), [amber, [0; 3], amber, [0; 3]], "{len}");
            for (_, r) in r.iter().filter(|_| c == 3) {
                assert_eq!(r[74..78], crc32(&[&[0xA2], &r[..74]]).to_le_bytes());
            }
            // Switched off: the layer's colour again, and nothing remains to be restored.
            assert_eq!(shows(&sent(&mut out, 1300, 2000, |ms| let_go(full(ms)))), [theirs], "{len}");
            assert!(out.farewell().is_none(), "{len}");
            // Switched off while the lamps are lit: the layer's colour again.
            sent(&mut out, 2220, 2400, on);
            assert_eq!(shows(&sent(&mut out, 2400, 2600, |ms| let_go(full(ms)))), [theirs], "{len}");
            // A report of the layer meanwhile gets the colour, with its player light unchanged.
            let mut out = lit_pad(id, len, c);
            let mut r = lit(id, len, c);
            r[c + 43] = 0x04;
            out.take(&mut r, c, &on(0));
            assert_eq!((light_of(&r, c), r[c + 43]), (Some(amber), 0x04), "{len}");
            // The police, low health, lightning, the shift light and the pause menu take precedence.
            for seen in [Seen { police: Police::See, ..Seen::default() }, Seen { weak: true, ..Seen::default() }, Seen { bolt: Some((1, true)), ..Seen::default() }] {
                let r = sent(&mut lit_pad(id, len, c), 0, 700, |ms| By { seen, ..on(ms) });
                assert!(!shows(&r).contains(&amber), "{len}: {seen:?}");
            }
            let limit = |ms| By { rev: Some(light::Rev { t: Some(1.0), near: Some(1.0), flat: None }), ..on(ms) };
            let paused = |ms| By { now: feel::Now { paused: true, ..full(ms).now }, ..on(ms) };
            for r in [sent(&mut lit_pad(id, len, c), 0, 2000, limit), sent(&mut lit_pad(id, len, c), 0, 2000, paused)] {
                assert!(!shows(&r).contains(&amber), "{len}");
            }
            // Over the flashlight.
            let torch = Seen { torch: true, ..Seen::default() };
            let r = sent(&mut lit_pad(id, len, c), 0, 2220, |ms| By { seen: torch, look: light::Look { order: light::EFFECTS, ..Default::default() }, ..on(ms) });
            assert_eq!(shows(&r), [amber, [0; 3]].repeat(3), "{len}");
            // Over the colours of the engine speed.
            for t in [0.45, 0.72, 1.0] {
                let r = sent(&mut lit_pad(id, len, c), 0, 700, |ms| By { rev: Some(light::Rev { t: Some(t), near: None, flat: None }), ..on(ms) });
                assert_eq!(shows(&r), [amber, [0; 3]], "{len}: {t}");
            }
            // Lamps that change faster than 3 times a second are not followed that fast.
            let r = sent(&mut lit_pad(id, len, c), 0, 5000, |ms| By { signals: Some(ms / 50 % 2 == 0), ..on(ms) });
            assert!(r.len() > 10 && r.windows(7).all(|w| w[6].0 - w[0].0 >= 1000), "{len}: {}", r.len());
        }
    }

    /// A configured default colour is shown whenever no effect is active, and the pedals blink in it. The layer's
    /// colour is restored when the setting is disabled or the mod is unloaded.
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
            // The layer sends its own colour again: it is replaced by the default colour.
            let mut r = lit(id, len, c);
            out.take(&mut r, c, &idle(1000));
            assert_eq!((light_of(&r, c), out.theirs), (Some(mine), Some([10, 20, 30])), "{len}");
            let r = sent(&mut out, 1010, 1600, |ms| By { look, ..full(ms) });
            assert_eq!(colours(&r)[..2], [[0; 3], mine], "{len}: blinks in it");
            assert_eq!(colours(&sent(&mut out, 1600, 2600, idle)).last().unwrap_or(&mine), &mine, "{len}");
            assert_eq!(colours(&out.farewell().map(|r| (0, r)).into_iter().collect::<Vec<_>>()), [[10, 20, 30]], "{len}: the mod leaves");
            assert_eq!(colours(&sent(&mut out, 2600, 3600, |ms| let_go(full(ms)))), [[10, 20, 30]], "{len}: off again");
            // The flashlight replaces the default colour.
            let torch = |ms| By { seen: crate::watch::Seen { torch: true, ..Default::default() }, ..idle(ms) };
            assert_eq!(colours(&sent(&mut out, 4000, 5000, torch)), [light::PALETTE[20]], "{len}");
        }
        // Black as the default colour and as the throttle's colour: it does not blink, and the layer's colour is not
        // shown.
        let mut out = lit_pad(2, 64, 1);
        let look = light::Look { base: Some([0; 3]), gas: Some([0; 3]), ..look };
        let r = sent(&mut out, 0, 1000, |ms| By { look, ..full(ms) });
        assert_eq!((r.len(), light_of(&r[0].1, 1)), (1, Some([0; 3])), "off: it does not blink");
        // A pedal that is configured to blink in the layer's colour does so even if the default colour is black.
        let r = sent(&mut out, 1000, 2000, |ms| By { look: light::Look { gas: None, ..look }, ..full(ms) });
        assert_eq!(r.iter().take(3).map(|r| light_of(&r.1, 1).unwrap()).collect::<Vec<_>>(), [[10, 20, 30], [0; 3], [10, 20, 30]]);
        let r = sent(&mut out, 2000, 2600, |ms| By { look: light::Look { gas: Some([0, 255, 0]), ..look }, ..full(ms) });
        assert_eq!(light_of(&r[0].1, 1), Some([0, 255, 0]));
        let mut out = lit_pad(2, 64, 1);
        assert!(sent(&mut out, 0, 1000, |ms| By { look, owner: Some("DualSense+"), ..let_go(full(ms)) }).is_empty());
    }

    /// Holding hands: two hearts in turn, only while no other effect is active. They keep their time, also when the light bar
    /// returns to them, and fade into the colour that follows.
    #[test]
    fn two_hearts_beat_where_nothing_else_is_shown() {
        use crate::watch::Seen;
        let _one = serial();
        let (lucias, base, torch) = (light::HEARTS[1].map(|v| (0.58 * f32::from(v)).round() as u8), [0, 0, 255], light::PALETTE[20]);
        let look = light::Look { base: Some(base), ..light::Look::default() };
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4);
        for (id, len, c) in SIZES {
            let mut out = lit_pad(id, len, c);
            // The colour of the light bar at each time.
            let mut shown: Vec<(u64, [u8; 3])> = Vec::new();
            let mut on = |from: u64, to: u64, by: &dyn Fn(u64) -> By| shown.extend(sent(&mut out, from, to, by).iter().map(|(ms, r)| (*ms, light_of(r, c).unwrap())));
            let idle = |ms| By { look, ..let_go(full(ms)) };
            let held = |ms: u64| By { seen: Seen { hands: ms.checked_sub(1000).map(|ms| (ms, 0)), ..Seen::default() }, ..idle(ms) };
            on(0, 1000, &idle);
            on(1000, 4000, &held);
            // The flashlight takes precedence.
            on(4000, 5350, &|ms| By { seen: Seen { torch: true, ..held(ms).seen }, ..held(ms) });
            on(5350, 8000, &held);
            // They let go: the light fades out.
            on(8000, 8800, &|ms| By { seen: Seen { hands: Some((ms - 1000, ((ms - 8000) / 80) as u8)), ..Seen::default() }, ..idle(ms) });
            on(8800, 10_000, &idle);
            let at = |ms| shown.iter().rev().find(|s| s.0 <= ms).unwrap().1;
            for s in [3200, 7200] {
                assert!(near(at(s), lucias), "{len}, at {s} ms: {:?}", at(s));
            }
            assert_eq!((at(990), at(5000), at(9900)), (base, torch, base), "{len}");
            // Neither at the beginning nor at the end does the colour change abruptly.
            for (from, to) in [(980, 4000), (7000, 9900)] {
                let steps: Vec<_> = shown.iter().filter(|s| (from..to).contains(&s.0)).collect();
                assert!(steps.len() > 30 && steps.windows(2).all(|w| w[0].1.iter().zip(w[1].1).all(|(a, b)| a.abs_diff(b) < 34)), "{len}: {steps:?}");
            }
            // Not shown in the pause menu.
            let mut out = lit_pad(id, len, c);
            let paused = |ms| By { now: feel::Now { paused: true, ..held(ms).now }, ..held(ms) };
            assert!(sent(&mut out, 1000, 3000, paused).iter().all(|(_, r)| light_of(r, c).is_none_or(|rgb| rgb == base)), "{len}");
        }
    }

    /// The wanted stars on the player lights, independent of the light bar; the layer's lights are restored afterwards.
    #[test]
    fn the_stars_are_on_the_player_lights() {
        use crate::watch::Seen;
        let _one = serial();
        let leds = |r: &[u8], c: usize| (r[c + 1] & LEDS != 0).then(|| r[c + 43] & 0x1F);
        let stars = |ms, stars, lost| By { seen: Seen { stars, lost, ..Seen::default() }, ..let_go(full(ms)) };
        for (id, len, c) in SIZES {
            let mut out = lit_pad(id, len, c);
            // The layer's first report sets its own player light (player 1).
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
            // A report of the layer meanwhile contains the stars.
            let mut r = lit(id, len, c);
            r[c + 43] = 0x04;
            out.take(&mut r, c, &stars(3000, 3, false));
            assert_eq!((leds(&r, c), light_of(&r, c)), (Some(0b11100), Some([10, 20, 30])), "{len}");
            // The police have lost the player: all stars blink slowly.
            let r = sent(&mut out, 3010, 6800, |ms| stars(ms, 3, true));
            assert_eq!(r.iter().map(|(_, r)| leds(r, c).unwrap()).collect::<Vec<_>>(), [0, 0b11100, 0], "{len}");
            // If the mod were unloaded now, the layer's lights would be restored.
            assert_eq!(leds(&out.farewell().unwrap(), c), Some(4), "{len}");
            let r = sent(&mut out, 6800, 7000, |ms| stars(ms, 0, false));
            assert_eq!((r.len(), leds(&r[0].1, c)), (1, Some(4)), "{len}: over");
            assert!(out.farewell().is_none(), "{len}");
            // The report did not arrive: it is sent again.
            let r = sent(&mut out, 7000, 7100, |ms| stars(ms, 5, false));
            out.lost(&r[0].1);
            let r = sent(&mut out, 7100, 7200, |ms| stars(ms, 5, false));
            assert_eq!((r.len(), leds(&r[0].1, c)), (1, Some(31)), "{len}");
            // A crime is only reported: the stars have the lowest brightness. The full one is restored when the police
            // arrive, and at the end.
            let level = |r: &[u8]| (r[c + 38] & 0x01 != 0).then(|| r[c + 42]);
            assert_eq!(level(&r[0].1), Some(0), "{len}: full, whatever the pad had");
            let mut out = lit_pad(id, len, c);
            let dimmed = |ms, dim| By { seen: Seen { stars: 2, dim, ..Seen::default() }, ..stars(ms, 0, false) };
            let dim = |ms| dimmed(ms, 2);
            let a = sent(&mut out, 0, 500, dim);
            assert_eq!((a.len(), leds(&a[0].1, c), level(&a[0].1), light_of(&a[0].1, c)), (1, Some(0b11000), Some(2), None), "{len}");
            assert_eq!(level(&out.farewell().unwrap()), Some(0), "{len}");
            // Entering the inner circle and leaving it again changes only the brightness.
            let mut near = with(out.last.clone());
            sent(&mut near, 0, 100, dim);
            let a = [sent(&mut near, 100, 200, |ms| dimmed(ms, 1)), sent(&mut near, 200, 300, dim)];
            assert_eq!(a.map(|a| (a.len(), leds(&a[0].1, c), level(&a[0].1))), [(1, Some(0b11000), Some(1)), (1, Some(0b11000), Some(2))], "{len}");
            let a = sent(&mut out, 500, 1000, |ms| stars(ms, 2, false));
            assert_eq!((a.len(), leds(&a[0].1, c), level(&a[0].1)), (1, Some(0b11000), Some(0)), "{len}");
            // Dimmed again. A report of the layer that sets only the brightness does not change that of the stars; one
            // that sets its own lights, at the moment the stars end, gets the brightness that the layer had set.
            sent(&mut out, 1000, 1500, dim);
            let report = |flags: [u8; 2], bright| { let mut r = lit(id, len, c); (r[c + 1], r[c + 38], r[c + 42], r[c + 43]) = (flags[0], flags[1], bright, 0x04); r };
            let mut r = report([0, 0x01], 1);
            out.take(&mut r, c, &dim(1500));
            assert_eq!((leds(&r, c), level(&r)), (Some(0b11000), Some(2)), "{len}: ours stays");
            let mut r = report([LEDS, 0], 9);
            out.take(&mut r, c, &stars(1505, 0, false));
            assert_eq!((leds(&r, c), level(&r)), (Some(4), Some(1)), "{len}: its lights, as bright as it had them");
            assert!(out.farewell().is_none(), "{len}");
            // Nothing has been dimmed yet: the layer's reports are unchanged.
            let mut out = lit_pad(id, len, c);
            let mut r = report([LEDS, 0x01], 2);
            let was = r.clone();
            seal(&mut r, c);
            out.take(&mut r, c, &stars(0, 0, false));
            assert_eq!(r[..c + 47], was[..c + 47], "{len}");
            // A layer that dims its lights: the stars have the full brightness all the same, and the layer's lights are
            // restored with theirs.
            let a = sent(&mut out, 5, 100, |ms| stars(ms, 3, false));
            assert_eq!((a.len(), leds(&a[0].1, c), level(&a[0].1)), (1, Some(0b11100), Some(0)), "{len}");
            let a = sent(&mut out, 100, 200, |ms| stars(ms, 0, false));
            assert_eq!((a.len(), leds(&a[0].1, c), level(&a[0].1)), (1, Some(4), Some(2)), "{len}");
            // Together with an effect of the light bar.
            let mut out = lit_pad(id, len, c);
            let r = sent(&mut out, 0, 100, |ms| By { seen: Seen { torch: true, stars: 2, ..Seen::default() }, ..stars(ms, 0, false) });
            assert_eq!((r.len(), leds(&r[0].1, c), light_of(&r[0].1, c)), (1, Some(0b11000), Some(light::PALETTE[20])), "{len}");
        }
        // Nothing is sent if the report is too short for the lights, while another mod controls the light bar, and
        // during a pause.
        let mut out = with(vec![2; 40]);
        assert!(sent(&mut out, 0, 1000, |ms| stars(ms, 3, false)).is_empty());
        let mut out = lit_pad(2, 64, 1);
        assert!(sent(&mut out, 0, 1000, |ms| By { owner: Some("DualSense+"), ..stars(ms, 3, false) }).is_empty());
        assert!(sent(&mut out, 1000, 2000, |ms| By { now: feel::Now { paused: true, ..full(0).now }, ..stars(ms, 3, false) }).is_empty());
    }

    /// The brightness setting applies to the layer's own colour and to every effect, and ends when the mod is unloaded.
    #[test]
    fn the_brightness_is_on_whatever_the_bar_shows() {
        use crate::watch::Seen;
        let _one = serial();
        let colours = |r: &[(u64, Vec<u8>)], c| r.iter().map(|(_, r)| light_of(r, c).unwrap()).collect::<Vec<_>>();
        for (id, len, c) in SIZES {
            let at = |bright, base| light::Look { bright, base, ..light::Look::default() };
            let idle = |ms, look| By { look, ..let_go(full(ms)) };
            let mut out = lit_pad(id, len, c);
            // The layer's colour (10, 20, 30): unchanged at 100%; at 50% a quarter of its light, sent once.
            assert!(sent(&mut out, 0, 500, |ms| idle(ms, at(100, None))).is_empty(), "{len}");
            assert_eq!(colours(&sent(&mut out, 500, 1500, |ms| idle(ms, at(50, None))), c), [[3, 5, 8]], "{len}");
            // The layer's next report has a different colour: it is dimmed in the report, but stored undimmed.
            let mut r = lit(id, len, c);
            r[c + 44..c + 47].copy_from_slice(&[200, 100, 0]);
            out.take(&mut r, c, &idle(1500, at(50, None)));
            assert_eq!((light_of(&r, c), out.theirs), (Some([50, 25, 0]), Some([200, 100, 0])), "{len}");
            // The mod is unloaded: the layer's colour at the layer's brightness.
            assert_eq!(out.farewell().and_then(|r| light_of(&r, c)), Some([200, 100, 0]), "{len}");
            // An effect, and the default colour after it: neither is dimmed twice.
            let red = |ms, look| By { seen: Seen { torch: true, ..Seen::default() }, ..idle(ms, light::Look { torch: [200; 3], ..look }) };
            assert_eq!(colours(&sent(&mut out, 1600, 2600, |ms| red(ms, at(50, Some([0, 0, 200])))), c), [[50; 3]], "{len}");
            assert_eq!(colours(&sent(&mut out, 2600, 3600, |ms| idle(ms, at(50, Some([0, 0, 200])))), c), [[0, 0, 50]], "{len}");
            assert_eq!(colours(&sent(&mut out, 3600, 4600, |ms| idle(ms, at(0, None))), c), [[0; 3]], "{len}: 0%");
            assert_eq!(colours(&sent(&mut out, 4600, 5600, |ms| idle(ms, at(100, None))), c), [[200, 100, 0]], "{len}: 100%, the layer's");
            // Nothing is dimmed while another mod controls the light bar.
            assert!(sent(&mut out, 5600, 6600, |ms| By { owner: Some("DualSense+"), ..idle(ms, at(20, None)) }).is_empty(), "{len}");
        }
        // The blinking keeps its timing and its proportions; only the brightness is lower.
        let run = |bright| {
            let mut out = lit_pad(2, 64, 1);
            let look = light::Look { bright, gas: Some([200, 0, 0]), ..light::Look::default() };
            sent(&mut out, 0, 3000, |ms| By { look, ..full(ms) }).iter().map(|(ms, r)| (*ms, light_of(r, 1).unwrap()[0])).collect::<Vec<_>>()
        };
        let (all, half) = (run(100), run(50));
        assert!(all.len() > 8 && half == all.iter().map(|&(ms, v)| (ms, if v == 0 { 0 } else { 50 })).collect::<Vec<_>>(), "{half:?}");
    }

    /// A storm: the default colour goes dark, the flashes are shown over it, and it returns afterwards.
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
                // Distant lightning that is not visible: the colour fades out within a second and stays dark.
                let r = sent(&mut out, 1000, 9000, |ms| idle(ms, true, None));
                let went = colours(&r, c);
                assert!(r.len() <= 16 && r.last().unwrap().0 <= 2010 && went.last() == Some(&[0; 3]), "{len}: {went:?}");
                assert!(went.windows(2).all(|w| (0..3).all(|i| w[1][i] <= w[0][i])), "{len}: {went:?}");
                // A visible flash: white, fading to dark, and nothing else.
                let r = sent(&mut out, 9000, 12_000, |ms| idle(ms, true, (ms < 9720).then_some((1, true))));
                let flash = colours(&r, c);
                assert!(flash[0] == [200; 3] && flash.last() == Some(&[0; 3]) && flash.iter().all(|f| f[0] == f[1] && f[1] == f[2]), "{len}: {flash:?}");
                // The storm ends: the colour returns within three seconds, then no further report is sent.
                let r = sent(&mut out, 40_000, 50_000, |ms| idle(ms, false, None));
                let back = colours(&r, c);
                assert!(r.len() <= 17 && back.last() == Some(&own), "{len}: {back:?}");
                assert!(back.windows(2).all(|w| (0..3).all(|i| w[1][i] >= w[0][i])), "{len}: {back:?}");
                // The first flash of a storm covers the change: the old colour is not shown after it.
                let r = sent(&mut out, 60_000, 63_000, |ms| idle(ms, true, (ms < 60_720).then_some((2, true))));
                let first = colours(&r, c);
                assert!(first[0] == [200; 3] && first.last() == Some(&[0; 3]) && first.iter().all(|f| f[0] == f[1] && f[1] == f[2]), "{len}: {first:?}");
                // An effect during the storm is shown as usual, then the bar is dark again.
                let torch = |ms| By { seen: Seen { storm: true, torch: true, ..Seen::default() }, ..idle(ms, true, None) };
                assert_eq!(colours(&sent(&mut out, 63_000, 64_000, torch), c), [light::PALETTE[20]], "{len}");
                assert_eq!(colours(&sent(&mut out, 64_000, 65_000, |ms| idle(ms, true, None)), c), [[0; 3]], "{len}");
                assert_eq!(out.farewell().and_then(|r| light_of(&r, c)), Some([160, 80, 0]), "{len}: the mod leaves");
            }
        }
    }

    /// Boats and aircraft: the colours of the throttle, according to its travel, and the beacon.
    #[test]
    fn the_throttle_and_the_beacon_are_shown() {
        use crate::light::Craft::{Beacon, Throttle};
        let _one = serial();
        let colours = |r: &[(u64, Vec<u8>)], c| r.iter().map(|(_, r)| light_of(r, c).unwrap()).collect::<Vec<_>>();
        for (id, len, c) in SIZES {
            let look = light::Look { base: Some([0; 3]), throttle: [[200, 0, 0], [0, 0, 200]], beacon: [240, 0, 0], ..light::Look::default() };
            let fly = |ms, craft, pulls| By { look, craft, now: feel::Now { pulls, kind: crate::ride::Kind::Helicopter, ..full(0).now }, ..full(ms) };
            let mut out = lit_pad(id, len, c);
            // Disabled: dark as on foot, whatever is pulled.
            assert_eq!(colours(&sent(&mut out, 0, 1000, |ms| fly(ms, None, [0, 255])), c), [[0; 3]], "{len}");
            assert!(sent(&mut out, 1000, 2000, |ms| fly(ms, Some(Throttle), [0, 0])).is_empty(), "{len}: not pulled");
            // R2 at half, then at full travel: the light only gets brighter, and no report is sent while the travel is
            // constant.
            let half = colours(&sent(&mut out, 2000, 3000, |ms| fly(ms, Some(Throttle), [0, 128])), c);
            let whole = colours(&sent(&mut out, 3000, 4000, |ms| fly(ms, Some(Throttle), [0, 255])), c);
            assert_eq!((half.last(), whole.last()), (Some(&[0, 0, 100]), Some(&[0, 0, 200])), "{len}: {half:?} {whole:?}");
            assert!(half.iter().chain(&whole).collect::<Vec<_>>().windows(2).all(|w| w[0][2] < w[1][2]), "{len}");
            assert!(sent(&mut out, 4000, 6000, |ms| fly(ms, Some(Throttle), [0, 255])).is_empty(), "{len}");
            // L2 instead: its colour replaces the other one within 300 ms. Released: dark again.
            assert_eq!(colours(&sent(&mut out, 6000, 6300, |ms| fly(ms, Some(Throttle), [255, 0])), c).last(), Some(&[200, 0, 0]), "{len}");
            let r = colours(&sent(&mut out, 6300, 9000, |ms| fly(ms, Some(Throttle), [0, 0])), c);
            assert!(r.last() == Some(&[0; 3]) && r.len() > 10, "{len}: {r:?}");
            // The beacon: one flash per second, dark in between.
            let r = sent(&mut out, 10_000, 16_000, |ms| fly(ms, Some(Beacon), [0, 255]));
            let rises: Vec<_> = r.iter().filter(|(_, r)| light_of(r, c) == Some([240, 0, 0])).map(|(ms, _)| *ms).collect();
            assert!(rises.len() == 6 && rises.windows(2).all(|w| (990..=1015).contains(&(w[1] - w[0]))), "{len}: {rises:?}");
            // Another mod controls the light bar: nothing is sent.
            assert!(sent(&mut lit_pad(id, len, c), 0, 3000, |ms| By { owner: Some("DualSense+"), ..fly(ms, Some(Beacon), [0, 255]) }).is_empty(), "{len}");
        }
    }

    /// Under water its colour gradually replaces the default one; a storm has no effect there.
    #[test]
    fn the_waters_colour_is_the_bars_ground() {
        use crate::watch::Seen;
        let _one = serial();
        let colours = |r: &[(u64, Vec<u8>)], c| r.iter().map(|(_, r)| light_of(r, c).unwrap()).collect::<Vec<_>>();
        let cyan = [0, 160, 160];
        for (id, len, c) in SIZES {
            for (base, own) in [(None, [10, 20, 30]), (Some([0; 3]), [0; 3])] {
                let look = light::Look { base, bolt: [200; 3], ..light::Look::default() };
                let at = |ms, under: bool, seen| By { look, water: under.then_some(cyan), seen, ..let_go(full(ms)) };
                let storm = Seen { storm: true, ..Seen::default() };
                let mut out = lit_pad(id, len, c);
                let _ = sent(&mut out, 0, 500, |ms| at(ms, false, Seen::default()));
                assert_eq!(out.shown, Some(own), "{len}");
                let r = sent(&mut out, 1000, 3000, |ms| at(ms, true, Seen::default()));
                let went = colours(&r, c);
                assert!(r.len() <= 17 && r.last().unwrap().0 <= 1720 && went.last() == Some(&cyan), "{len}: {went:?}");
                assert!(went.windows(2).all(|w| w[1][1] >= w[0][1]), "{len}: {went:?}");
                // A storm: no change.
                assert!(sent(&mut out, 3000, 5000, |ms| at(ms, true, storm)).is_empty(), "{len}");
                // A flash of lightning, then an effect: the water colour returns after each.
                let r = colours(&sent(&mut out, 5000, 7000, |ms| at(ms, true, Seen { bolt: (ms < 5720).then_some((1, true)), ..Seen::default() })), c);
                assert!(r[0] == [200; 3] && r.last() == Some(&cyan), "{len}: {r:?}");
                let r = colours(&sent(&mut out, 7000, 9000, |ms| at(ms, true, Seen { torch: ms < 8000, ..Seen::default() })), c);
                assert_eq!(r, [light::PALETTE[20], cyan], "{len}");
                // At the surface the previous colour returns, and nothing further is sent.
                let r = sent(&mut out, 9000, 12_000, |ms| at(ms, false, Seen::default()));
                assert_eq!(colours(&r, c).last(), Some(&own), "{len}");
                assert!(sent(&mut out, 12_000, 14_000, |ms| at(ms, false, Seen::default())).is_empty(), "{len}");
            }
        }
    }

    /// While the air runs out, the bar flashes over the colour of the water at the present depth, which is dimmer between the
    /// flashes and returns with new air. The police do not cover it, low health does.
    #[test]
    fn the_air_that_runs_out_flashes_over_the_water() {
        use crate::watch::{Police, Seen};
        let _one = serial();
        for (id, len, c) in SIZES {
            // The player dives deeper meanwhile.
            let deep = |ms: u64| light::deep([0, 160, 160], 5.0 + ms as f32 / 200.0, 40.0);
            let at = |ms: u64, seen| By { look: light::Look::default(), water: Some(deep(ms)), seen, ..let_go(full(ms)) };
            let mut out = lit_pad(id, len, c);
            let _ = sent(&mut out, 0, 2000, |ms| at(ms, Seen::default()));
            for (none, from) in [(false, 2000), (true, 8000)] {
                let every = if none { 800 } else { 1500 };
                let low = |ms: u64| Seen { air: Some(((ms - from) % every, none)), police: Police::See, ..Seen::default() };
                let shown: Vec<(u64, [u8; 3])> = sent(&mut out, from, from + 6000, |ms| at(ms, low(ms))).into_iter().map(|(ms, r)| (ms, light_of(&r, c).unwrap())).collect();
                let high = |ms: u64| shown.iter().filter(|(t, _)| (ms..ms + 300).contains(t)).map(|(_, rgb)| rgb[0]).max().unwrap_or(0);
                let last = |ms: u64| shown.iter().rfind(|(t, _)| *t < ms).unwrap().1;
                for n in 1..6000 / every {
                    let begins = from + n * every;
                    assert!(high(begins) >= light::AIR[usize::from(none)][0] - 5, "{len}, {none}, {n}: {shown:?}");
                    let (is, water) = (last(begins + every - 20), deep(begins + every - 20).map(|v| (light::BETWEEN * f32::from(v)) as u8));
                    assert!((0..3).all(|i| is[i].abs_diff(water[i]) <= 12), "{len}, {none}, {n}: {is:?} {water:?}");
                }
                assert!(shown.iter().all(|(_, rgb)| none || rgb[2] >= rgb[0]) && shown.iter().all(|(_, rgb)| !none || rgb[1] <= 160), "{shown:?}");
            }
            // Low health: its own red; and with air again nothing is left of it.
            let r = sent(&mut out, 14_000, 17_000, |ms| at(ms, Seen { air: Some((ms % 800, true)), weak: true, beat: Some((ms % 900, 900)), ..Seen::default() }));
            assert!(r.iter().all(|(ms, r)| *ms < 14_500 || light_of(r, c).unwrap()[2] == 0), "{len}");
            let r = sent(&mut out, 17_000, 19_000, |ms| at(ms, Seen::default()));
            assert_eq!(light_of(&r.last().unwrap().1, c), Some(deep(18_990)), "{len}");
        }
    }

    /// The engine of the player's car drowns: the colour of its speed turns into that of the water, which goes dark twice and out,
    /// until the player leaves the car. The police come before it, as before everything about driving.
    #[test]
    fn a_drowned_engine_goes_out_in_the_colour_of_the_water() {
        use crate::watch::{Police, Seen};
        let _one = serial();
        for (id, len, c) in SIZES {
            let water = light::Look::default().water;
            let deep = light::deep(water, 6.0, 40.0);
            // The car is under water from the first second on; its engine drowns after three.
            let at = |ms: u64, police| {
                let wet = (ms >= 1000).then_some(deep);
                let seen = Seen { sinks: ms.checked_sub(3000), police, ..Seen::default() };
                let by = drives(ms, 0.5, [0, 255]);
                By { water: wet, seen, rev: by.rev.filter(|_| ms < 3000), colours: false, ..by }
            };
            let mut out = lit_pad(id, len, c);
            let course = |out: &mut Out, from, to, police| sent(out, from, to, |ms| at(ms, police)).iter().map(|(ms, r)| (*ms, light_of(r, c).unwrap())).collect::<Vec<_>>();
            let _ = course(&mut out, 0, 3000, Police::None);
            let runs = out.shown.unwrap();
            let r = course(&mut out, 3000, 9000, Police::None);
            let when = |ms: u64| r.iter().rfind(|(t, _)| *t <= ms).map_or(runs, |(_, rgb)| *rgb);
            let near = |a: [u8; 3], b: [u8; 3]| (0..3).all(|i| a[i].abs_diff(b[i]) <= 12);
            assert!(near(when(3050), runs) && near(when(4990), water) && !near(when(4000), runs) && !near(when(4000), water), "{len}: {r:?}");
            // Dark, lit, dark, and a last time dimmer until nothing is left.
            let [first, lit, second, rest] = [5100, 5400, 5600, 5760].map(when);
            assert!(first == [0; 3] && second == [0; 3] && lit[2] > 150 && (80..=lit[2] - 40).contains(&rest[2]), "{len}: {r:?}");
            assert!(when(6500) == [0; 3] && r.last().unwrap().0 < 6500 && r.len() <= 80, "{len}: {} reports, {r:?}", r.len());
            // The police, and after them it is dark again, not shown a second time.
            let r = course(&mut out, 9000, 11_000, Police::See);
            assert!(r.iter().any(|(_, rgb)| rgb[0] > 200), "{len}: {r:?}");
            let r = course(&mut out, 11_000, 13_000, Police::None);
            assert!(r.last().unwrap().1 == [0; 3] && r.len() <= 2, "{len}: {r:?}");
            // The player swims out of the car.
            let r = sent(&mut out, 13_000, 15_000, |ms| By { water: Some(deep), ..let_go(full(ms)) });
            assert_eq!(light_of(&r.last().unwrap().1, c), Some(deep), "{len}");
            // The next car begins with its own colour.
            assert_eq!(out.drowned, None);
        }
    }

    /// While the title loads, one light runs over the five; afterwards they show what they showed before. Nothing else is sent.
    #[test]
    fn a_light_runs_over_the_player_lights_while_the_title_loads() {
        let _one = serial();
        for (id, len, _) in SIZES {
            for starry in [false, true] {
                let fuel = starry.then_some(light::Fuel { share: 1000, fills: false });
                let at = |ms: u64| By { starry, fuel, loads: (2000..12_000).contains(&ms).then(|| ms - 2000), now: feel::Now { paused: ms > 6000, ..feel::Now::default() }, level: 0, ..let_go(full(ms)) };
                let mut out = lit_pad(id, len, if id == 2 { 1 } else { 3 });
                out.leds_theirs = 0x04;
                let _ = sent(&mut out, 0, 2000, at);
                let before = out.leds;
                assert!(sent(&mut out, 2000, 2995, at).is_empty(), "{len}: nothing in the first second");
                let r = sent(&mut out, 2995, 12_000, at);
                let c = if id == 2 { 1 } else { 3 };
                let lit: Vec<(u64, u8)> = r.iter().map(|(ms, r)| (*ms, r[c + 43] & 0x1F)).collect();
                // 9 s of 300 ms each, one light at a time, each beside the last one.
                assert!((29..=31).contains(&lit.len()) && lit.windows(2).all(|w| (280..=320).contains(&(w[1].0 - w[0].0))), "{len}: {lit:?}");
                assert!(lit.iter().all(|l| l.1.count_ones() == 1) && lit.windows(2).all(|w| w[1].1 == w[0].1 << 1 || w[1].1 == w[0].1 >> 1), "{len}: {lit:?}");
                assert!(r.iter().all(|(_, r)| light_of(r, c).is_none()), "{len}: the bar is left alone");
                let r = sent(&mut out, 12_000, 14_000, |ms| By { now: feel::Now::default(), ..at(ms) });
                assert_eq!((r.len(), out.leds), (1, before), "{len}, {starry}: {r:?}");
                assert_eq!(r[0].1[c + 43] & 0x1F, if starry { 0x1F } else { 0x04 }, "{len}");
                // The layer's own are not known.
                let mut out = lit_pad(id, len, if id == 2 { 1 } else { 3 });
                assert_eq!(sent(&mut out, 0, 14_000, at).iter().any(|(_, r)| r[c + 1] & LEDS != 0), starry, "{len}");
            }
        }
    }

    /// The colour that is selected in the menu is shown at once, steady and at the brightness of the bar, whatever else there
    /// is to show, also in the title's pause and without any effect of this mod. Afterwards the bar goes back at once.
    #[test]
    fn a_colour_from_the_menu_is_shown_alone() {
        use crate::watch::{Police, Seen};
        let _one = serial();
        let (one, two, theirs) = ([255, 117, 89], [191, 128, 255], [10, 20, 30]);
        let all = Seen { police: Police::See, weak: true, dead: true, dazed: Some(0), bolt: Some((1, true)), lamp: Some(crate::detector::Lamp::Red), ..Seen::default() };
        let (chase, weak) = (Seen { police: Police::See, ..Seen::default() }, Seen { weak: true, ..Seen::default() });
        for (id, len, c) in SIZES {
            let colours = |r: &[(u64, Vec<u8>)]| r.iter().filter_map(|(ms, r)| Some((*ms, light_of(r, c)?))).collect::<Vec<_>>();
            let set = |rgb, by: By| By { picked: Some(rgb), ..by };
            // One report, which is sent as soon as the layer has not sent one of its own.
            let once = |r: &[(u64, Vec<u8>)], from: u64, rgb: [u8; 3]| assert!(matches!(colours(r)[..], [(at, is)] if at <= from + 10 && is == rgb), "{len}, {from}: {:?}", colours(r));
            let dim = light::Look { bright: 60, ..light::Look::default() };
            for look in [light::Look::default(), dim] {
                let is = |rgb| light::dim(rgb, look.bright);
                let mut out = lit_pad(id, len, c);
                // During a chase with low health, at full gas; then another colour is selected, in the pause as well.
                let _ = sent(&mut out, 0, 1000, |ms| By { look, seen: Seen { police: Police::See, ..weak }, ..full(ms) });
                once(&sent(&mut out, 1000, 3000, |ms| set(one, By { look, seen: all, ..full(ms) })), 1000, is(one));
                let paused = |ms| By { look, seen: all, now: feel::Now { paused: true, ..full(ms).now }, ..full(ms) };
                once(&sent(&mut out, 3000, 5000, |ms| set(two, paused(ms))), 3000, is(two));
                // The page is left: the chase again from its start, and below it the colour of the layer, not that of the menu.
                let r = colours(&sent(&mut out, 5000, 6000, |ms| By { look, seen: chase, ..let_go(full(ms)) }));
                assert!(r[0].0 <= 5010 && r.iter().take(3).map(|r| r.1).eq([light::RED, light::PALETTE[13], light::RED].map(is)), "{len}: {r:?}");
                let _ = sent(&mut out, 6000, 8000, |ms| set(one, let_go(By { look, ..full(ms) })));
                let bolt = |ms: u64| Seen { bolt: (ms < 8700).then_some((1, true)), ..Seen::default() };
                let r = colours(&sent(&mut out, 8000, 10_000, |ms| By { look, seen: bolt(ms), ..let_go(full(ms)) }));
                assert!(r[0].0 <= 8010 && r[0].1 == is(light::PALETTE[20]) && r.last().map(|r| r.1) == Some(is(theirs)), "{len}: {r:?}");
                assert!(r.iter().all(|(_, rgb)| rgb[0] <= rgb[2]), "{len}: a flash fades to the colour of the layer: {r:?}");
            }
            // The bar has the layer's colour otherwise: its reports have the one of the menu meanwhile, and theirs is back after it.
            let mut out = lit_pad(id, len, c);
            once(&sent(&mut out, 0, 1000, |ms| set(one, let_go(full(ms)))), 0, one);
            let mut r = lit(id, len, c);
            put_light(&mut r, c, [1, 2, 3]);
            out.take(&mut r, c, &set(one, let_go(full(1000))));
            assert_eq!((light_of(&r, c), sent(&mut out, 1005, 2000, |ms| set(one, let_go(full(ms)))).len()), (Some(one), 0), "{len}");
            once(&sent(&mut out, 2000, 3000, |ms| let_go(full(ms))), 2000, [1, 2, 3]);
            // So is the controller's default, if the layer has never set a colour.
            let mut out = with(lit(id, len, c));
            once(&sent(&mut out, 0, 1000, |ms| set(one, let_go(full(ms)))), 0, one);
            once(&sent(&mut out, 1000, 2000, |ms| let_go(full(ms))), 1000, light::DEFAULT);
        }
        // Another mod has the light bar: it is left alone.
        let mut out = lit_pad(2, 64, 1);
        assert!(sent(&mut out, 0, 1000, |ms| By { picked: Some(one), owner: Some("DualSense+"), ..let_go(full(ms)) }).is_empty());
    }

    /// The metal detector's lamp at its fastest, 7.5 flashes per second: every change reaches the light bar within 15
    /// ms, in place of the water colour and of a police chase, and the water colour returns at once. Death and a
    /// flashbang take precedence.
    #[test]
    fn the_detectors_lamp_is_mirrored_exactly() {
        use crate::detector::Lamp;
        use crate::watch::{Police, Seen};
        let _one = serial();
        let (cyan, green) = ([0, 160, 160], Lamp::Green.colour());
        let lamp = |ms: u64| if ms % 133 < 100 { Lamp::Green } else { Lamp::Off };
        for (id, len, c) in SIZES {
            let look = light::Look { exact: true, ..light::Look::default() };
            let at = |ms: u64, seen: Seen| By { look, water: Some(cyan), seen, ..let_go(full(ms)) };
            let mut out = lit_pad(id, len, c);
            let _ = sent(&mut out, 0, 3000, |ms| at(ms, Seen::default()));
            assert_eq!(out.shown, Some(cyan), "{len}");
            for police in [Police::None, Police::See] {
                let from = if police == Police::None { 3000 } else { 5000 };
                let r = sent(&mut out, from, from + 2000, |ms| at(ms, Seen { lamp: Some(lamp(ms)), police, ..Seen::default() }));
                let got: Vec<_> = r.iter().filter_map(|(ms, r)| Some((*ms, light_of(r, c)?))).collect();
                let changes: Vec<u64> = (from + 1..from + 2000).filter(|ms| lamp(*ms) != lamp(ms - 1)).collect();
                assert!(got.iter().skip(1).all(|(_, rgb)| [green, [0; 3]].contains(rgb)) && got.len().abs_diff(changes.len()) <= 2, "{len}: {} of {}", got.len(), changes.len());
                assert!(changes.iter().all(|ms| got.iter().any(|(sent, rgb)| (*ms..ms + 15).contains(sent) && *rgb == lamp(*ms).colour()) || *ms + 15 > from + 2000), "{len}: {got:?}");
            }
            // Steady red, then the detector is lowered: the water colour again, without a delay.
            let _ = sent(&mut out, 7000, 8000, |ms| at(ms, Seen { lamp: Some(Lamp::Red), ..Seen::default() }));
            assert_eq!(out.shown, Some(light::RED), "{len}");
            let r = sent(&mut out, 8000, 8030, |ms| at(ms, Seen::default()));
            assert_eq!((r.len(), out.shown), (1, Some(cyan)), "{len}");
            let _ = sent(&mut out, 9000, 9500, |ms| at(ms, Seen { lamp: Some(Lamp::Green), dazed: Some(0), ..Seen::default() }));
            assert_eq!(out.shown, Some(look.dazed), "{len}");
            // Another mod controls the light bar: nothing is sent.
            let mut other = lit_pad(id, len, c);
            assert!(sent(&mut other, 0, 1000, |ms| By { owner: Some("DualSense+"), ..at(ms, Seen { lamp: Some(lamp(ms)), ..Seen::default() }) }).is_empty(), "{len}");
        }
    }

    /// All effects and the colours from the menu, at random and at the same time, in 240 runs of 30 s (environment variable
    /// `RUNS`): the light bar never flashes more than three times within a second. A flash is a rise and a fall of the light, or
    /// a fall and a rise, by at least a tenth of its maximum.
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
            let white = light::PALETTE[20];
            let some = |d: u64| light::PALETTE[d as usize % light::PALETTE.len()];
            let mut order = light::EFFECTS;
            for i in 0..order.len() {
                order.swap(i, dice(light::EFFECTS.len() as u64) as usize);
            }
            let bright = [100, 100, 60][dice(3) as usize];
            let look = light::Look {
                base: [None, Some([0; 3]), Some(white), Some(some(dice(16)))][dice(4) as usize],
                gas: Some(white), brake: Some(some(dice(16))), throttle: [white, some(dice(16))], beacon: [white, light::RED][dice(2) as usize],
                flash: std::array::from_fn(|_| some(dice(16))), death: some(dice(16)), who: [some(dice(16)), some(dice(16))], joint: some(dice(16)), cocaine: white,
                bright, order, ..light::Look::default()
            };
            // Each colour at the brightness of the light bar, or below.
            let mut less = |rgb: [u8; 3]| light::dim(rgb, [100, 100, 50, 20][dice(4) as usize]);
            let look = light::Look { police: look.police.map(&mut less), revs: look.revs.map(&mut less), shift: less(look.shift), flash: look.flash.map(&mut less), hearts: look.hearts.map(&mut less), ..look };
            let craft = [None, None, Some(Craft::Throttle), Some(Craft::Beacon)][dice(4) as usize];
            let revs = craft.is_none() && dice(2) == 0;
            let mut out = lit_pad(2, 64, 1);
            (out.theirs, out.shown) = (Some([0, 0, 64]), Some([0, 0, 64]));
            // Each input keeps its value for a random time, sometimes a short one.
            let mut until = [0u64; 16];
            let (mut dead, mut picked) = (false, None);
            let mut flashes = crate::hits::Flashes::NONE;
            let (mut police, mut torch, mut weak, mut adrenaline, mut water, mut pulls, mut t, mut healed_at) = (Police::None, false, false, false, None, [0u8; 2], 0.2f32, 0u64);
            let (mut bolt_at, mut bolt_no, mut storm_at) = (0u64, 0u8, 0u64);
            let (mut cocaine, mut smoked_at, mut who, mut who_at, mut dazed_at) = (false, 0u64, false, 0u64, 0u64);
            let (mut held, mut lit): (Option<u64>, Option<u64>) = (None, None);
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
                        4 => water = [None, Some(white), Some(light::PALETTE[10])][dice(3) as usize],
                        5 | 6 => pulls = [[0, 0], [0, 255], [255, 0], [0, 140]][dice(4) as usize],
                        7 => t = (t + dice(100) as f32 / 100.0 - 0.5).clamp(0.0, 1.0),
                        8 => if dice(6) == 0 { healed_at = ms },
                        9 => cocaine = dice(4) == 0,
                        10 => if dice(4) == 0 { smoked_at = ms },
                        11 => if dice(4) == 0 { (who, who_at) = (dice(2) == 0, ms) },
                        12 => dead = dice(8) == 0,
                        13 => if dice(4) == 0 { dazed_at = ms },
                        14 => picked = if dice(6) == 0 { Some(some(dice(26))) } else { None },
                        _ => if dice(3) == 0 { flashes.add(ms, light::Flash::ALL[dice(11) as usize], dice(4) == 0) },
                    }
                }
                // As in watch.rs: at most two flashes of lightning per second.
                if ms - bolt_at >= 500 && dice(150) == 0 {
                    (bolt_at, bolt_no, storm_at) = (ms, bolt_no.wrapping_add(1), ms);
                }
                if dice(300) == 0 {
                    held = if held.is_none() { Some(ms) } else { None };
                }
                if dice(200) == 0 {
                    lit = if lit.is_none() { Some(ms) } else { None };
                }
                let seen = Seen {
                    hands: held.map(|from| (ms - from, 0)),
                    flame: lit.map(|from| (from as u8, ms - from, 0)),
                    police, torch, weak, adrenaline, healed: healed_at > 0 && ms - healed_at < 1500, storm: storm_at > 0 && ms - storm_at < 3000,
                    bolt: (bolt_at > 0 && ms - bolt_at < 720).then_some((bolt_no, bolt_no % 2 == 0)),
                    flash: flashes.at(ms), who: (who_at > 0).then(|| light::who_over(ms - who_at)).flatten().map(|over| (who, over)),
                    dazed: (dazed_at > 0).then(|| light::dazed_over(ms - dazed_at, 3000)).flatten(),
                    dead, joint: (smoked_at > 0).then(|| crate::watch::joint_over(ms - smoked_at)).flatten(), cocaine, ..Seen::default()
                };
                let rev = revs.then_some(light::Rev { t: Some(t), near: Some(t), flat: None });
                let by = By { look, picked, craft, rev, water, seen, now: feel::Now { pulls, ..full(0).now }, ..full(ms) };
                if let Some(rgb) = out.due(&by).and_then(|r| light_of(&r, 1)) {
                    lights.push((ms, light(rgb)));
                }
            }
            // The reversals of the light, each at the time when it is a tenth away from the last extreme.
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
        // Three flashes are six reversals.
        assert!(worst.0 <= 6, "{} turns within a second: {}", worst.0, worst.1);
    }

    /// The limit for flashes does not apply to the layer's own colours: they are sent unchanged, except for one second
    /// after a colour of this mod.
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

    /// The limit for flashes is only needed for several effects together: each one alone stays below it.
    #[test]
    fn one_effect_alone_is_never_held_back() {
        use crate::watch::{Police, Seen};
        let _one = serial();
        let idle = |ms, seen| By { seen, ..let_go(full(ms)) };
        let driving = |ms: u64, pulls, near| By { rev: Some(light::Rev { t: Some(0.95), near, flat: None }), now: feel::Now { pulls, ..full(0).now }, ..full(ms) };
        let all: [(&str, &dyn Fn(u64) -> By); 18] = [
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
            ("adrenaline heartbeat", &|ms| idle(ms, Seen { adrenaline: true, adrenaline_ms: Some(ms).filter(|ms| *ms < light::ADRENALINE_END), ..Seen::default() })),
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

    /// A steady colour is sent again on a new handle, and after a report that did not arrive. If the light bar was
    /// never changed, nothing is sent.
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

    /// The flame of a molotov cocktail: it appears as the rag is lit and fades as the bottle leaves the hand. It has the
    /// place of the flashlight: everything else takes precedence, unless the player has configured another order.
    #[test]
    fn a_molotov_glows_where_nothing_else_is_shown() {
        use crate::watch::{Police, Seen};
        let _one = serial();
        let base = [0, 0, 200];
        let look = light::Look { base: Some(base), order: light::EFFECTS, ..light::Look::default() };
        let flame = |rgb: [u8; 3]| matches!(rgb, [54..=83, 12..=23, 0]);
        for (id, len, c) in SIZES {
            let mut out = lit_pad(id, len, c);
            let mut shown: Vec<(u64, [u8; 3])> = Vec::new();
            let mut on = |from: u64, to: u64, by: &dyn Fn(u64) -> By| shown.extend(sent(&mut out, from, to, by).iter().map(|(ms, r)| (*ms, light_of(r, c).unwrap())));
            let idle = |ms| By { look, ..let_go(full(ms)) };
            let lit = |ms: u64| By { seen: Seen { flame: ms.checked_sub(1000).map(|ms| (5, ms, 0)), ..Seen::default() }, ..idle(ms) };
            on(0, 1000, &idle);
            on(1000, 4000, &lit);
            on(4000, 6000, &|ms| By { seen: Seen { police: Police::See, ..lit(ms).seen }, ..lit(ms) });
            on(6000, 8000, &lit);
            on(8000, 8275, &|ms| By { seen: Seen { flame: Some((5, ms - 1000, ((ms - 8000) / 25) as u8)), ..Seen::default() }, ..idle(ms) });
            on(8275, 10_000, &idle);
            let at = |ms| shown.iter().rev().find(|s| s.0 <= ms).unwrap().1;
            assert!((100..1000).chain(8260..10_000).all(|ms| at(ms) == base), "{len}: neither before nor afterwards");
            assert!((1310..4000).chain(6300..8000).all(|ms| flame(at(ms))), "{len}");
            assert!((1000..1300).all(|ms| at(ms + 10)[2] <= at(ms)[2]) && (8000..8240).all(|ms| at(ms + 10)[2] >= at(ms)[2]), "{len}: without a jump");
            assert!((4000..6000).all(|ms| !flame(at(ms)) || ms < 4230), "{len}: a chase takes precedence");
            assert!(shown.iter().filter(|s| (2000..3000).contains(&s.0)).count() <= 50, "{len}: at most 50 reports per second");
        }
        // Each of the others takes precedence, or gives way in another order.
        let burns = Seen { flame: Some((1, 5000, 0)), ..Seen::default() };
        let of = |first: &[light::Effect], seen: Seen, signals: Option<bool>| {
            let mut out = lit_pad(2, 64, 1);
            let r = sent(&mut out, 0, 600, |ms| By { look: light::Look { order: order(first), ..look }, seen, signals, ..let_go(full(ms)) });
            r.iter().all(|(_, r)| flame(light_of(r, 1).unwrap()))
        };
        let others = [
            Seen { police: Police::See, ..burns }, Seen { weak: true, ..burns }, Seen { adrenaline: true, ..burns }, Seen { torch: true, ..burns }, Seen { who: Some((true, 0)), ..burns },
            Seen { flash: Some((1, light::Flash::Killed, false)), ..burns }, Seen { bolt: Some((1, true)), ..burns }, Seen { dead: true, ..burns },
        ];
        assert!(of(&[], burns, None) && of(&[], Seen { hands: Some((3000, 0)), ..burns }, None));
        assert!(others.iter().all(|&seen| !of(&[], seen, None) && of(&[light::Effect::Flame], seen, None)));
        assert!(!of(&[], burns, Some(true)) && !of(&[light::Effect::Flame], Seen { dazed: Some(0), ..burns }, None), "hazard lights, and a flashbang in any order");
    }

    /// `first` in this order, then all other effects in their default order.
    fn order(first: &[light::Effect]) -> [light::Effect; light::EFFECTS.len()] {
        let mut all = first.iter().copied().chain(light::EFFECTS.into_iter().filter(|e| !first.contains(e)));
        std::array::from_fn(|_| all.next().unwrap())
    }

    /// The order of the effects: the first active one is shown. This includes the water colour.
    #[test]
    fn the_player_puts_every_effect_in_its_place() {
        use crate::watch::{Police, Seen};
        use light::Effect::*;
        let _one = serial();
        let all = Seen {
            police: Police::See, torch: true, weak: true, adrenaline: true, dead: true, who: Some((true, 0)),
            flash: Some((1, light::Flash::Killed, false)), bolt: Some((1, true)), ..Seen::default()
        };
        let (cyan, magenta, white, red, yellow) = (light::PALETTE[10], light::PALETTE[16], light::PALETTE[20], light::RED, light::PALETTE[4]);
        let look = |first: &[light::Effect]| light::Look { order: order(first), who: [white, magenta], ..light::Look::default() };
        // The colours shown within 1.5 s for `seen`, under water or not.
        let shown = |first: &[light::Effect], seen: Seen, water: bool| {
            let mut out = lit_pad(2, 64, 1);
            let r = sent(&mut out, 0, 1500, |ms| By { look: look(first), seen, water: water.then_some(cyan), ..let_go(full(ms)) });
            r.iter().map(|(_, r)| light_of(r, 1).unwrap()).collect::<Vec<_>>()
        };
        assert_eq!(shown(&[Who], all, false), [magenta]);
        assert_eq!(shown(&[Torch], all, false), [white]);
        assert_eq!(shown(&[Adrenaline], all, false), [yellow]);
        assert_eq!(shown(&[Hits], all, false)[0], red);
        assert_eq!(shown(&[Profile, Love, Joint, Torch], all, false), [white], "it is a hit, and no joint: neither has anything to show");
        assert_eq!(shown(&[Police], all, true)[..2], [red, light::PALETTE[13]], "before the water");
        assert_eq!(shown(&[Water], all, true).last(), Some(&cyan), "the water before all of them");
        assert_eq!(shown(&[Water], all, false)[0], shown(&[Dying], all, false)[0], "on land it does not apply");
        assert_eq!(shown(&[Torch, Water], Seen { torch: false, ..all }, true).last(), Some(&cyan));
        assert_eq!(shown(&[Torch, Water], all, true), [white]);
        // A car under water: the colour of the driving effects or of the water, depending on the order.
        let drive = |first: &[light::Effect]| {
            let mut out = lit_pad(2, 64, 1);
            let r = sent(&mut out, 0, 1500, |ms| By { look: light::Look { gas: Some(magenta), ..look(first) }, water: Some(cyan), ..full(ms) });
            r.iter().map(|(_, r)| light_of(r, 1).unwrap()).collect::<Vec<_>>()
        };
        assert!(drive(&[Drive]).contains(&magenta) && !drive(&[Water]).contains(&magenta));
        assert_eq!(drive(&[Water]).last(), Some(&cyan));
    }

    /// The police: two colours in alternation, slower during a search; and the configured order.
    #[test]
    fn the_first_effect_with_something_to_show_is_shown() {
        use crate::watch::{Police, Seen};
        use light::Effect::{Drive, Torch, Weak};
        let _one = serial();
        let (red, blue, white, dark) = (light::RED, light::PALETTE[13], light::PALETTE[20], [0; 3]);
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
            // A chase begins: quick changes, then the layer's colour again (the police are not there yet).
            let mut out = lit_pad(id, len, c);
            let r = sent(&mut out, 0, 2000, |ms| By { seen: Seen { police: if ms < 1360 { Police::Begins } else { Police::None }, ..Seen::default() }, ..idle(ms) });
            assert_eq!(colours(&r), [red, blue, red, blue, red, blue, red, blue, [10, 20, 30]], "{len}");
            assert!(r.windows(7).all(|w| w[6].0 - w[0].0 > 1000), "{len}: under 3 a second");
            // Or the chase follows directly: no faster changes in between.
            let mut out = lit_pad(id, len, c);
            let r = sent(&mut out, 0, 2500, |ms| By { seen: Seen { police: if ms < 1360 { Police::Begins } else { Police::See }, ..Seen::default() }, ..idle(ms) });
            assert!(colours(&r).chunks(2).all(|p| p[0] == red && p.get(1).is_none_or(|b| *b == blue)), "{len}: always in turn");
            assert!(r.windows(7).all(|w| w[6].0 - w[0].0 > 1000), "{len}");
            // Full throttle together with the flashlight: the order decides.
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
        // The effect changes every few milliseconds: the colours still do not change faster.
        for every in [20, 45, 60, 100, 130, 170, 210, 240, 300] {
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 8000, |ms| match ms / every % 4 { 0 => see(ms), 1 => search(ms), 2 => torch(ms), _ => By { look: light::Look { gas: Some(blue), ..light::Look::default() }, ..full(ms) } });
        let gaps = r.windows(5).filter(|w| w[4].0 - w[0].0 < 860).count();
        assert_eq!(gaps, 0, "{every}: {:?}", r.iter().map(|a| a.0).collect::<Vec<_>>());
        }
        // Another mod controls the light bar: nothing is sent.
        let mut out = lit_pad(2, 64, 1);
        assert!(sent(&mut out, 0, 1000, |ms| By { owner: Some("DualSense+"), ..see(ms) }).is_empty());
        // Lightning: shown at once over the current colour, to which it fades back.
        let mut out = lit_pad(2, 64, 1);
        let look = light::Look { order: order(&[light::Effect::Storm]), ..light::Look::default() };
        let r = sent(&mut out, 0, 3000, |ms| By { look, seen: Seen { bolt: (1000..1720).contains(&ms).then_some((1, true)), adrenaline: ms < 2500, ..Seen::default() }, ..idle(ms) });
        let all: Vec<_> = r.iter().map(|(ms, r)| (*ms, light_of(r, 1).unwrap())).collect();
        let yellow = light::PALETTE[4];
        assert_eq!((all[0].1, all[1].1), (yellow, white), "{all:?}");
        assert!((1000..1020).contains(&all[1].0) && (10..=15).contains(&all.len()), "{all:?}");
        assert_eq!(all.last().unwrap().1, [10, 20, 30]);
        assert!(all[2..].windows(2).all(|w| w[1].1[2] <= w[0].1[2] || w[1].1 == [10, 20, 30]), "it only fades: {all:?}");
        // Low health: the pulse becomes dimmer after a few seconds, and has its full brightness again after the next damage.
        let mut out = lit_pad(2, 64, 1);
        let hurt = |ms: u64| Some(if ms < 10_000 { 60_000 } else { ms - 10_000 });
        let r = sent(&mut out, 0, 14_000, |ms| By { seen: Seen { weak: true, hurt: hurt(ms), ..Seen::default() }, ..idle(ms) });
        let top = |from: u64, to: u64| r.iter().filter(|(ms, _)| (from..to).contains(ms)).map(|(_, r)| light_of(r, 1).unwrap()[0]).max().unwrap();
        let tops = [top(0, 3900), top(7500, 9900), top(10_000, 13_900)];
        assert!(tops[0] == light::RED[0] && (80..95).contains(&tops[1]) && tops[2] > 240, "{tops:?}");
        // Dead while the police are present: eight beats of the heart, dark while the player lies dead, then the layer's colour.
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 9000, |ms| By { seen: Seen { dead: ms < 7000, police: if ms < 7000 { Police::See } else { Police::None }, ..Seen::default() }, ..idle(ms) });
        let all: Vec<_> = r.iter().map(|(ms, r)| (*ms, light_of(r, 1).unwrap())).collect();
        assert!(all.iter().all(|(ms, c)| *ms >= 7000 || c[1] == 0 && c[2] == 0), "{all:?}");
        let rises = all.windows(2).filter(|w| w[0].1 == [0; 3] && w[1].1 != [0; 3] && w[1].0 < 7000).count();
        assert_eq!((rises, all.last().unwrap().1), (7, [10, 20, 30]), "{all:?}");
        // On the player's death the actuators play the heartbeats 77 ms after the event (haptics/heart.rs). The light
        // bar waits for them, and each of its beats is synchronized with theirs. This also applies if the flash for a
        // kill is still shown: the light bar then joins in after the first beat has begun.
        for killed in [false, true] {
            let mut out = lit_pad(2, 64, 1);
            let seen = |ms: u64| Seen { dead: ms >= 1077, dying: ms.checked_sub(1077), flash: (killed && (950..1077).contains(&ms)).then_some((1, light::Flash::Killed, false)), ..Seen::default() };
            let r = sent(&mut out, 0, 8000, |ms| By { seen: seen(ms), ..idle(ms) });
            let all: Vec<_> = r.iter().map(|(ms, r)| (*ms, light_of(r, 1).unwrap())).filter(|a| a.0 >= 1077).collect();
            assert!(if killed { 1150..1200 } else { 1077..1097 }.contains(&all[0].0), "{killed}: {all:?}");
            let rises: Vec<u64> = all.windows(2).filter(|w| w[0].1 == [0; 3] && w[1].1 != [0; 3]).map(|w| w[1].0).collect();
            let hands: Vec<u64> = light::LAST_BEATS.iter().flat_map(|(begins, dub, _)| [*begins, begins + dub]).skip(1).map(|ms| 1077 + ms).collect();
            assert!(rises.len() == 7 && rises.iter().zip(&hands).all(|(is, beat)| (*beat..beat + 20).contains(is)), "{killed}: {rises:?} beside {hands:?}");
        }
        // Adrenaline: the colour appears with the heartbeat, dims once and is steady after that.
        let mut out = lit_pad(2, 64, 1);
        let phase = |ms: u64| ms.checked_sub(1320).filter(|ms| *ms < light::ADRENALINE_END);
        let r = sent(&mut out, 0, 12_000, |ms| By { seen: Seen { adrenaline: ms >= 1320, adrenaline_ms: phase(ms), ..Seen::default() }, ..idle(ms) });
        let all: Vec<_> = r.iter().map(|(ms, r)| (*ms, light_of(r, 1).unwrap())).filter(|a| a.0 >= 1320).collect();
        let (first, last) = (all[0], *all.last().unwrap());
        assert!((1320..1340).contains(&first.0) && first.1 == yellow && last.0 <= 1320 + light::ADRENALINE_END + 20 && last.1 == yellow, "{all:?}");
        let lowest = all.iter().min_by_key(|a| a.1[0]).unwrap();
        assert!((1640..1720).contains(&lowest.0) && lowest.1[0] < yellow[0] / 2, "{all:?}");
        // After the switch to Lucia: that character's colour, then a gradual return to the layer's.
        let mut out = lit_pad(0x31, 78, 3);
        let r = sent(&mut out, 0, 3000, |ms| By { seen: Seen { who: light::who_over(ms).map(|over| (true, over)), ..Seen::default() }, ..idle(ms) });
        assert_eq!(light_of(&r[0].1, 3), Some(light::PALETTE[16]));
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
        assert_eq!((all[0].1, all.last().unwrap().1), (light::PALETTE[16], [0; 3]), "{all:?}");
        assert!(all.windows(2).all(|w| (0..3).all(|i| w[1].1[i] <= w[0].1[i])), "it only fades: {all:?}");
        // In another car: it fades to the colour of that car's engine speed.
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 4000, |ms| By { look: dark, rev: Some(light::Rev { t: Some(if ms < 1000 { 0.1 } else { 0.6 }), near: None, flat: None }), seen: who(ms), ..idle(ms) });
        let of = |t| light::tint(t, dark.revs);
        let last = light_of(&r[r.len() - 2].1, 1).unwrap();
        assert!(light_of(&r.last().unwrap().1, 1) == Some(of(0.6)) && (0..3).all(|i| last[i].abs_diff(of(0.6)[i]) <= 30), "{last:?}");
        // Lucia's colour is also the default colour: nothing changes when the effect ends.
        let look = light::Look { base: Some(light::PALETTE[16]), ..dark };
        let switched = light::Look { base: Some(light::PALETTE[11]), ..dark };
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 4000, |ms| By { look: if ms < 1000 { switched } else { look }, seen: who(ms), ..idle(ms) });
        assert_eq!(r.iter().map(|r| light_of(&r.1, 1).unwrap()).collect::<Vec<_>>(), [light::PALETTE[11], light::PALETTE[16]]);
        // A ped is shot down, then killed, which also lowers the profile: each event has its colour, then dark. The
        // previous colour returns only after the last one.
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
        let orange = light::Look { base: Some(light::PALETTE[2]), ..light::Look::default() };
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 5000, |ms| By { look: orange, seen: Seen { flash: told.get(&ms).copied().flatten(), ..Seen::default() }, ..idle(ms) });
        let all: Vec<_> = r.iter().map(|(ms, r)| (*ms, light_of(r, 1).unwrap())).collect();
        let at = |rgb| all.iter().find(|a| a.1 == rgb).map(|a| a.0);
        let [down, killed, bad] = [light::PALETTE[4], light::RED, light::dim(light::PALETTE[15], 65)].map(|c| at(c).unwrap_or_else(|| panic!("{c:?} in {all:?}")));
        // The colour of the profile appears within 0.3 s.
        assert!((1000..=1010).contains(&down) && (1450..=1460).contains(&killed) && (2130..=2180).contains(&bad), "{all:?}");
        assert!(!all.iter().any(|&(ms, c)| (1000..2770).contains(&ms) && c[1] > 0 && c[0] / 3 > c[1] && c[2] == 0), "nothing of the orange between them: {all:?}");
        assert_eq!((all[0].1, all.last().unwrap().1), (light::PALETTE[2], light::PALETTE[2]));
        assert!(all.last().unwrap().0 < 3430, "{all:?}");
        // A hug: dark, then its colour lights up slowly, then the previous colour. A whole relationship level: three times.
        for (long, rows, over) in [(false, 1, 3560..3620), (true, 3, 4560..4620)] {
            let mut flashes = crate::hits::Flashes::NONE;
            flashes.add(1000, light::Flash::LoveUp, long);
            let told: Vec<_> = (0..5000).map(|ms| (ms >= 1000).then(|| flashes.at(ms)).flatten()).collect();
            let mut out = lit_pad(2, 64, 1);
            let r = sent(&mut out, 0, 5000, |ms| By { look: orange, seen: Seen { flash: told[ms as usize], ..Seen::default() }, ..idle(ms) });
            let all: Vec<_> = r.iter().map(|(ms, r)| (*ms, light_of(r, 1).unwrap())).collect();
            let full: Vec<u64> = all.windows(2).filter(|w| w[0].1 == light::PALETTE[17]).map(|w| w[1].0 - w[0].0).collect();
            assert!(full.len() == 1 && (200..=300).contains(&full[0]), "{full:?} {all:?}");
            assert_eq!(all.iter().filter(|a| a.1 == [0; 3]).count(), rows, "{all:?}");
            assert!(over.contains(&all.last().unwrap().0) && all.last().unwrap().1 == light::PALETTE[2] && all.iter().any(|a| a.1 == [0; 3]), "{all:?}");
        }
        // Healed: green, once, then the layer's colour.
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 3000, |ms| By { seen: Seen { healed: ms < 1500, police: Police::None, ..Seen::default() }, ..idle(ms) });
        assert_eq!(r.iter().map(|r| light_of(&r.1, 1).unwrap()).collect::<Vec<_>>(), [[0, 255, 0], [10, 20, 30]]);
        // Low health: the beat of a heart, with few reports.
        let mut out = lit_pad(2, 64, 1);
        let r = sent(&mut out, 0, 1600, |ms| By { seen: Seen { weak: true, police: Police::See, torch: true, ..Seen::default() }, ..idle(ms) });
        assert!((20..=36).contains(&r.len()) && light_of(&r[0].1, 1) == Some([31, 0, 0]) && r.iter().filter(|(_, r)| light_of(r, 1) == Some(red)).count() == 2, "{}", r.len());
    }

    /// Configured colours: lit first, in alternation with dark, a separate colour for each pedal, then the layer's.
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
            // A light bar that the layer keeps black blinks as well, and is black again afterwards.
            let mut out = lit_pad(id, len, c);
            out.note([0; 3]);
            out.shown = Some([0; 3]);
            assert_eq!(colours(&sent(&mut out, 0, 100, gas)), [[0, 255, 0]]);
            assert_eq!(colours(&sent(&mut out, 100, 900, |ms| let_go(gas(ms)))), [[0; 3]]);
        }
    }

    /// A report that did not reach the controller: the colour is due again.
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
        // Another mod controls the light bar, and the layer has set no colour: nothing is sent either.
        let mut out = with(blank(false, 64));
        assert!(sent(&mut out, 0, 2000, |ms| By { owner: Some("DualSense PS5"), ..full(ms) }).is_empty());
        assert_eq!(out.theirs, None);
    }

    /// A report that changes only the colour keeps the rumble that the layer last requested, both flags and values:
    /// without the flags the controller stops it. The triggers are not sent again.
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

    /// The triggers and the colour are changed in one report of the layer: its Bluetooth checksum is still correct.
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

    /// While the haptics play, neither the layer's reports nor this mod's request the ordinary rumble, as the
    /// controller would mute the haptics. When they end, the layer's rumble is restored once.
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
                // Without the haptics: the report is unchanged, and this mod sends none.
                let mut r = asks(200, 100);
                out.take(&mut r, c, &by(0, false));
                assert_eq!((r, out.due(&by(5, false)), out.due(&by(50, false))), (asks(200, 100), None, None), "{len} {newer}");
                // The haptics start: a report is sent at once, and only once.
                quiet(&out.due(&by(60, true)).unwrap());
                assert_eq!((out.due(&by(65, true)), out.due(&by(100, true))), (None, None));
                let mut r = asks(50, 0);
                out.take(&mut r, c, &by(110, true));
                quiet(&r);
                assert_eq!((crate::haptics::asked(), out.due(&by(115, true))), ([50.0 / 255.0, 0.0], None));
                // A report of this mod for the triggers.
                let pull = |ms, haptics| By { want: [Some([0x21; 11]), None], ..by(ms, haptics) };
                title_changed();
                assert_eq!(out.due(&pull(120, true)), None, "new by the title: the launcher is given a moment");
                let r = out.due(&pull(140, true)).unwrap();
                quiet(&r);
                assert_eq!(triggers(&r, c)[0], Some([0x21; 11]));
                // The haptics end: the layer's rumble is restored once.
                let r = out.due(&pull(150, false)).unwrap();
                assert_eq!((motors(&r, c), rumbles(&r, c)), ([50.0 / 255.0, 0.0], true), "{len} {newer}");
                assert_eq!((out.due(&pull(155, false)), out.due(&pull(200, false))), (None, None));
                // The layer requests no rumble: there is nothing to restore.
                out.take(&mut asks(0, 0), c, &pull(210, true));
                assert_eq!((crate::haptics::asked(), out.due(&pull(215, false)), out.due(&pull(260, false))), ([0.0; 2], None, None));
            }
        }
        // A controller that was just found: whether it rumbles is unknown, so a report is sent.
        let mut out = with(blank(false, 64));
        let by = |ms| By { haptics: true, ..let_go(full(ms)) };
        assert!(out.due(&by(0)).is_some_and(|r| !rumbles(&r, 1)) && out.due(&by(50)).is_none());
        crate::haptics::motors([0.0; 2]);
    }

    /// The controller can mute the haptics, reduce their power and apply a low-pass filter to them. None of this is
    /// passed on while the haptics play, and no other bit of those bytes changes.
    #[test]
    fn a_report_does_not_mute_the_haptics_while_they_play() {
        let _one = serial();
        for (id, len, c) in SIZES {
            let report = |flags: u8| {
                let mut r = blank(id == 0x31, len);
                (r[c + 1], r[c + 9], r[c + 36], r[c + 39]) = (flags, 0xFF, 0x35, 0xFF);
                seal(&mut r, c);
                r
            };
            let by = |ms, haptics| By { haptics, ..let_go(full(ms)) };
            let of = |r: &[u8]| [r[c + 1], r[c + 9], r[c + 36], r[c + 39]];
            let sealed = |r: &[u8]| c == 1 || r[74..78] == crc32(&[&[0xA2], &r[..74]]).to_le_bytes();
            let mut out = with(blank(id == 0x31, len));
            out.rumbling = false;
            let mut r = report(0x62);
            out.take(&mut r, c, &by(0, false));
            assert_eq!((of(&r), out.due(&by(5, false))), ([0x62, 0xFF, 0x35, 0xFF], None), "{len}: left alone while ours do not play");
            // The haptics start: the previous values are corrected at once, and only once.
            let r = out.due(&by(10, true)).unwrap();
            assert_eq!((of(&r), sealed(&r), out.due(&by(15, true))), ([0x62, 0x73, 0x05, 0xFE], true, None), "{len}");
            let mut r = report(0x62);
            out.take(&mut r, c, &by(20, true));
            assert_eq!((of(&r), sealed(&r), out.due(&by(25, true))), ([0x62, 0x73, 0x05, 0xFE], true, None), "{len}");
            // Without the flags the controller ignores those bytes: they are left unchanged.
            let mut r = report(0);
            out.take(&mut r, c, &by(30, true));
            assert_eq!((of(&r), out.due(&by(35, true))), ([0, 0xFF, 0x35, 0xFF], None), "{len}");
            // The mod is unloaded, or the program ends: all values are the layer's again.
            let bye = out.farewell().unwrap();
            assert_eq!((of(&bye), sealed(&bye)), ([0x62, 0xFF, 0x35, 0xFF], true), "{len}");
            // A new value of the layer that does not concern the haptics: nothing is removed.
            let mut r = report(0x40);
            r[c + 36] = 0x02;
            seal(&mut r, c);
            out.take(&mut r, c, &by(40, true));
            assert_eq!((r[c + 1], r[c + 36], out.due(&by(45, true))), (0x40, 0x02, None), "{len}");
            // The haptics end: the layer's values are restored once.
            let r = out.due(&by(50, false)).unwrap();
            assert_eq!((r[c + 1], r[c + 9], r[c + 39], sealed(&r), out.due(&by(55, false))), (0x22, 0xFF, 0xFF, true, None), "{len}");
            assert_eq!(out.farewell(), None, "{len}: nothing to put right any more");
            // The next instance of the mod receives the values from the one that is unloaded.
            let told = format!("{} 255 - 1", std::process::id());
            let mut next = Out { quiets: told_quiets(&told), rumbling: false, ..with(blank(id == 0x31, len)) };
            assert_eq!(next.due(&by(60, false)), None, "{len}");
            let r = next.due(&by(65, true)).unwrap();
            assert_eq!((r[c + 1], r[c + 9], r[c + 39]), (0x22, 0x73, 0x00), "{len}");
        }
        crate::haptics::motors([0.0; 2]);
    }

    #[test]
    fn only_what_this_program_was_told_counts() {
        let pid = std::process::id();
        assert_eq!(told_quiets(&format!("{pid} 156 - 0")), [Some(156), None, Some(0)]);
        for other in [String::new(), format!("{} 156 50 0", pid + 1), format!("{pid}"), format!("{pid} x 256 -1")] {
            assert_eq!(told_quiets(&other), [None; 3], "{other:?}");
        }
    }

    /// If the layer's reports are not visible to this mod, its rumble cannot be removed from them. Instead this mod
    /// sends a report of its own every 20 ms as long as the haptics play.
    #[test]
    fn a_launcher_that_is_not_seen_does_not_mute_the_haptics_for_long() {
        let _one = serial();
        for (id, len, c) in SIZES {
            let by = |ms, haptics| By { level: 0, haptics, ..let_go(full(ms)) };
            let mut out = Out { silent: true, ..with(blank(id == 0x31, len)) };
            assert!(sent(&mut out, 0, 100, |ms| by(ms, false)).is_empty(), "{len}: not without the haptics");
            let r = sent(&mut out, 100, 1100, |ms| by(ms, true));
            assert!(r.iter().all(|(_, r)| !rumbles(r, c) && r[c] == 0 && r[c + 1] == 0), "{len}: it asks for nothing");
            assert_eq!((r[0].0, r.len()), (100, 50), "{len}");
            assert!(r.windows(2).all(|w| w[1].0 - w[0].0 == 20), "{len}");
            assert!(sent(&mut out, 1100, 2000, |ms| by(ms, false)).is_empty(), "{len}: nor after them");
            // A report of the layer is visible: from then on the rumble is removed from its reports.
            sent(&mut out, 2000, 2100, |ms| by(ms, true));
            out.take(&mut blank(id == 0x31, len), c, &by(2100, true));
            assert!(sent(&mut out, 2101, 3000, |ms| by(ms, true)).is_empty(), "{len}");
        }
        crate::haptics::motors([0.0; 2]);
    }

    /// If the haptics need the whole audio output of the controller open, its speaker is muted by a report, whatever
    /// the layer sets. Afterwards it has the layer's volume again, or the maximum if the layer never set one.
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
                // The layer's own reports, with and without a volume.
                for (says_so, gets) in [(None, None), (theirs, theirs.map(|_| 0))] {
                    let mut r = says(says_so);
                    out.take(&mut r, c, &by(110, true));
                    assert_eq!((speaker(&r), out.due(&by(115, true))), (gets, None), "{len}");
                }
                // The mod is unloaded at that moment, or the haptics end.
                let back = theirs.unwrap_or(LOUDEST);
                assert_eq!(speaker(&out.farewell().unwrap()), Some(back));
                assert_eq!(out.due(&by(120, false)).map(|r| speaker(&r)), Some(Some(back)), "{len}");
                assert_eq!((out.due(&by(125, false)), out.due(&by(200, false)), out.farewell()), (None, None, None));
            }
        }
    }

    /// The end: `ENDED` is set together with the final report, and this mod sends nothing after it.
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
                    // The triggers are released, and the motors are stopped.
                    assert_eq!((triggers(&r, c), r[c + 2], r[c + 3]), ([Some(FREE); 2], 0, 0), "{len}");
                } else {
                    assert_eq!((r[c] & 0x0F, r[c + 2], r[c + 3]), (0, 0x80, 0x40), "{len}: only the colour");
                }
                out.ended(true);
                assert_eq!((out.shown, out.blink), (Some([10, 20, 30]), None));
                assert_eq!(out.ending(), None, "once");
                assert_eq!(out.farewell(), None, "nothing left for the sending thread");
                // Nothing is sent after it, although the pedal is still fully pressed.
                assert!(sent(&mut out, 50, 1000, by).is_empty());
            }
        }
        ENDED.store(false, Release);
    }

    /// The end comes while an earlier report is still on its way: the sending thread sends the colour again after it.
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
        // With trigger effects of this mod on the controller: still only the colour, as the triggers are not released
        // that late.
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
        // The final report was not sent (`leave` did not get the lock, or the write failed): it is sent completely.
        for sent_it in [false, true] {
            ENDED.store(false, Release);
            let mut out = lit_pad(2, 64, 1);
            assert_eq!(sent(&mut out, 0, 50, |ms| By { want: [Some(a), None], ..full(ms) }).len(), 1);
            if sent_it {
                assert!(out.ending().is_some());
                out.ended(false);
            } else {
                // `leave` did not get the lock: only `ENDED` is set.
                ENDED.store(true, Release);
            }
            let r = out.last_word().expect("the end's report");
            assert_eq!((triggers(&r, 1), light_of(&r, 1)), ([Some(FREE); 2], Some([10, 20, 30])), "{sent_it}");
            assert_eq!(out.last_word(), None);
        }
        ENDED.store(false, Release);
    }

    /// The handle changes during the blinking (a new one of the layer, or the controller was reconnected): the layer's
    /// colour is restored on it.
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

    /// Whatever the pedals do (pressed, released, throttle and brake in alternation, every few milliseconds), two
    /// changes of the colour are at least 200 ms apart: fewer than 3 flashes a second.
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
        // While held it blinks steadily, twice a second at full throttle.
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

    /// Gun effects left to the layer: out of the car with a gun in hand, the controller has the effects that the layer
    /// has set for it. This mod sends them if the layer sends no new report; the layer's reports pass unchanged.
    /// The beats of the engine: one report at the start and one at the end of each, at once, also after a new effect of the
    /// title, and none remains on the trigger, also if the accelerator is released during a beat.
    #[test]
    fn a_beat_at_the_redline_is_two_reports() {
        use crate::trigger::{Options, Style};
        let _one = serial();
        for (id, len, c) in SIZES {
            let car = |rev_limit| feel::Now { in_vehicle: true, revs: true, rev_limit, ..full(0).now };
            let by = |ms, now: feel::Now| By { now, want: feel::wanted(&now, Style::Enhanced, Options::default()), ..full(ms) };
            let mut out = with(lit(id, len, c));
            let pedal = triggers(&out.due(&by(0, car(0))).expect("the pedals"), c);
            // Beats of 45 ms, 120 ms apart; the title has a new effect as the third one begins.
            let beats = |ms: u64| car(if ms >= 100 && (ms - 100) % 120 < 45 && ms < 700 { 6 } else { crate::revs::PAUSE });
            let mut all = Vec::new();
            for ms in (10..1000).step_by(5) {
                if ms == 340 {
                    out.news = Some(by(ms, beats(ms)).at);
                }
                all.extend(out.due(&by(ms, beats(ms))).map(|r| (ms, triggers(&r, c))));
            }
            // Without the reports for the light bar, and without the repetition after the title's new effect.
            all.retain(|r| r.1 != [None; 2]);
            assert_eq!(all.iter().filter(|r| r.0 == 370).map(|r| r.1).collect::<Vec<_>>(), [all[4].1], "{len}");
            all.dedup_by_key(|r| r.1);
            let at: Vec<u64> = all.iter().map(|r| r.0).collect();
            assert_eq!(at, [100, 145, 220, 265, 340, 385, 460, 505, 580, 625], "{len}");
            assert!(all.chunks(2).all(|two| two[0].1[1] != pedal[1] && two[1].1 == pedal), "{len}: {all:?}");
            // Released during a beat.
            assert!(out.due(&by(1000, car(6))).is_some());
            assert_eq!(out.due(&by(1015, car(0))).map(|r| triggers(&r, c)), Some(pedal), "{len}");
        }
    }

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
            assert!((0..2).all(|i| pedals[i].is_some_and(|b| b != set_there[i])), "{len}: the effects in a car remain those of the mod");
            let back = (10..100).find_map(|ms| out.due(&by(ms, gun, o))).expect("sent by itself");
            assert_eq!(triggers(&back, c), set_there.map(Some), "{len}");
            assert!((100..200).all(|ms| out.due(&by(ms, gun, o)).is_none()), "{len}: once");
            let mut r = theirs();
            out.take(&mut r, c, &by(200, gun, o));
            assert_eq!(triggers(&r, c), set_there.map(Some), "{len}: goes through");
            // With this mod's gun effects enabled, the triggers have those.
            let mut r = theirs();
            out.take(&mut r, c, &by(300, gun, Options::default()));
            assert!((0..2).all(|i| triggers(&r, c)[i] != Some(set_there[i])), "{len}");
        }
    }

    /// An effect of the title that is passed on is sent at once, unchanged and with the full power of the trigger motors,
    /// even if the layer does not send a report or has reduced that power; and so is its end.
    #[test]
    fn the_effect_of_a_scene_is_sent_at_once_with_full_power() {
        use crate::trigger::{FEATHERED, Intensity::Weak, Options, Style, Trigger, encode};
        let _one = serial();
        let o = Options { strength: [Weak; 3], aim: 0, ..Options::default() };
        let walks = |r2| feel::Now { on_foot: true, titles: [Some(Trigger::Off), Some(r2)], ..feel::Now::default() };
        let tool = Trigger::Slope { start: 0, end: 6, start_strength: 3, end_strength: 8 };
        for (id, len, c) in SIZES {
            let by = |ms, r2| { let now = walks(r2); By { now, want: feel::wanted(&now, Style::Enhanced, o), ..full(ms) } };
            let mut out = lit_pad(id, len, c);
            // The layer has reduced the power by a half.
            let mut r = lit(id, len, c);
            if len > c + POWER {
                r[c + 1] |= POWERS;
                r[c + POWER] = 4;
            }
            out.take(&mut r, c, &by(0, Trigger::Off));
            for (ms, effect) in [(100, tool), (300, Trigger::Feedback { position: 0, strength: 2 }), (500, Trigger::Off)] {
                title_changed();
                let sent = out.due(&by(ms, effect)).unwrap_or_else(|| panic!("{len}: {effect:?} is not sent at once"));
                assert_eq!(triggers(&sent, c), [Some(FREE), Some(encode(effect))], "{len}");
                assert_eq!(out.cut, 0, "{len}: full power");
                let again: Vec<_> = (1..50).filter_map(|more| out.due(&by(ms + more, effect)).map(|r| (more, triggers(&r, c)))).collect();
                assert_eq!(again, [(30, [Some(FREE), Some(encode(effect))])], "{len}: once, and once more as the layer's report was not seen");
            }
        }
        // Beside an effect in half steps, the power stays full and the half steps are rounded up.
        let now = feel::Now { held_up: true, in_vehicle: true, titles: [Some(Trigger::Off), Some(Trigger::Feedback { position: 0, strength: 2 })], ..feel::Now::default() };
        let by = By { now, want: [Some(encode(FEATHERED)), Some(encode(Trigger::Feedback { position: 0, strength: 2 }))], ..full(0) };
        let mut out = lit_pad(SIZES[0].0, SIZES[0].1, SIZES[0].2);
        assert!(by.passes());
        assert_eq!(out.wanted(&by), ([Some(encode(Trigger::Feedback { position: 5, strength: 1 })), by.want[1]], 0));
    }

    /// With a notch of the speed limiter on R2, the half steps of the brake have no influence on the power while the brake is not pressed: R2 has the
    /// power that its own pedal needs. A finger that hardly touches L2 does not switch back and forth.
    #[test]
    fn a_notch_keeps_the_power_of_its_pedal() {
        use crate::trigger::{FEATHERED, HALF, THROTTLE, Trigger, encode, notched, whole};
        let _one = serial();
        let brake = encode(FEATHERED);
        let (firm, soft) = (notched(encode(THROTTLE), 2, 7), notched(encode(FEATHERED), 2, 7));
        let at_half = |b: Bytes| { let mut b = b; b[0] = 0x21; b };
        let twice = |b: Bytes| encode(Trigger::MultiFeedback(crate::trigger::strengths(&b).map(|s| 2 * s)));
        for (gas, halved, own) in [(firm, twice(firm), 0), (soft, at_half(soft), HALF)] {
            let mut out = lit_pad(SIZES[0].0, SIZES[0].1, SIZES[0].2);
            let mut wanted = |limited, l2, r2| out.wanted(&By { now: feel::Now { pulls: [l2, r2], ..feel::Now::default() }, want: [Some(brake), Some(gas)], limited, ..full(0) });
            for (l2, pressed) in [(0, false), (9, false), (10, true), (200, true), (5, true), (4, false), (9, false), (255, true), (0, false)] {
                for r2 in [0, 180, 255] {
                    let is = if pressed || own == HALF { ([Some(at_half(brake)), Some(halved)], HALF) } else { ([Some(whole(brake)), Some(gas)], 0) };
                    assert_eq!(wanted(Some(7), l2, r2), is, "{l2} {r2}");
                }
            }
            assert_eq!(wanted(None, 0, 180), ([Some(at_half(brake)), Some(halved)], HALF), "without a notch the power is that of both triggers at any time");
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
