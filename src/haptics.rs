//! Plays the title's haptic sounds on the controller. In every build, the title mixes the sounds that the PS5 version
//! plays on the controller's actuators into a mix group of their own (`PadHaptics`); on Xbox, this group has no output.
//! The signal is taken from the group at the end of each frame of the title's mixer and output to the controller's two
//! actuators: connected by USB cable, a DualSense is an audio output, and its channels 3 and 4 are the actuators.
//!
//! The controller ignores these channels while a report requests its ordinary rumble. While the haptics play, out.rs
//! therefore removes the rumble from the reports, and it is generated here, in the same stream. A launcher may play the
//! haptics itself, in an audio session of its own on the same output: the two actuator channels of that session are
//! muted while this module plays, its speaker channels are not. While no other stream needs the controller, the output
//! uses exclusive mode, which bypasses the Windows mixer (route.rs).
//!
//! If the controller is muted in Windows, for example to silence its speaker, the actuators are muted as well. They are
//! unmuted during playback, while the speaker stays as quiet as before.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering::*};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READ, VirtualProtect};

use crate::cost::{Site, Timed};
use animals::Animals;
use clicks::Clicks;
use fishing::Fishing;
use fists::Fists;
use fittings::Fittings;
use kept::Kept;
pub(crate) use kinds::{KINDS, Kind};
pub(crate) use order::GROUPS;
use melee::Melee;
use order::Made;
use passing::Passing;
use rain::Rain;
use recoil::Recoil;
pub(crate) use rain::{How, On};
use route::{Occupancy, RoutePolicy, SharedReason};
use shape::{Feed, Ring, Set, Shape};
use small::Small;
use snow::Snow;
use soft::Soft;
use sound::{Hurry, IN_USE, Missing, ONE_FOR_ALL, Opened, Output, Playback, Same, Sounds};
use starter::Starter;
use thunder::Thunder;
use weights::Weights;

mod ahead;
pub(crate) mod animals;
mod bang;
pub(crate) mod body;
pub(crate) mod breakin;
mod hammer;
pub(crate) mod bump;
mod calm;
pub(crate) mod cardio;
pub(crate) mod footing;
pub(crate) mod clicks;
pub(crate) mod climb;
pub(crate) mod clubs;
pub(crate) mod cough;
mod crash;
mod crunch;
pub(crate) mod dazed;
pub(crate) mod debris;
mod drums;
mod echo;
mod engine;
mod exhaust;
pub(crate) mod feet;
#[cfg(test)]
mod felt;
pub(crate) mod fishing;
pub(crate) mod fists;
pub(crate) mod fittings;
mod flakes;
mod flames;
pub(crate) mod frail;
pub(crate) mod fuel;
mod grain;
pub(crate) mod grass;
pub(crate) mod guns;
mod habit;
pub(crate) mod heard;
pub(crate) mod heart;
mod hiss;
pub(crate) mod hub;
pub(crate) mod hull;
pub(crate) mod hurt;
mod blasts;
pub(crate) mod canopy;
pub(crate) mod items;
mod kept;
mod kinds;
mod kitchen;
pub(crate) mod latency;
mod leaves;
mod level;
pub(crate) mod listen;
pub(crate) mod measure;
pub(crate) mod melee;
mod metal;
mod map;
pub(crate) mod menus;
pub(crate) mod nearby;
pub(crate) mod nitrous;
pub(crate) mod opening;
pub(crate) mod motor;
mod order;
pub(crate) mod passing;
mod phone;
pub(crate) mod power;
mod pried;
pub(crate) mod probe;
mod push;
pub(crate) mod rag;
mod rain;
pub(crate) mod recoil;
mod rack;
pub(crate) mod reload;
pub(crate) mod revving;
mod road;
pub(crate) mod roar;
pub(crate) mod rod;
mod route;
mod scale;
mod scrape;
pub(crate) mod scenes;
pub(crate) mod seat;
mod shape;
pub(crate) mod shop;
pub(crate) mod small;
mod snow;
mod soft;
mod sound;
mod starter;
pub(crate) mod swiped;
pub(crate) mod strokes;
mod studio;
pub(crate) mod tattoo;
mod things;
mod thunder;
mod ticks;
mod tread;
mod tyres;
pub(crate) mod vial;
mod splash;
mod contacts;
mod waves;
mod wires;
pub(crate) mod weights;
mod wet;
pub(crate) mod wheels;
#[cfg(test)]
mod wind;

/// Offset of the last call in a frame of the title's mixer, after all groups have been mixed; they are cleared at the
/// start of the next frame. The argument of the call is the mixer. Build 1.0.2.1.
const FRAME_CALL: usize = 0x6D_9131;
/// Offset of the function that it calls.
const FRAME_END: usize = 0x514_8D00;
/// The instruction before it (`mov rcx, rsi`), which passes the mixer as the first argument.
const BEFORE: [u8; 3] = [0x48, 0x89, 0xF1];
/// Offset of the index of the group `PadHaptics` (`u16`; also used in fishing.rs).
const PAD_HAPTICS: usize = 0xAA3_6944;
/// Samples per channel in a frame of the mixer, at 48 kHz.
const FRAME: usize = 256;

/// Gain at 100%, relative to the title's mix: +20 dB.
const LOUDER: f32 = 10.0;

type FrameFn = unsafe extern "system" fn(usize);
static FRAME_WAS: AtomicUsize = AtomicUsize::new(0);
/// Base address of the title's image; 0 until the mixer is hooked.
static BASE: AtomicUsize = AtomicUsize::new(0);

/// Passes the frames from the title's mixer thread to the sound thread.
static RING: Ring = Ring::new();
/// Whether the sound thread needs the frames.
static LISTENS: AtomicBool = AtomicBool::new(false);
/// Rumble that the launcher requests for the heavy left motor and the light right one, 0 to 1 (`f32` bits).
static MOTORS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

/// State of the playback, for the menu and for the modules that depend on it ([`plays`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum Is {
    Off,
    /// Searching for the controller's audio output, or opening it.
    Looks,
    Plays,
    NoOutput,
    TwoChannels,
    /// The controller is muted in Windows: unmuting failed, or it was muted during playback.
    Muted,
    /// The title's mixer could not be hooked.
    NotHere,
}
static IS: AtomicU8 = AtomicU8::new(Is::Off as u8);
/// The volume of the actuators in Windows is below 50%, or the controller is muted there.
static LOW: AtomicBool = AtomicBool::new(false);
/// The launcher plays haptics of its own on the output, and these are muted.
static INSTEAD: AtomicBool = AtomicBool::new(false);
/// The stream is open in exclusive mode.
static EXCLUSIVE: AtomicBool = AtomicBool::new(false);
/// What prevents exclusive mode now ([`Occupancy::to_u32`]), for the menu. 0: nothing, or it is disabled.
static SHARED_BY: AtomicU32 = AtomicU32::new(0);
/// The controller has one volume for its speaker and its actuators, and it has been raised: out.rs mutes the speaker by
/// a report.
static SHUTS: AtomicBool = AtomicBool::new(false);

fn is(what: Is) -> bool {
    IS.load(Acquire) == what as u8
}

fn now_is(what: Is) {
    IS.store(what as u8, Release);
}

/// Whether the haptics play now. Reports must not request the ordinary rumble meanwhile.
pub(crate) fn plays() -> bool {
    is(Is::Plays)
}

/// Whether the feel "clear" is selected (soft.rs). Most effects that the mod generates itself are only available with
/// it.
pub(crate) fn is_new() -> bool {
    soft::anew(crate::settings::haptics_feel())
}

/// Whether the controller's speaker has to be muted by a report.
pub(crate) fn shuts() -> bool {
    SHUTS.load(Acquire)
}

/// Called by out.rs: the rumble that the launcher's last report requests.
pub(crate) fn motors(asked: [f32; 2]) {
    for (to, m) in MOTORS.iter().zip(asked) {
        to.store(m.to_bits(), Relaxed);
    }
}

/// The rumble that was last requested.
#[cfg(test)]
pub(crate) fn asked() -> [f32; 2] {
    [0, 1].map(|i| f32::from_bits(MOTORS[i].load(Relaxed)))
}

/// Description of the state for the menu. None: nothing to display.
pub(crate) fn note() -> Option<&'static str> {
    if is(Is::Plays) {
        Some(if LOW.load(Relaxed) {
            "The controller's volume in Windows is low: turn it up for stronger haptics."
        } else if INSTEAD.load(Relaxed) {
            "Playing in place of your launcher's own."
        } else if EXCLUSIVE.load(Relaxed) {
            "Playing, straight to the controller."
        } else {
            Occupancy::from_u32(SHARED_BY.load(Relaxed)).note().unwrap_or("Playing.")
        })
    } else if is(Is::NoOutput) {
        Some("No sound output of the controller found. It needs the USB cable.")
    } else if is(Is::TwoChannels) {
        Some("The controller has two channels in Windows: set it to four (quadraphonic).")
    } else if is(Is::Muted) {
        Some("The controller is muted in Windows: turn its volume up for the haptics.")
    } else {
        None
    }
}

/// The two channels of `PadHaptics` in the title's `mixer`. None: the group does not exist, or it does not have two
/// channels.
///
/// # Safety
///
/// Called only on the mixer thread, with its mixer, at the end of a frame.
unsafe fn channels<'a>(mixer: usize) -> Option<[&'a [f32; FRAME]; 2]> {
    // SAFETY: guaranteed by the caller; the title has just used the same data.
    unsafe {
        let index = usize::from(((BASE.load(Relaxed) + PAD_HAPTICS) as *const u16).read());
        let groups = ((mixer + 0x18) as *const usize).read();
        if index >= ((mixer + 0x14) as *const u32).read() as usize || groups == 0 {
            return None;
        }
        let group = groups + index * 0x820;
        let of = |i: usize| ((group + 0x670 + i * 8) as *const *const [f32; FRAME]).read().as_ref();
        if ((group + 0x7D0) as *const u32).read() != 2 {
            return None;
        }
        Some([of(0)?, of(1)?])
    }
}

/// Replaces the last call in a frame of the title's mixer: all groups have been mixed.
unsafe extern "system" fn frame(mixer: usize) {
    let _inside = crate::unload::Inside::enter();
    if LISTENS.load(Relaxed) && !crate::unload::gone() {
        let _timed = Timed::start(Site::Mixer);
        // SAFETY: this is the mixer thread, and `mixer` is its mixer.
        if let Some([left, right]) = unsafe { channels(mixer) } {
            // SAFETY: as above. `RING.got()` is the position at which the ring stores this frame.
            unsafe {
                clubs::frame(mixer, RING.got());
                scenes::frame(mixer, RING.got());
                motor::frame(mixer, RING.got());
            }
            match kinds::frame([left, right]) {
                Some([left, right]) => RING.push(&left, &right),
                None => RING.push(left, right),
            }
        }
        order::frame();
        listen::frame();
        seat::frame(RING.got());
    }
    // SAFETY: the original target of the call.
    unsafe { std::mem::transmute::<usize, FrameFn>(FRAME_WAS.load(Acquire))(mixer) }
}

/// Redirects that call to [`frame`]. Returns whether its target was still the title's own function.
///
/// # Safety
///
/// `base` is the mapped title of build 1.0.2.1, and this module stays loaded while the call leads here (unload.rs).
unsafe fn hook(base: usize) -> Result<bool, String> {
    let at = base + FRAME_CALL;
    if crate::loader::peek::<[u8; 3]>(at - 3) != Some(BEFORE) {
        return Err("other code before it".into());
    }
    let (old, goes) = crate::title::call(at).ok_or("other code there")?;
    let page = crate::title::page_near(at).ok_or("no memory near the title")?;
    // SAFETY: a newly allocated page; the five bytes of the call lie within eight aligned bytes.
    unsafe {
        // jmp [rip+0], followed by the address
        (page as *mut [u8; 6]).write([0xFF, 0x25, 0, 0, 0, 0]);
        ((page + 6) as *mut usize).write_unaligned(frame as *const () as usize);
        let mut was = 0;
        if VirtualProtect(page as *const c_void, 4096, PAGE_EXECUTE_READ, &mut was) == 0 {
            return Err("the jump cannot be made to run".into());
        }
        BASE.store(base, Relaxed);
        FRAME_WAS.store(goes, Release);
        let far = i32::try_from(page as isize - (at + 5) as isize).map_err(|_| "too far")?.to_le_bytes();
        crate::loader::patch(at, &old, &[0xE8, far[0], far[1], far[2], far[3]])?;
    }
    Ok(goes == base + FRAME_END)
}

/// Whether the code that [`hook`] and [`kinds::hook`] change is there as expected. Changes nothing.
pub(crate) fn fits(base: usize) -> bool {
    let there = |at: usize, before: [u8; 3]| crate::loader::peek::<[u8; 3]>(at - 3) == Some(before) && crate::title::call(at).is_some();
    there(base + FRAME_CALL, BEFORE) && there(base + kinds::GIVE_CALL, kinds::BEFORE)
}

/// Whether an earlier run of the game ended without restoring the volumes that the haptics had changed in Windows.
pub(crate) fn unfinished() -> bool {
    Kept::filed()
}

/// The option is enabled; the sound thread is running; the mod is being unloaded, or the program ends.
static WANTED: AtomicBool = AtomicBool::new(false);
static RUNS: AtomicBool = AtomicBool::new(false);
static LEAVES: AtomicBool = AtomicBool::new(false);
static THREAD: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

fn wanted() -> bool {
    WANTED.load(Relaxed) && !LEAVES.load(Acquire)
}

/// Called by the script once per frame. If the option is enabled, the mixer is hooked (once, for as long as the mod is
/// loaded) and the sound thread runs. If it is disabled, the thread is started only if volumes in Windows have to be
/// restored.
pub(crate) fn poll() {
    let on = crate::settings::haptics();
    WANTED.store(on, Relaxed);
    if LEAVES.load(Relaxed) {
        return;
    }
    if !on {
        // Once: an earlier run of the game may have ended without restoring the volumes.
        static LOOKED: AtomicBool = AtomicBool::new(false);
        if !LOOKED.swap(true, Relaxed) && !Kept::read().is_empty() {
            start();
        }
        return;
    }
    if is(Is::NotHere) {
        return;
    }
    let feel = crate::settings::haptics_feel();
    kinds::set(if soft::anew(feel) { crate::settings::haptics_shares() } else { crate::settings::haptics_kinds() }, soft::anew(feel));
    order::set(crate::settings::haptics_order(), feel);
    order::balances(if soft::anew(feel) { crate::settings::haptics_balance() } else { 0 });
    if BASE.load(Relaxed) == 0 {
        // SAFETY: the build has been checked (lib.rs), and the script runs only while the mod is loaded.
        match unsafe { hook(crate::title::base()) } {
            Ok(own) => tracing::info!("haptics: taken from the mixer{}", if own { "" } else { ", beside another mod there" }),
            Err(e) => {
                tracing::warn!("haptics: not here, {e}");
                return now_is(Is::NotHere);
            }
        }
        scale::starts(crate::loader::library_name().as_deref());
        // SAFETY: as above.
        match unsafe { kinds::hook(crate::title::base()) } {
            Ok(own) => tracing::info!("haptics: each kind by its own strength{}", if own { "" } else { ", beside another mod there" }),
            Err(e) => tracing::warn!("haptics: all kinds have the same strength, {e}"),
        }
    }
    start();
}

/// Starts the sound thread, unless it is running already.
fn start() {
    if !RUNS.swap(true, AcqRel) {
        *THREAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::thread::spawn(run));
    }
}

/// Ends playback, as the mod is being unloaded or the program ends.
pub(crate) fn leave() {
    LEAVES.store(true, Release);
}

/// Maximum time that the end of the program waits for the haptics.
const AT_THE_END: Duration = Duration::from_millis(300);

/// Called when the program ends, while its threads are still running (ends.rs): waits until the haptics have faded out
/// and have restored their changes in Windows, at most [`AT_THE_END`]. Returns at once if the sound thread is not
/// running.
pub(crate) fn end() {
    leave();
    // If this thread holds the loader lock, waiting could be a deadlock, as the sound thread may need it to finish.
    if crate::loader::locked() {
        return;
    }
    let until = Instant::now() + AT_THE_END;
    while RUNS.load(Acquire) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Waits until the sound thread has ended, after [`leave`].
pub(crate) fn join() {
    let thread = THREAD.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(thread) = thread {
        let _ = thread.join();
    }
    measure::leave();
}

/// Resets the state when the sound thread ends, also after a panic.
struct Ends;
impl Drop for Ends {
    fn drop(&mut self) {
        LISTENS.store(false, Relaxed);
        SHUTS.store(false, Release);
        EXCLUSIVE.store(false, Relaxed);
        now_is(Is::Off);
        RUNS.store(false, Release);
    }
}

/// Waits for `ms`, or until `so` returns false.
fn rest_while(ms: u64, so: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_millis(ms);
    while so() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Waits for `ms`, or until the option is disabled or playback has to end.
fn rest(ms: u64) {
    rest_while(ms, wanted);
}

/// The audio output of the controller in use. Over Bluetooth it has none, even if another controller is connected by
/// cable.
fn find(sounds: &Sounds) -> Result<Output, Missing> {
    match crate::out::pad() {
        (_, true) => Err(Missing::NoOutput),
        (pid, false) => sounds.find(pid),
    }
}

fn run() {
    let _ends = Ends;
    let Some(mut sounds) = Sounds::new() else {
        tracing::warn!("haptics: Windows' audio interface is not available");
        // Keeps the thread running until the option is disabled, as `poll` would otherwise start it again in the next
        // frame.
        return rest(u64::from(u32::MAX));
    };
    let mut kept = Kept::read();
    all_of_it(&mut sounds, &mut kept, &mut RoutePolicy::new());
    // The end of the program waits for this message, too. If it is missing, the program was terminated from outside, or
    // the time was not sufficient.
    if let Some(how) = crate::ends::how() {
        tracing::info!("haptics: the program ends ({how}): {}", volumes(&kept));
    }
}

/// State of the volumes in Windows, for the log.
fn volumes(kept: &Kept) -> &'static str {
    if kept.is_empty() { "Windows' volumes are as they were" } else { "the next start puts Windows' volumes back" }
}

/// Plays while the option is enabled, then restores what was changed in Windows.
fn all_of_it(sounds: &mut Sounds, kept: &mut Kept, policy: &mut RoutePolicy) {
    loop {
        if wanted() {
            now_is(Is::Looks);
            LISTENS.store(true, Relaxed);
            while_wanted(sounds, kept, policy);
            LISTENS.store(false, Relaxed);
            SHUTS.store(false, Release);
            now_is(Is::Off);
        }
        // Volumes are still changed if the output was disconnected in the meantime, or since an earlier run of the
        // game. They are restored as soon as the output is available.
        if kept.is_empty() {
            return;
        }
        match find(sounds) {
            Ok(output) => {
                if let Err(e) = put_theirs_back(&output, kept) {
                    tracing::info!("haptics: the launcher's volumes are not restored yet ({e:#010x})");
                }
                put_back(&output, kept);
                if !wanted() {
                    return;
                }
            }
            Err(_) if LEAVES.load(Acquire) => return,
            Err(_) => rest_while(3000, || !WANTED.load(Relaxed) && !LEAVES.load(Acquire)),
        }
    }
}

/// Finds the controller's output and plays on it, again after each interruption, as long as the option is enabled.
fn while_wanted(sounds: &mut Sounds, kept: &mut Kept, policy: &mut RoutePolicy) {
    // Last message about a missing output, about a lost one and about the controller's volume: none is repeated.
    let (mut said, mut went, mut told) = (None, None, String::new());
    let mut muted = false;
    while wanted() {
        let output = match find(sounds) {
            Ok(output) => output,
            Err(why) => {
                now_is(if matches!(why, Missing::Channels(_)) { Is::TwoChannels } else { Is::NoOutput });
                policy.on_disconnect();
                if said != Some(why) {
                    said = Some(why);
                    tracing::info!("haptics: no sound output of the pad to play on ({why:?}); looked for again every 3 s");
                }
                rest(3000);
                // The Windows audio service may have been restarted.
                if matches!(why, Missing::Failed(_))
                    && let Some(new) = Sounds::new()
                {
                    *sounds = new;
                }
                continue;
            }
        };
        said = None;
        let line = open_up(&output, kept);
        if line != told {
            if !line.is_empty() {
                tracing::info!("haptics: {line}");
            }
            told = line;
        }
        let began = Instant::now();
        let end = if output.felt() == Some(0.0) {
            Ok(End::Muted)
        } else {
            open_stream(&output, policy).and_then(|stream| {
                (went, muted) = (None, false);
                play(&output, stream, policy, kept)
            })
        };
        match end {
            Ok(why) => {
                put_back(&output, kept);
                // Not earlier: the speaker would be audible until the volume is restored.
                SHUTS.store(false, Release);
                match why {
                    End::Off | End::Alone => {}
                    End::Left => {
                        tracing::info!("haptics: suspended, as the launcher has released the controller and the game does not run: {}", volumes(kept));
                        let at = crate::pad::layer_at();
                        while wanted() && crate::paused() && crate::pad::layer_at() == at {
                            rest(50);
                        }
                    }
                    End::Muted => {
                        if !muted {
                            tracing::info!("haptics: the controller is muted in Windows: suspended, and the ordinary rumble is used");
                        }
                        now_is(Is::Muted);
                        // Muted 4 s or more after the start of playback: this was done manually, and playback waits
                        // until it is undone.
                        let settled = began.elapsed() >= Duration::from_secs(4);
                        while wanted() && settled && output.felt() == Some(0.0) {
                            rest(1000);
                        }
                        // Otherwise unmuting failed, or Windows reported it late: another attempt after 5 s.
                        muted = !settled;
                        if muted {
                            rest(5000);
                        }
                    }
                }
            }
            Err(e) => {
                now_is(Is::Looks);
                if went != Some(e) {
                    went = Some(e);
                    tracing::info!("haptics: the pad's sound output is gone or has changed ({e:#010x}); looked for again");
                }
                // The launcher's haptics are restored until playback resumes, if the output still exists; otherwise at
                // the next opportunity.
                let _ = put_theirs_back(&output, kept);
                rest(1000);
            }
        }
    }
}

/// State shared by the sound thread and the monitoring thread ([`look`]).
#[derive(Default)]
struct Both {
    /// Playback has ended, and the monitoring thread has to end as well.
    ends: AtomicBool,
    /// The controller is muted in Windows.
    muted: AtomicBool,
    /// The mod's own signal ended long enough ago that the level of the output's meter belongs to another session.
    silent: AtomicBool,
    /// Reasons against exclusive mode ([`Occupancy::to_u32`]).
    occupancy: AtomicU32,
}

/// The launcher's own haptics on the same output, and statistics about them for the log.
#[derive(Default)]
struct Beside {
    /// Whether there has been a message that a session cannot be muted, and one that a session was unmuted again.
    said: [bool; 2],
    /// Statistics since the last message: maximum number of sessions; peak levels by their own meters (speaker,
    /// actuators); how often a session was unmuted again; highest level of another session at the actuators; and
    /// longest duration of a check, as Windows may respond slowly.
    there: usize,
    loud: [f32; 2],
    again: u32,
    felt: f32,
    took: Duration,
}

impl Beside {
    /// Returns the statistics as text and resets them. None: there were neither sessions nor signals of others.
    fn told(&mut self) -> Option<String> {
        let said = self.said;
        let Self { there, loud: [speaker, own], again, felt, took, .. } = std::mem::replace(self, Self { said, ..Self::default() });
        (there > 0 || felt > 0.0).then(|| {
            let took = took.as_secs_f32() * 1000.0;
            format!("{there} of the launcher's own: {own:.3} on the actuators, {speaker:.3} on the speaker, opened again {again}x; felt beside ours: {felt:.3}; looked for in {took:.1} ms at most")
        })
    }

    /// Mutes the actuator channels of all sessions of the launcher on the output, including those that were created or
    /// unmuted since the last check. The previous volume is stored until it is restored, as Windows may keep the
    /// changed one for that program, even after a crash of the game. Returns the number of muted sessions.
    fn shut(&mut self, output: &Output, kept: &mut Kept) -> usize {
        let theirs = output.theirs();
        self.there = self.there.max(theirs.len());
        let mut shut = 0;
        for theirs in theirs {
            if let Ok(theirs) = &theirs {
                self.loud = [0, 1].map(|i| self.loud[i].max(theirs.loud[i]));
            }
            let (id, now) = match theirs.and_then(|t| t.shut().map(|now| (t.id, now))) {
                Ok(done) => done,
                Err(e) => {
                    if !std::mem::replace(&mut self.said[0], true) {
                        tracing::info!("haptics: the launcher has a session of its own there that cannot be muted ({e:#010x}): both play");
                    }
                    continue;
                }
            };
            shut += 1;
            let levels = &now.was.levels[..now.was.channels];
            match kept.get(&id) {
                None => {
                    tracing::info!("haptics: the launcher has a session of its own there, its channels at {levels:?}: its actuators are muted meanwhile");
                    let mut was = now.was;
                    if was == now.left {
                        // Muted already, but no previous volume is stored: an earlier run of the game was terminated,
                        // and its file is missing. The previous volume is assumed to be 100%.
                        was.levels[2..4].fill(1.0);
                    }
                    kept.add(id, Opened { was, left: now.left });
                }
                Some(before) if now.was != now.left => {
                    self.again += 1;
                    if !std::mem::replace(&mut self.said[1], true) {
                        tracing::info!("haptics: the launcher's session was unmuted, its channels at {levels:?}: muted again");
                    }
                    // The launcher may have set another volume in the meantime, which is then the one to restore. The
                    // entry is also stored again if the file is missing.
                    if before.was.levels[2..4] != now.was.levels[2..4] || !Kept::filed() {
                        kept.add(id, now);
                    }
                }
                Some(_) => {}
            }
        }
        shut
    }
}

/// Monitors the output on a thread of its own, because a slow response from Windows would otherwise interrupt playback.
/// It mutes the launcher's own haptics (checked four times a second), and determines what else uses the output (twice a
/// second), the controller's volume in Windows and the output latency (once a second).
fn look(same: &Same, kept: &mut Kept, both: &Both) {
    let sounds = Sounds::new();
    let output = match sounds.as_ref().map(|sounds| sounds.again(same)) {
        Some(Ok(output)) => output,
        // The device no longer exists; the sound thread detects this as well.
        no => return tracing::info!("haptics: the other audio sessions there cannot be read ({:#010x})", no.and_then(Result::err).unwrap_or(0)),
    };
    let (mut beside, mut told, mut estimator) = (Beside::default(), Instant::now(), latency::Estimator::new());
    // The use of the device that was logged last, and when.
    let mut logged = None::<(Instant, route::DeviceUse)>;
    for n in 0u32.. {
        let began = Instant::now();
        // In exclusive mode the device has no other sessions.
        let shut = if EXCLUSIVE.load(Relaxed) { 0 } else { beside.shut(&output, kept) };
        if n % 2 == 0 {
            let used = output.device_use(crate::pad::headphones());
            both.occupancy.store(used.occupancy(EXCLUSIVE.load(Relaxed)).to_u32(), Release);
            // Changes are logged at most every 10 s.
            if logged.as_ref().is_none_or(|(at, last)| *last != used && at.elapsed() >= Duration::from_secs(10)) {
                tracing::info!("haptics: {used}");
                logged = Some((Instant::now(), used));
            }
        }
        if n % 4 == 0 {
            let felt = output.felt();
            LOW.store(felt.is_some_and(|v| v < 0.5), Relaxed);
            // If the output is Windows' default, the launcher's session carries the game's ordinary sound, not haptics.
            INSTEAD.store(shut > 0 && !output.is_default(), Relaxed);
            // In the first check, Windows may still report the volume from before it was raised.
            both.muted.store(n > 0 && felt == Some(0.0), Release);
        }
        let heard = both.silent.load(Relaxed).then(|| output.heard()).flatten();
        // The level belongs to another session only if the mod is still silent after it was read.
        if both.silent.load(Relaxed) {
            beside.felt = beside.felt.max(heard.unwrap_or(0.0));
        }
        beside.took = beside.took.max(began.elapsed());
        if n % 4 == 1 {
            estimator.update(recoil::micros());
        }
        if n == 4 {
            tracing::info!("haptics: a second later: {}", output.about());
        }
        let ends = both.ends.load(Acquire);
        if ends || told.elapsed() >= Duration::from_secs(30) {
            told = Instant::now();
            if let Some(line) = beside.told() {
                tracing::info!("haptics: 30 s: {line}");
            }
            tracing::info!("haptics: 30 s: {}", estimator.summary());
        }
        if ends {
            break;
        }
        std::thread::park_timeout(Duration::from_millis(250));
    }
    INSTEAD.store(false, Relaxed);
}

/// Restores the actuator volume of the launcher's sessions, unless it has been changed by another program since. For a
/// session that no longer exists, a new one is created, as Windows keeps the volume for the next one. What cannot be
/// restored now remains stored; if the session belongs to another program, it is restored at that program's next start.
fn put_theirs_back(output: &Output, kept: &mut Kept) -> Result<(), i32> {
    let mut done = Ok(());
    for id in output.id().map(|own| kept.on(&own)).unwrap_or_default() {
        let Some(shut) = kept.get(&id).copied() else { continue };
        let theirs = output.theirs().into_iter().flatten().find(|t| t.id == id).map_or_else(|| output.join(id.clone()), Ok);
        match theirs.and_then(|t| if t.now()?.levels[2..4] == shut.left.levels[2..4] { t.set(&shut.was) } else { t.now() }) {
            Ok(now) => {
                kept.take(&id);
                tracing::info!("haptics: the launcher's volumes are restored: {:?}", &now.levels[..now.channels]);
            }
            Err(e) => done = Err(e),
        }
    }
    done
}

/// Restores the controller's previous volume in Windows, unless it has been changed manually since.
fn put_back(output: &Output, kept: &mut Kept) {
    let id = output.id().unwrap_or_default();
    if let Some(opened) = kept.get(&id) {
        output.put_back(opened);
        kept.take(&id);
    }
}

/// Raises the volume of the actuators in Windows, while the speaker stays as quiet as before, and stores the previous
/// volume. If it is raised already, by an earlier run of the game or before the controller was disconnected, the volume
/// stored at that time is kept. Returns the result for the log (empty: there is nothing to restore).
fn open_up(output: &Output, kept: &mut Kept) -> String {
    let now = output.open_up(false).or_else(|e| {
        // The controller has one volume for all channels. If the output is muted and is not Windows' default, the
        // speaker is muted by a report instead, and all channels are raised. Otherwise the volume is not changed, as
        // connected headphones would become louder, too.
        if e != ONE_FOR_ALL || output.felt().is_none_or(|v| v > 0.0) || output.is_default() {
            return Err(e);
        }
        SHUTS.store(true, Release);
        let until = Instant::now() + Duration::from_millis(500);
        while !crate::out::shut() {
            if Instant::now() >= until || !wanted() {
                return Err(e);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(20));
        output.open_up(true)
    });
    match now {
        Ok(now) => {
            let id = output.id().unwrap_or_default();
            if now.was != now.left {
                kept.add(id.clone(), now);
            }
            // Also if the volume was raised earlier: by a previous run of the game, or before the controller was
            // disconnected.
            let shuts = kept::louder(kept.get(&id).unwrap_or(&now));
            SHUTS.store(shuts, Release);
            kept.get(&id).map_or(String::new(), |opened| {
                let how = if shuts { "muted by the controller itself" } else { "unchanged" };
                format!("the actuators opened in Windows, the speaker {how}: {:?}, now {:?}", opened.was, now.left)
            })
        }
        Err(e) => {
            SHUTS.store(false, Release);
            format!("the pad's volume in Windows stays as it is ({e:#010x})")
        }
    }
}

/// Why playback ends.
#[derive(Clone, Copy)]
enum End {
    Off,
    /// The controller is muted in Windows: the haptics would not be felt, and there is no ordinary rumble while they
    /// play.
    Muted,
    /// The launcher no longer reads the controller while the game counts as paused ([`LetGo`]).
    Left,
    /// Diagnostic builds: clicks are played in exclusive mode for a few seconds ([`measure::alone`]), then playback
    /// continues.
    Alone,
}

/// Number of frames played without a read by the launcher after which it counts as stopped: 0.25 s, during which it
/// usually reads the controller more than 60 times.
const UNREAD: usize = 12_000;

/// Detects that the launcher no longer reads the controller while the game counts as paused. It usually reads it
/// continuously, also during a pause. If it does not, the game has crashed, or it is being terminated in a way that
/// ends.rs cannot detect, and less than a second may remain.
struct LetGo {
    /// Time of the last read (ms), whether there has been one since playback started, and the number of frames played
    /// since.
    at: u64,
    reads: bool,
    played: usize,
}

impl LetGo {
    fn new(at: u64) -> Self {
        Self { at, reads: false, played: 0 }
    }

    /// Called after `played` more frames; returns whether the launcher has stopped. Frames are counted instead of using
    /// the clock, as a stall of the whole process stops playback as well. `at`: time of the last read (ms); `still`:
    /// the game counts as paused.
    fn turn(&mut self, played: usize, at: u64, still: bool) -> bool {
        if at != self.at {
            *self = Self { at, reads: true, played: 0 };
        }
        self.played = self.played.saturating_add(played);
        self.reads && still && self.played >= UNREAD
    }
}

/// Monotonic time in seconds.
pub(crate) fn seconds() -> f64 {
    recoil::micros() as f64 / 1e6
}

/// What else uses the controller's audio device, including headphones on its jack (from the input reports).
/// `exclusive`: the haptics are using it in exclusive mode.
fn occupancy(output: &Output, exclusive: bool) -> Occupancy {
    output.device_use(crate::pad::headphones()).occupancy(exclusive)
}

/// Repeats `open` for up to 200 ms while the device is in use: Windows releases the mod's previous stream with a delay.
fn retry_while_in_use<T, E>(mut open: impl FnMut() -> Result<T, E>, code: impl Fn(&E) -> i32) -> Result<T, E> {
    for _ in 0..8 {
        match open() {
            Err(e) if code(&e) == IN_USE && wanted() => std::thread::sleep(Duration::from_millis(25)),
            result => return result,
        }
    }
    open()
}

/// See [`RoutePolicy::select`]. Stores the reason for shared mode for the menu.
fn select(policy: &mut RoutePolicy, now: f64, occupancy: Occupancy, exclusive: bool) -> Result<u32, SharedReason> {
    let selected = policy.select(now, crate::settings::haptics_straight(), occupancy, exclusive);
    SHARED_BY.store(if let Err(SharedReason::Occupied(by)) = selected { by.to_u32() } else { 0 }, Relaxed);
    selected
}

/// Opens the stream in the mode selected by `policy`. If exclusive mode is not available, shared mode is used at once.
fn open_stream(output: &Output, policy: &mut RoutePolicy) -> Result<Playback, i32> {
    let exclusive = match select(policy, seconds(), occupancy(output, false), false) {
        Ok(frames) => retry_while_in_use(|| output.open_exclusive(frames), |e| e.0).map_err(|e| {
            policy.on_failure(seconds());
            format!("exclusive mode is not available ({})", e.1)
        }),
        Err(reason) => Err(reason.to_string()),
    };
    let stream = match exclusive {
        Ok(stream) => Playback::Exclusive(stream),
        Err(reason) => {
            tracing::info!("haptics: shared mode: {reason}");
            Playback::Shared(retry_while_in_use(|| output.open(), |e| *e)?)
        }
    };
    let block_ms = stream.exclusive().map(|s| s.block_frames() as f32 * 1000.0 / rain::RATE);
    EXCLUSIVE.store(block_ms.is_some(), Relaxed);
    latency::reset(block_ms.map_or(latency::SHARED_MS, |ms| latency::EXCLUSIVE_MS + ms));
    Ok(stream)
}

/// Duration of the silent stream that precedes one in exclusive mode (ms).
const RUN_UP_MS: u32 = 100;

/// A stream in exclusive mode that starts directly after another one has a latency that is shorter by 20 ms (measured with blocks of 5 ms:
/// 37 instead of 57 ms), and keeps it until its end. So the first one only plays silence for a moment, and a second one follows. Called
/// directly before the first block.
fn runs_up(stream: Playback, output: &Output, policy: &mut RoutePolicy) -> Result<Playback, i32> {
    let Playback::Exclusive(mut first) = stream else { return Ok(stream) };
    let frames = first.block_frames();
    first.runs_silent(RUN_UP_MS)?;
    drop(first);
    match retry_while_in_use(|| output.open_exclusive(frames), |e| e.0) {
        Ok(second) => Ok(Playback::Exclusive(second)),
        Err(e) => {
            tracing::info!("haptics: the second stream in exclusive mode: {}", e.1);
            policy.on_failure(seconds());
            open_stream(output, policy)
        }
    }
}

/// Number of blocks played as a fade-out before a stream is closed, about 40 ms: the gain falls to 0 within the first
/// one, then the limiter runs empty, then the driver's buffer, whose remaining content is discarded by the stop.
fn fade_blocks(stream: &Playback) -> u32 {
    stream.exclusive().map_or(4, |s| (40 * rain::RATE as u32 / 1000).div_ceil(s.block_frames()).max(2))
}

/// A stream is reopened during silence of this duration (ms), or after this maximum delay (s): the first value applies
/// if the block length has to increase, as more underruns are to be expected; the second one if only the latency
/// improves.
const SILENCE_MS: u128 = 150;
const MAX_DELAY: [f64; 2] = [1.5, 20.0];

/// Whether the stream has to be reopened, and the maximum delay until then (s). `underruns`: the number handled so far.
fn reopen_delay(stream: &Playback, policy: &mut RoutePolicy, both: &Both, underruns: &mut u32) -> Option<f64> {
    let (now, exclusive) = (seconds(), stream.exclusive());
    let occupancy = Occupancy::from_u32(both.occupancy.load(Acquire)).with(Occupancy::HEADPHONES, crate::pad::headphones());
    while let Some(s) = exclusive && *underruns < s.underruns() {
        *underruns += 1;
        if let Some(longer) = policy.on_underrun(now)
            && (longer || *underruns == 1)
        {
            tracing::info!("haptics: underrun in exclusive mode; the stream is reopened during silence{}", if longer { " with longer blocks" } else { "" });
        }
    }
    match (exclusive, select(policy, now, occupancy, exclusive.is_some())) {
        (Some(s), Ok(frames)) if frames > s.block_frames() => Some(MAX_DELAY[0]),
        // An underrun raises the latency until the stream is reopened (measured: 30 ms after a stall of 35 ms).
        (Some(s), Ok(_)) => (s.underruns() > 0).then_some(MAX_DELAY[1]),
        (Some(_), Err(_)) => Some(0.0),
        (None, selected) => selected.is_ok().then_some(MAX_DELAY[1]),
    }
}

/// Plays until one of the reasons in [`End`] applies or the output is lost (an error). The launcher's own haptics are
/// muted meanwhile.
fn play(output: &Output, stream: Playback, policy: &mut RoutePolicy, kept: &mut Kept) -> Result<End, i32> {
    tracing::info!("haptics: playing on {}; {}", output.about(), stream.info());
    let (same, both) = (output.same(), Both::default());
    both.occupancy.store(occupancy(output, stream.exclusive().is_some()).to_u32(), Relaxed);
    // First the reports: the controller mutes the haptics while a report requests rumble, which out.rs removes once
    // this state is set. The launcher's sessions follow (`look`).
    now_is(Is::Plays);
    let end = std::thread::scope(|threads| {
        let looks = threads.spawn(|| look(&same, kept, &both));
        let end = sound(output, stream, policy, &both);
        EXCLUSIVE.store(false, Relaxed);
        if end.is_err() {
            // The output is lost: reports may request the ordinary rumble again at once.
            now_is(Is::Looks);
        }
        both.ends.store(true, Release);
        looks.thread().unpark();
        end
    });
    if matches!(end, Ok(End::Alone)) {
        measure::alone(output);
    }
    if end.is_ok() {
        // The haptics have faded out: first the launcher's sessions are restored, then its reports are passed on
        // unchanged again.
        if let Err(e) = put_theirs_back(output, kept) {
            tracing::info!("haptics: the launcher's volumes are not restored yet ({e:#010x})");
        }
        now_is(Is::Looks);
    }
    end
}

/// Plays the signal block by block: the title's mix, and the effects that the mod generates.
fn sound(output: &Output, mut stream: Playback, policy: &mut RoutePolicy, both: &Both) -> Result<End, i32> {
    let _hurry = Hurry::new();
    let (mut feed, mut soft, mut shape) = (Feed::new(), Soft::new(crate::settings::haptics_feel()), Shape::new());
    let (mut feet, mut ours, mut measure) = (feet::Feet::new(), Made::new(), measure::Measure::new());
    let mut rain = Rain::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut snow = Snow::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut ride = wheels::Ride::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut scenes = scenes::Scenes::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut clubs = clubs::Clubs::new();
    let mut clicks = Clicks::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut rag = rag::Rag::new();
    let mut menus = menus::Menus::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut small = Small::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut fittings = Fittings::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut animals = Animals::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut weights = Weights::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut fishing = Fishing::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut passing = Passing::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut nearby = nearby::Nearby::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut climb = climb::Climb::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut cardio = cardio::Cardio::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut footing = footing::Footing::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut items = items::Items::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut hurt = hurt::Hurt::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut canopy = canopy::Canopy::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut stun_gun = hurt::Own::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut nitrous = nitrous::Nitrous::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut fuel = fuel::Fuel::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut hub = hub::Hub::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut shop = shop::Shop::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut grass = grass::Grass::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut bang = bang::Bang::new();
    let mut recoil = Recoil::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut power = power::Power::new();
    let mut strokes = strokes::Strokes::new();
    let mut reload = reload::Reload::new();
    let mut rack = rack::Rack::new();
    let mut melee = Melee::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut fists = Fists::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut rod = rod::Rod::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut starter = Starter::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut thunder = Thunder::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let (mut left, mut tap) = (LetGo::new(crate::pad::layer_at()), latency::OutputTap::new());
    // Reopening the stream: blocks left in the fade-out, when it became necessary (s), and the underruns handled so
    // far.
    let (mut reopens_in, mut needed_since, mut underruns) = (None, None, 0);
    let mut dazed = dazed::Dazed::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut heart = heart::Heart::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut adrenaline = heart::Adrenaline::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut frail = frail::Frail::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut focus = heart::Focus::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    stream = runs_up(stream, output, policy)?;
    let now = Instant::now();
    let (mut told, mut last) = (now, now);
    // Why playback ends, and the blocks left in the fade-out.
    let (mut ends, mut fade_left) = (None, 0);
    loop {
        if ends.is_none() {
            ends = if !wanted() { Some(End::Off) } else { both.muted.load(Acquire).then_some(End::Muted).or(measure.over().then_some(End::Alone)) };
        }
        // During a fade-out the gain falls to 0 within the first block; the following blocks contain the rest from the
        // limiter.
        let fading = ends.is_some() || reopens_in.is_some();
        let strength = if fading { 0.0 } else { crate::settings::haptics_strength() };
        let rumble = strength * crate::settings::haptics_rumble();
        let motors = [0, 1].map(|i| if fading { 0.0 } else { f32::from_bits(MOTORS[i].load(Relaxed)) });
        let made = stream.turn(|block| {
            let _timed = Timed::start(Site::Haptics);
            feed.take(&RING, block);
            soft.step(block, crate::settings::haptics_feel());
            // The generated effects are not processed by `soft`: their waveforms are already smooth and of low
            // frequency.
            let (steps, how, snows) = (crate::settings::haptics_footsteps() / LOUDER, crate::rain::how(), crate::rain::snow());
            let crunches = crate::settings::haptics_crunch() / LOUDER;
            (feet.gaits, feet.in_snow, feet.in_water, feet.stairs) = (crate::settings::haptics_gaits(), crate::settings::haptics_in_snow(), crate::settings::haptics_water(), crate::settings::haptics_stairs());
            (feet.anew, feet.slush) = (soft::anew(crate::settings::haptics_feel()), crate::snow::wet());
            (rain.anew, snow.anew) = (feet.anew, feet.anew);
            let from = feed.at().saturating_sub(block.len() as u64);
            clicks.lighter = crate::settings::haptics_lighter();
            clicks.hears(from, block.len(), feet.anew.then(crate::settings::haptics_shares));
            rag.hears(crate::settings::molotov_light(), crate::pad::for_triggers().1);
            climb.turn(if feet.anew { crate::settings::haptics_climbing() } else { 0.0 });
            // No footsteps are generated in a cutscene (steps.rs). With haptics for cutscenes, effects of the
            // surroundings, such as grass, are replaced by those derived from the scene's sound (scenes.rs).
            let felt = scenes.hears(from, block.len(), if feet.anew { crate::settings::haptics_scenes() } else { 0.0 });
            clubs.hears(from, block.len(), if feet.anew { crate::settings::haptics_clubs() } else { 0.0 });
            // Interface sounds of scripts and contacts of breaking in, except in a cutscene with haptics.
            menus.hears(from, block.len(), (feet.anew && !felt).then(|| (crate::settings::haptics_shares(), crate::settings::haptics_things())));
            let handles = feet.anew && !scenes::plays() && !crate::title::driving();
            items.hears(from, block.len(), if handles { crate::settings::haptics_things() } else { 0.0 });
            feet.wet.hears(from, block.len(), if handles { crate::settings::haptics_water() } else { 0.0 });
            rod.hears(from, block.len(), if handles { crate::settings::haptics_fishing() } else { 0.0 });
            let things = if feet.anew && !scenes::plays() { crate::settings::haptics_things() } else { 0.0 };
            items.vial.hears(from, block.len(), things);
            items.tattoo.hears(from, block.len(), things);
            items.switches(block.len(), things);
            items.pried.hears(from, block.len(), if handles { things } else { 0.0 });
            items.kitchen.hears(from, block.len(), if handles { things } else { 0.0 });
            // The script stands still in the pause menu and cannot report the end of a stun.
            hurt.hears(from, block, if feet.anew && !crate::paused() { crate::settings::haptics_hurt() } else { 0.0 });
            canopy.turn(block.len(), if feet.anew { crate::settings::haptics_shares()[Kind::Parachute as usize] } else { 0.0 });
            stun_gun.hears(from, block.len(), if feet.anew { crate::settings::haptics_shots() } else { 0.0 });
            shop.hears(from, block.len(), if feet.anew && !felt { crate::settings::haptics_tuning() } else { 0.0 });
            thunder.hears(from, block.len(), if feet.anew && !felt { crate::settings::haptics_shares()[Kind::Weather as usize] } else { 0.0 });
            passing.turn(from, Instant::now());
            ride.habit().turn(feet.anew && crate::settings::haptics_habit());
            nearby.turn(Instant::now(), feet.anew, ride.habit());
            ride.turn(from, block.len());
            // The overall strength is included: a level above the range of the actuators lets the recoil last longer
            // instead of being clipped (recoil.rs).
            let strong = if feet.anew { crate::settings::haptics_shots() * crate::settings::haptics_recoil() * strength } else { 0.0 };
            recoil.turn(block.len(), recoil::How { strong, punch: crate::settings::haptics_punch() }, handles);
            bang.hears(from, block.len(), recoil.listens(), |round| recoil.comes(round));
            recoil.learns(block.len(), |to| bang.kept(to));
            if recoil.plays() && crate::title::driving() {
                power::shot();
            }
            strokes.turn(from, feet.anew);
            let reloads = if handles { crate::settings::haptics_shares()[Kind::Handling as usize] } else { 0.0 };
            reload.hears(from, block.len(), reloads, crate::ammo::loading());
            rack.hears(from, if handles { crate::settings::haptics_shares()[Kind::Handling as usize] } else { 0.0 });
            nitrous.turn(from, block.len(), if feet.anew { crate::settings::haptics_nitro() } else { 0.0 });
            fuel.turn(from, block.len(), if feet.anew && !felt { crate::settings::haptics_fuel() } else { 0.0 });
            hub.turn(from, block.len(), if feet.anew { crate::settings::haptics_bicycle() } else { 0.0 });
            starter.hears(from, block.len(), if feet.anew { crate::settings::haptics_start() } else { 0.0 });
            let beside = ride.blows.soon().max(clicks.soon()) * LOUDER;
            small.hears(from, block, beside, feet.anew.then(crate::settings::haptics_small));
            // In a cutscene with haptics, doors are detected by their sound, like all other events (things.rs).
            fittings.hears(from, block, beside, (feet.anew && !felt).then(fittings::shares));
            fists.hears(from, block.len(), if feet.anew { crate::settings::haptics_small()[1] } else { 0.0 });
            animals.turn(block.len(), if feet.anew { crate::settings::haptics_animals() } else { 0.0 });
            weights.hears(feet.anew.then(crate::settings::haptics_gym));
            cardio.turn(if feet.anew { crate::settings::haptics_gym() } else { 0.0 });
            footing.water = if feet.anew { crate::settings::haptics_water() } else { 0.0 };
            footing.turn(block.len(), if feet.anew { crate::settings::haptics_footing() } else { 0.0 });
            fishing.hears(from, block.len(), feet.anew.then(crate::settings::haptics_fishing));
            let flashbang = if feet.anew { crate::settings::haptics_flashbang() } else { 0.0 };
            // The heart of the character: on death, after adrenaline and with low health.
            let heartbeat = if feet.anew { crate::settings::haptics_heart() } else { 0.0 };
            let in_focus = feet.anew && crate::settings::haptics_focus() > 0;
            // After all effects that analyze the title's mix, as this one attenuates it. The overall strength is
            // included: a push above the range of the actuators is capped here instead of being attenuated by the
            // limiter.
            melee.turn(from, block, if feet.anew { crate::settings::haptics_small()[1] * strength } else { 0.0 });
            // These levels include the overall strength: the output gain is compensated.
            let whole = if strength > 0.0 { 1.0 / (LOUDER * strength) } else { 0.0 };
            // Strength of the plants that brush against the player (grass.rs).
            let plants = if feet.anew && !felt { crate::settings::haptics_grass() / LOUDER } else { 0.0 };
            // No snowflake lands during a footstep. The next one follows between two steps or, if snow is only felt
            // while standing, once the player stands (flakes.rs).
            snow.treads = (feet.soon(order::AHEAD + block.len() as i32, steps, crunches) > 0.0).then(crate::rain::between);
            let mut feet = |to: &mut [[f32; 2]]| {
                feet.add(to, steps, crunches);
                grass.add(to, plants);
                feet.soon(order::AHEAD, steps, crunches).max(grass.soon(order::AHEAD) * plants).max(footing.add(to))
            };
            let mut weather = |to: &mut [[f32; 2]]| {
                rain.add(to, how);
                snow.add(to, snows);
                snow.counts()
            };
            let nearby::Nearby { air: close, road: reflectors, .. } = &mut nearby;
            let hub::Hub { pawls, bell, .. } = &mut hub;
            let mut crash = |to: &mut [[f32; 2]]| {
                scenes.add(to);
                ride.blows.add(to).max(scenes.soon(order::AHEAD)).max(canopy.add(to)).max(nitrous.add(to))
            };
            let mut hands = |to: &mut [[f32; 2]]| {
                let first = clicks.add(to).max(strokes.add(to)).max(rack.add(to)).max(reload.add(to)).max(small.add(to)).max(fittings.add(to)).max(animals.add(to)).max(climb.add(to));
                first.max(weights.add(to)).max(cardio.add(to)).max(fishing.add(to)).max(rod.add(to)).max(items.add(to)).max(shop.add(to)).max(bell.add(to)).max(fuel.add(to))
            };
            let mut air = |to: &mut [[f32; 2]]| passing.add(to).max(close.add(to));
            let mut wheels = |to: &mut [[f32; 2]]| ride.goes.add(to).max(starter.add(to, order::AHEAD)).max(reflectors.add(to)).max(pawls.add(to));
            let mut shots = |to: &mut [[f32; 2]]| recoil.add(to, whole).max(stun_gun.add(to));
            // The hits that the player takes belong to the fight as well: in a lane of their own they would weaken a blow that lands at the
            // same time.
            let mut strikes = |to: &mut [[f32; 2]]| melee.add(to, whole).max(fists.add(to)).max(hurt.add(to));
            ours.add(block, RING.got(), [&mut feet, &mut weather, &mut air, &mut wheels, &mut hands, &mut crash, &mut shots, &mut strikes, &mut |to| menus.add(to)]);
            // Not part of the order of priority (order.rs): thunder attenuates nothing and is not attenuated. The rain
            // continues unchanged.
            thunder.add(block);
            // Added after all effects that attenuate it: gunshots and impacts.
            adrenaline.add(block, heartbeat);
            frail.add(block, heartbeat, !adrenaline.beats() && !heart.beats());
            focus.add(block, in_focus && !adrenaline.beats() && !heart.beats() && !frail.beats());
            // A flashbang attenuates all effects that have been added so far.
            dazed.add(block, flashbang);
            heart.add(block, heartbeat);
            // Added after all other effects, as it gives way to them.
            clubs.add(block);
            // In a vehicle the output is amplified while the triggers reduce the power of the actuators (power.rs).
            let gain = LOUDER * strength;
            let loudest = gain * block.iter().flatten().fold(0.0f32, |top, x| top.max(x.abs())) + rumble * motors[0].max(motors[1]);
            power.turn(block.len(), recoil::micros(), loudest, ride.blows.lasts());
            power.before(block);
            shape.fits(soft.fits());
            shape.step(block, motors, Set { gain, rumble: rumble * power.gain() });
            power.after(block);
            measure.block(block);
            tap.push(recoil::micros(), block);
        });
        let made = match made {
            Ok(made) if made > 0 || last.elapsed() < Duration::from_secs(2) => made,
            // The exclusive stream failed: continue in shared mode at once, if the device still exists.
            no if stream.exclusive().is_some() && ends.is_none() => {
                tracing::info!("haptics: the exclusive stream failed ({:#010x})", no.err().unwrap_or(0));
                policy.on_failure(seconds());
                reopens_in = Some(0);
                0
            }
            no => return Err(no.err().unwrap_or(0)),
        };
        if made > 0 {
            last = Instant::now();
        }
        if let Some(why) = ends {
            fade_left = if fade_left == 0 { fade_blocks(&stream) } else { fade_left };
            fade_left -= 1;
            if fade_left == 0 {
                tracing::info!("haptics: they end; {}; {}; {}; {}", stream.info(), feed.stats(), shape.stats(), stream.stats());
                return Ok(why);
            }
            continue;
        }
        if left.turn(made, crate::pad::layer_at(), crate::paused()) {
            ends = Some(End::Left);
        }
        // After the end of a sound the output's level meter falls gradually, over several hundred milliseconds.
        both.silent.store(stream.silent_ms() >= 1000, Relaxed);
        match reopens_in {
            Some(0) => {
                drop(stream);
                stream = open_stream(output, policy).and_then(|stream| runs_up(stream, output, policy))?;
                (reopens_in, needed_since, underruns, last) = (None, None, 0, Instant::now());
                feed.skips();
                tracing::info!("haptics: stream reopened: {}", stream.info());
            }
            Some(n) => reopens_in = Some(n - 1),
            None => match reopen_delay(&stream, policy, both, &mut underruns) {
                Some(delay) => {
                    let (since, silent) = (*needed_since.get_or_insert_with(seconds), stream.silent_ms() >= SILENCE_MS);
                    reopens_in = (silent || seconds() - since >= delay).then(|| fade_blocks(&stream));
                }
                None => needed_since = None,
            },
        }
        if told.elapsed() >= Duration::from_secs(30) {
            told = Instant::now();
            if stream.exclusive().is_some() {
                policy.on_success();
            }
            tracing::info!("haptics: 30 s: {}; {}; {}", feed.stats(), shape.stats(), stream.stats());
            if crate::settings::haptics_order().is_some() {
                tracing::info!("haptics: 30 s: {}", order::told());
            }
            for line in [level::told(), seat::told(), clicks.told(), menus.told(), menus.breakin.told(), menus.map.told(), climb.told(), ride.told(), ride.habit().told(), starter.told(), small.told(), animals.told(), items.told(), nearby.told(), hurt.told(), stun_gun.told(), canopy.told(), fittings.told(), weights.told(), footing.told(), cardio.told(), thunder.told(), recoil.told(), bang.told(), reload.told(), rack.told(), melee.told(), fists.told(), shop.told(), fishing.told(), rod.told(), nitrous.told(), fuel.told(), hub.told(), power.told(), focus.told(), frail.told()].into_iter().flatten() {
                tracing::info!("haptics: 30 s: {line}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes the tests that use the shared state of the mixer hook. Each one begins with the latency before any stream has started.
    static ONE: Mutex<()> = Mutex::new(());
    pub(super) fn one() -> std::sync::MutexGuard<'static, ()> {
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        latency::reset(60.0);
        one
    }

    /// An image that contains only the end of a mixer frame, as in the title.
    struct Image {
        base: usize,
        mixer: Box<[u8; 0x20]>,
        groups: Vec<u8>,
        _sound: Box<[[f32; 256]; 2]>,
    }

    static CALLED: AtomicUsize = AtomicUsize::new(0);
    extern "system" fn ended(mixer: usize) {
        CALLED.store(mixer, Relaxed);
    }

    impl Image {
        fn new(sound: [[f32; 256]; 2]) -> Self {
            use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
            let sound = Box::new(sound);
            let mut groups = vec![0u8; 9 * 0x820];
            let mut mixer = Box::new([0u8; 0x20]);
            let g = 7 * 0x820;
            groups[g + 0x7D0] = 2;
            for (i, of) in sound.iter().enumerate() {
                groups[g + 0x670 + i * 8..][..8].copy_from_slice(&(of.as_ptr() as usize).to_le_bytes());
            }
            mixer[0x14] = 9;
            mixer[0x18..].copy_from_slice(&(groups.as_ptr() as usize).to_le_bytes());
            // SAFETY: newly allocated memory; everything that is written lies within it.
            let base = unsafe {
                let base = VirtualAlloc(std::ptr::null(), 0xB07_0000, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) as usize;
                let put = |at: usize, code: &[u8]| std::ptr::copy_nonoverlapping(code.as_ptr(), (base + at) as *mut u8, code.len());
                // push rsi; sub rsp, 0x20; mov rsi, rcx; xor ecx, ecx; mov rcx, rsi and the call, as in the title; add
                // rsp, 0x20; pop rsi; ret
                put(FRAME_CALL - 3 - 10, &[0x56, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xCE, 0x31, 0xC9]);
                put(FRAME_CALL - 3, &[0x48, 0x89, 0xF1, 0xE8, 0xCA, 0xFB, 0xA6, 0x04, 0x48, 0x83, 0xC4, 0x20, 0x5E, 0xC3]);
                // mov rax, ended; jmp rax
                put(FRAME_END, &[0x48, 0xB8]);
                put(FRAME_END + 2, &(ended as *const () as usize).to_le_bytes());
                put(FRAME_END + 10, &[0xFF, 0xE0]);
                put(PAD_HAPTICS, &[7, 0]);
                base
            };
            Image { base, mixer, groups, _sound: sound }
        }

        /// Runs one frame of the mixer. Returns the argument of its last call.
        fn frame(&self) -> usize {
            CALLED.store(0, Relaxed);
            // SAFETY: the code written above.
            unsafe { std::mem::transmute::<usize, FrameFn>(self.base + FRAME_CALL - 13)(self.mixer.as_ptr() as usize) };
            CALLED.load(Relaxed)
        }
    }

    impl Drop for Image {
        fn drop(&mut self) {
            use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};
            // SAFETY: allocated by `new`, and no longer referenced.
            unsafe { VirtualFree(self.base as *mut c_void, 0, MEM_RELEASE) };
        }
    }

    #[test]
    fn each_frame_is_taken_and_the_title_goes_on() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut sound = [[0.0; FRAME]; 2];
        (sound[0][3], sound[1][255]) = (-1.5, 0.25);
        let image = Image::new(sound);
        let (mixer, was) = (image.mixer.as_ptr() as usize, RING.got());
        let taken = |frames: u64| was + frames * FRAME as u64;
        assert_eq!((image.frame(), RING.got()), (mixer, was));
        // SAFETY: the image above.
        assert_eq!(unsafe { hook(image.base) }, Ok(true));
        assert_eq!((image.frame(), RING.got()), (mixer, was), "nobody listens yet");
        LISTENS.store(true, Relaxed);
        for n in 1..=3 {
            assert_eq!((image.frame(), RING.got()), (mixer, taken(n)));
        }
        // The mod is unloaded: the title's original call is restored.
        // SAFETY: reverts only changes made by this module.
        assert!(unsafe { crate::loader::undo() });
        assert_eq!((image.frame(), RING.got()), (mixer, taken(3)));
        assert_eq!(crate::loader::peek::<[u8; 5]>(image.base + FRAME_CALL), Some([0xE8, 0xCA, 0xFB, 0xA6, 0x04]));
        // The call has already been redirected by another mod: the hook passes it on to that mod's function.
        const THEIRS: usize = 0x1000;
        // SAFETY: the image above; the other mod's function is a copy of the jump at `FRAME_END`.
        unsafe {
            ((image.base + THEIRS) as *mut [u8; 12]).write(((image.base + FRAME_END) as *const [u8; 12]).read());
            ((image.base + FRAME_CALL + 1) as *mut i32).write_unaligned(THEIRS as i32 - (FRAME_CALL as i32 + 5));
            assert_eq!(hook(image.base), Ok(false));
            assert_eq!((image.frame(), RING.got()), (mixer, taken(4)));
            assert!(crate::loader::undo());
            assert_eq!(crate::title::call(image.base + FRAME_CALL).unwrap().1, image.base + THEIRS);
        }
        // Resets the shared state.
        LISTENS.store(false, Relaxed);
        BASE.store(0, Relaxed);
        // Other code before the call: hooking fails, and nothing is changed.
        // SAFETY: as above.
        unsafe { ((image.base + FRAME_CALL - 1) as *mut u8).write(0x90) };
        assert!(unsafe { hook(image.base) }.is_err());
        assert_eq!(BASE.load(Relaxed), 0);
    }

    #[test]
    fn only_its_own_group_with_two_channels_is_taken() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut image = Image::new([[0.5; FRAME], [-0.25; FRAME]]);
        BASE.store(image.base, Relaxed);
        let mixer = image.mixer.as_ptr() as usize;
        // SAFETY: the image above.
        let now = || unsafe { channels(mixer) }.map(|[l, r]| (l[0], r[255]));
        assert_eq!(now(), Some((0.5, -0.25)));
        // The group does not exist yet, the index belongs to another group, or the group does not have two channels.
        let number = (image.base + PAD_HAPTICS) as *mut u16;
        unsafe { number.write(0xFFFF) };
        assert_eq!(now(), None);
        unsafe { number.write(6) };
        assert_eq!(now(), None, "another group: no channels");
        unsafe { number.write(7) };
        let count = 7 * 0x820 + 0x7D0;
        image.groups[count] = 1;
        assert_eq!(now(), None);
        image.groups[count] = 2;
        assert_eq!(now(), Some((0.5, -0.25)));
        BASE.store(0, Relaxed);
    }

    #[test]
    fn a_launcher_that_releases_the_controller_is_distinguished_from_a_pause() {
        const BLOCK: usize = 480;
        let mut l = LetGo::new(1000);
        assert!((0..1000).all(|_| !l.turn(BLOCK, 1000, true)), "its reads are never detected: no conclusion");
        assert!((1..=1000).all(|n| !l.turn(BLOCK, 1000 + n * 10, true)), "a pause: it reads on");
        assert!((0..1000).all(|_| !l.turn(BLOCK, 11_000, false)), "it reads no more, but the game goes on");
        assert!(l.turn(BLOCK, 11_000, true), "and now the game does not run either");
        // The whole process stalls for a minute and then continues: the next read starts the count again.
        assert!(!l.turn(BLOCK, 71_000, true));
        assert_eq!((2..100).find(|_| l.turn(BLOCK, 71_000, true)), Some(UNREAD / BLOCK), "a quarter of a second after the last read");
        assert!(!l.turn(BLOCK, 71_500, true), "it is back");
    }

    #[test]
    fn the_menu_is_told_how_it_goes() {
        let texts = [Is::Off, Is::Looks, Is::Plays, Is::NoOutput, Is::TwoChannels, Is::Muted, Is::NotHere].map(|what| {
            now_is(what);
            assert_eq!(plays(), what == Is::Plays);
            note()
        });
        now_is(Is::Plays);
        INSTEAD.store(true, Relaxed);
        let instead = note();
        INSTEAD.store(false, Relaxed);
        let late = Occupancy::NOTES.map(|(reason, _)| {
            SHARED_BY.store(reason.to_u32(), Relaxed);
            note()
        });
        SHARED_BY.store(0, Relaxed);
        now_is(Is::Off);
        assert_eq!((texts[0], texts[1], texts[2]), (None, None, Some("Playing.")));
        assert!(instead.is_some_and(|text| text.starts_with("Playing") && text.contains("launcher")), "{instead:?}");
        assert!(late.iter().all(|text| text.is_some_and(|text| text.starts_with("Playing, but a little late"))), "{late:?}");
        assert!(texts.into_iter().chain([instead]).chain(late).flatten().all(crate::lang::has), "each has its place among the texts");
    }
}
