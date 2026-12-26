//! The title's haptic sounds on the pad. It mixes what the PS5 plays there in every build, into
//! a mix group of its own (`PadHaptics`), and on an Xbox that group just has no output. It is
//! taken from there each time the mixer has done a frame, and played on the pad's two
//! actuators: a DualSense on a USB cable is a sound output, and its channels 3 and 4 are those.
//!
//! The pad plays nothing there while a report asks it for its ordinary rumble. So as long as
//! this plays, out.rs takes that out of the reports, and the rumble is made here, in the same
//! stream. A launcher that plays the haptics itself is left to it.
//!
//! Many have muted the pad in Windows, for the sake of its speaker, and with it the actuators.
//! While this plays those are opened, and the speaker stays as quiet as it was.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering::*};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READ, VirtualProtect};

use crate::cost::{Site, Timed};
use kept::Kept;
pub(crate) use kinds::KINDS;
pub(crate) use order::GROUPS;
use order::Made;
use rain::Rain;
pub(crate) use rain::{How, On};
use shape::{Feed, Ring, Set, Shape};
use snow::Snow;
use soft::Soft;
use sound::{Hurry, Missing, ONE_FOR_ALL, Output, Sounds, Stream};

mod crunch;
pub(crate) mod feet;
mod kept;
mod kinds;
mod order;
mod rain;
mod shape;
mod snow;
mod soft;
mod sound;

/// The last call in the title's mixer frame that comes after all its groups are done; they
/// are cleared at the start of the next one. Its argument is the mixer. Build 1.0.2.1.
const FRAME_CALL: usize = 0x6D_9131;
/// What it calls.
const FRAME_END: usize = 0x514_8D00;
/// The instruction before it: the mixer into the first argument.
const BEFORE: [u8; 3] = [0x48, 0x89, 0xF1];
/// The group's number (as in fishing.rs).
const PAD_HAPTICS: usize = 0xAA3_6944;
/// Samples a channel has in a frame, 48 kHz.
const FRAME: usize = 256;

/// How much louder than in the title's mix it is at 100%: +20 dB.
const LOUDER: f32 = 10.0;
/// Below this the title's haptics are nothing to feel, and the launcher's sound nothing at all.
const FAINT: f32 = 0.02;
const NOTHING: f32 = 0.002;

type FrameFn = unsafe extern "system" fn(usize);
static FRAME_WAS: AtomicUsize = AtomicUsize::new(0);
/// The title's image, once the mixer is hooked.
static BASE: AtomicUsize = AtomicUsize::new(0);

/// From the title's mixer to our thread.
static RING: Ring = Ring::new();
/// The loudest sample since it was last asked for (`f32` bits; those above 0 order alike).
static LOUDEST: AtomicU32 = AtomicU32::new(0);
/// Whether our thread wants the frames.
static LISTENS: AtomicBool = AtomicBool::new(false);
/// What the launcher asks of the heavy left motor and the light right one, 0 to 1 (`f32` bits).
static MOTORS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

/// What it is at, for the menu, the log and out.rs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum Is {
    Off,
    /// Looking for the pad's sound output.
    Looks,
    Plays,
    NoOutput,
    TwoChannels,
    /// The launcher plays them itself.
    Launcher,
    /// The pad is muted in Windows, and not to be opened.
    Muted,
    /// The mixer is not where it should be.
    NotHere,
}
static IS: AtomicU8 = AtomicU8::new(Is::Off as u8);
/// The actuators' volume in Windows is low, or the pad is muted there.
static LOW: AtomicBool = AtomicBool::new(false);
/// The pad has one volume for its speaker and its actuators, and it is open: out.rs shuts the speaker.
static SHUTS: AtomicBool = AtomicBool::new(false);

fn is(what: Is) -> bool {
    IS.load(Acquire) == what as u8
}

fn now_is(what: Is) {
    IS.store(what as u8, Release);
}

/// Whether the haptics play now: the pad is not to be asked for a rumble then.
pub(crate) fn plays() -> bool {
    is(Is::Plays)
}

/// Whether the pad's own speaker is to be shut by a report.
pub(crate) fn shuts() -> bool {
    SHUTS.load(Acquire)
}

/// What the launcher's report asks of the motors.
pub(crate) fn motors(asked: [f32; 2]) {
    for (to, m) in MOTORS.iter().zip(asked) {
        to.store(m.to_bits(), Relaxed);
    }
}

/// Tests: what was last asked of them.
#[cfg(test)]
pub(crate) fn asked() -> [f32; 2] {
    [0, 1].map(|i| f32::from_bits(MOTORS[i].load(Relaxed)))
}

/// How it goes, for the menu.
pub(crate) fn note() -> Option<&'static str> {
    if is(Is::Plays) {
        Some(if LOW.load(Relaxed) { "The controller's volume in Windows is low: turn it up for stronger haptics." } else { "Playing." })
    } else if is(Is::NoOutput) {
        Some("No sound output of the controller found. It needs the USB cable.")
    } else if is(Is::TwoChannels) {
        Some("The controller has two channels in Windows: set it to four (quadraphonic).")
    } else if is(Is::Launcher) {
        Some("Your launcher plays the haptics itself: this mod stays silent.")
    } else if is(Is::Muted) {
        Some("The controller is muted in Windows: turn its volume up for the haptics.")
    } else {
        None
    }
}

/// `PadHaptics`' two channels in the title's `mixer`.
///
/// # Safety
/// On the mixer's own thread, with its mixer, at the end of its frame.
unsafe fn channels<'a>(mixer: usize) -> Option<[&'a [f32; FRAME]; 2]> {
    // SAFETY: the title has just used them itself.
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

/// The title's mixer has done a frame.
unsafe extern "system" fn frame(mixer: usize) {
    let _inside = crate::unload::Inside::enter();
    if LISTENS.load(Relaxed) && !crate::unload::gone() {
        let _timed = Timed::start(Site::Mixer);
        // SAFETY: this is that thread, and its mixer.
        if let Some([left, right]) = unsafe { channels(mixer) } {
            RING.push(left, right);
            let loud = left.iter().chain(right).fold(0.0f32, |l, s| l.max(s.abs()));
            LOUDEST.fetch_max(loud.to_bits(), Relaxed);
        }
        order::frame();
    }
    // SAFETY: what the call led to.
    unsafe { std::mem::transmute::<usize, FrameFn>(FRAME_WAS.load(Acquire))(mixer) }
}

/// Puts [`frame`] in the place of that call. Whether it was still the title's own.
///
/// # Safety
/// `base` is the mapped title of build 1.0.2.1, and this module stays while it leads here (unload.rs).
unsafe fn hook(base: usize) -> Result<bool, String> {
    let at = base + FRAME_CALL;
    if crate::loader::peek::<[u8; 3]>(at - 3) != Some(BEFORE) {
        return Err("other code before it".into());
    }
    let (old, goes) = crate::title::call(at).ok_or("other code there")?;
    let page = crate::title::page_near(at).ok_or("no memory near the title")?;
    // SAFETY: a fresh page of our own; the call's five bytes lie in one aligned eight.
    unsafe {
        // jmp [rip+0]; the address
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

/// The option is on; the thread runs; the mod leaves.
static WANTED: AtomicBool = AtomicBool::new(false);
static RUNS: AtomicBool = AtomicBool::new(false);
static LEAVES: AtomicBool = AtomicBool::new(false);
static THREAD: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

fn wanted() -> bool {
    WANTED.load(Relaxed) && !LEAVES.load(Acquire)
}

/// From the script, each frame: as the option is on, the mixer is hooked (once, and then for as
/// long as the mod stays) and the thread runs. Nothing of it with the option off.
pub(crate) fn poll() {
    let on = crate::settings::haptics();
    WANTED.store(on, Relaxed);
    if LEAVES.load(Relaxed) {
        return;
    }
    if !on {
        // Once: a game before this one may have ended with the pad's volume still open.
        static LOOKED: AtomicBool = AtomicBool::new(false);
        if !LOOKED.swap(true, Relaxed) && !Kept::read().is_empty() {
            start();
        }
        return;
    }
    if is(Is::NotHere) {
        return;
    }
    kinds::set(crate::settings::haptics_kinds());
    order::set(crate::settings::haptics_order(), crate::settings::haptics_feel());
    if BASE.load(Relaxed) == 0 {
        // SAFETY: the build was checked (lib.rs), and the script runs only while the mod does.
        match unsafe { hook(crate::title::base()) } {
            Ok(own) => tracing::info!("haptics: taken from the mixer{}", if own { "" } else { ", beside another mod there" }),
            Err(e) => {
                tracing::warn!("haptics: not here, {e}");
                return now_is(Is::NotHere);
            }
        }
        // SAFETY: as above.
        match unsafe { kinds::hook(crate::title::base()) } {
            Ok(own) => tracing::info!("haptics: each kind by its own strength{}", if own { "" } else { ", beside another mod there" }),
            Err(e) => tracing::warn!("haptics: all kinds have the same strength, {e}"),
        }
    }
    start();
}

/// The thread, if there is none.
fn start() {
    if !RUNS.swap(true, AcqRel) {
        *THREAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::thread::spawn(run));
    }
}

/// The mod leaves a running game.
pub(crate) fn leave() {
    LEAVES.store(true, Release);
}

/// The program ends, its threads still there: a moment for the haptics to fade out and to put back
/// what they changed in Windows.
pub(crate) fn end() {
    leave();
    let until = Instant::now() + Duration::from_millis(150);
    while RUNS.load(Acquire) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Waits for the thread to end, after `leave`.
pub(crate) fn join() {
    let thread = THREAD.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(thread) = thread {
        let _ = thread.join();
    }
}

/// The thread's end, however it comes.
struct Ends;
impl Drop for Ends {
    fn drop(&mut self) {
        LISTENS.store(false, Relaxed);
        SHUTS.store(false, Release);
        now_is(Is::Off);
        RUNS.store(false, Release);
    }
}

/// Nothing for `ms`, or until the option is off.
fn rest(ms: u64) {
    let until = Instant::now() + Duration::from_millis(ms);
    while wanted() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The title's loudest since the last call.
fn loudest() -> f32 {
    f32::from_bits(LOUDEST.swap(0, Relaxed))
}

/// The sound output of the pad in use: over Bluetooth it has none, whatever else is plugged in.
fn find(sounds: &Sounds) -> Result<Output, Missing> {
    match crate::out::pad() {
        (_, true) => Err(Missing::NoOutput),
        (pid, false) => sounds.find(pid),
    }
}

fn run() {
    let _ends = Ends;
    let Some(mut sounds) = Sounds::new() else {
        tracing::warn!("haptics: no way to Windows' sound");
        // Not again at once.
        return rest(u64::from(u32::MAX));
    };
    let mut kept = Kept::read();
    if wanted() {
        now_is(Is::Looks);
        LISTENS.store(true, Relaxed);
    }
    // The last thing said of an output that is not there, of one that went, and of the pad's volume.
    let (mut said, mut went, mut told) = (None, None, String::new());
    let mut muted = false;
    while wanted() {
        let output = match find(&sounds) {
            Ok(output) => output,
            Err(why) => {
                now_is(if matches!(why, Missing::Channels(_)) { Is::TwoChannels } else { Is::NoOutput });
                if said != Some(why) {
                    said = Some(why);
                    tracing::info!("haptics: no sound output of the pad to play on ({why:?}); looked for again every 3 s");
                }
                rest(3000);
                // Windows' sound may have begun anew.
                if matches!(why, Missing::Failed(_))
                    && let Some(new) = Sounds::new()
                {
                    sounds = new;
                }
                continue;
            }
        };
        said = None;
        let line = open_up(&output, &mut kept);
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
            output.open().and_then(|stream| {
                (went, muted) = (None, false);
                play(&output, stream)
            })
        };
        match end {
            Ok(why) => {
                put_back(&output, &mut kept);
                // Not before: until then the speaker would be heard.
                SHUTS.store(false, Release);
                match why {
                    End::Off => {}
                    End::Launcher => {
                        tracing::info!("haptics: the launcher plays them itself, so this mod is silent");
                        now_is(Is::Launcher);
                        until_the_launcher_ends(&output);
                    }
                    End::Muted => {
                        if !muted {
                            tracing::info!("haptics: the pad is muted in Windows, so they wait and the pad rumbles by itself");
                        }
                        now_is(Is::Muted);
                        // Muted while the haptics were playing: a manual mute, which is kept until it is removed manually.
                        let his = began.elapsed() >= Duration::from_secs(4);
                        while wanted() && his && output.felt() == Some(0.0) {
                            rest(1000);
                        }
                        // Else it could not be opened just now, or Windows was late to tell: once more.
                        muted = !his;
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
                rest(1000);
            }
        }
    }
    // Still open where the output had just gone or changed, or from a game before this one.
    if !kept.is_empty()
        && let Ok(output) = find(&sounds)
    {
        put_back(&output, &mut kept);
    }
}

/// Restores the pad's previous volume in Windows, unless it has been changed manually since.
fn put_back(output: &Output, kept: &mut Kept) {
    let id = output.id().unwrap_or_default();
    if let Some(opened) = kept.get(&id) {
        output.put_back(opened);
        kept.take(&id);
    }
}

/// Opens the actuators in Windows and leaves the speaker as quiet as it was; how it was is kept.
/// Where they are open already, from before the pad was unplugged, that stays as it was kept then.
/// What came of it, for the log (nothing: it was open).
fn open_up(output: &Output, kept: &mut Kept) -> String {
    let now = output.open_up(false).or_else(|e| {
        // One volume for all channels. If nothing is audible there, the pad itself switches the speaker off, and
        // then all channels may be opened. Otherwise the setting is kept: headphones in the pad are opened with it.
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
            // Also where it was open already, since a game that ended or before the pad was unplugged.
            let shuts = kept::louder(kept.get(&id).unwrap_or(&now));
            SHUTS.store(shuts, Release);
            kept.get(&id).map_or(String::new(), |opened| {
                let how = if shuts { "shut by the pad itself" } else { "as quiet as it was" };
                format!("the actuators opened in Windows, the speaker {how}: {:?}, now {:?}", opened.was, now.left)
            })
        }
        Err(e) => {
            SHUTS.store(false, Release);
            format!("the pad's volume in Windows stays as it is ({e:#010x})")
        }
    }
}

/// Why it does not play on.
#[derive(Clone, Copy)]
enum End {
    Off,
    /// The launcher plays itself.
    Launcher,
    /// The pad is muted in Windows: nothing of it would be felt, and no rumble of the pad's own either.
    Muted,
}

/// Plays until there is a reason not to, or the output is gone (an error).
fn play(output: &Output, mut stream: Stream) -> Result<End, i32> {
    let _hurry = Hurry::new();
    tracing::info!("haptics: playing on {}; {}", output.about(), stream.info());
    let (mut feed, mut soft, mut shape) = (Feed::new(), Soft::new(crate::settings::haptics_feel()), Shape::new());
    let (mut feet, mut ours) = (feet::Feet::new(), Made::new());
    let mut rain = Rain::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let mut snow = Snow::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |t| t.as_nanos() as u64));
    let now = Instant::now();
    let (mut told, mut looked, mut second, mut last) = (now, now, now, now);
    // The launcher has a sound of its own there; how often it was heard, and when last.
    let (mut beside, mut theirs, mut heard) = (false, 0, now);
    // Why it is to end, and the blocks left to fade out in.
    let (mut ends, mut fades) = (None, 4);
    // The volume may be told late: once more after a second.
    let mut first = true;
    LOW.store(output.felt().is_some_and(|v| v < 0.5), Relaxed);
    now_is(Is::Plays);
    loop {
        if ends.is_none() && !wanted() {
            ends = Some(End::Off);
        }
        // Down to nothing over the first block; what is still in the limiter comes with the others.
        let strength = if ends.is_some() { 0.0 } else { crate::settings::haptics_strength() };
        let rumble = strength * crate::settings::haptics_rumble();
        let motors = [0, 1].map(|i| if ends.is_some() { 0.0 } else { f32::from_bits(MOTORS[i].load(Relaxed)) });
        let made = stream.turn(|block| {
            let _timed = Timed::start(Site::Haptics);
            feed.take(&RING, block);
            soft.step(block, crate::settings::haptics_feel());
            // Made low and round already.
            let (steps, how, snows) = (crate::settings::haptics_footsteps() / LOUDER, crate::rain::how(), crate::rain::snow());
            let (lies, crunches) = (crate::rain::lies(), crate::settings::haptics_crunch() / LOUDER);
            (feet.gaits, feet.in_snow) = (crate::settings::haptics_gaits(), crate::settings::haptics_in_snow());
            let feet = |to: &mut [[f32; 2]]| {
                feet.add(to, steps, lies, crunches);
                feet.soon(order::AHEAD) * steps
            };
            let weather = |to: &mut [[f32; 2]]| {
                rain.add(to, how);
                snow.add(to, snows);
            };
            ours.add(block, RING.got(), feet, weather);
            shape.whole(soft.whole());
            shape.step(block, motors, Set { gain: LOUDER * strength, rumble });
        });
        let made = match made {
            Ok(n) => n,
            // The rumble goes back to the pad at once.
            Err(e) => {
                now_is(Is::Looks);
                return Err(e);
            }
        };
        if made > 0 {
            last = Instant::now();
        } else if last.elapsed() >= Duration::from_secs(2) {
            now_is(Is::Looks);
            return Err(0);
        }
        if let Some(why) = ends {
            fades -= 1;
            if fades == 0 {
                now_is(Is::Looks);
                tracing::info!("haptics: they end; {}; {}; {}", stream.info(), feed.stats(), shape.stats());
                return Ok(why);
            }
            continue;
        }
        // Single hits are missed by most looks: many of them, where there is something to hear.
        if looked.elapsed() >= Duration::from_millis(if beside { 100 } else { 1000 }) {
            looked = Instant::now();
            // Where Windows plays everything there, any sound of the game's may be on it.
            let others = (!output.is_default()).then(|| output.others());
            beside = others.is_some_and(|o| o.active > 0);
            if others.is_some_and(|o| o.peak > NOTHING) {
                (theirs, heard) = (theirs + 1, looked);
            } else if heard.elapsed() > Duration::from_secs(5) {
                theirs = 0;
            }
            if theirs >= 2 {
                ends = Some(End::Launcher);
            }
        }
        if second.elapsed() >= Duration::from_secs(1) {
            second = Instant::now();
            let felt = output.felt();
            LOW.store(felt.is_some_and(|v| v < 0.5), Relaxed);
            if felt == Some(0.0) {
                ends = Some(End::Muted);
            }
            if std::mem::take(&mut first) {
                tracing::info!("haptics: a second later: {}", output.about());
            }
        }
        if told.elapsed() >= Duration::from_secs(30) {
            told = Instant::now();
            tracing::info!("haptics: 30 s: {}; {}", feed.stats(), shape.stats());
            if crate::settings::haptics_order().is_some() {
                tracing::info!("haptics: 30 s: {}", order::told());
            }
        }
    }
}

/// Waits until the launcher's sound there has ended, or is silent although the title's haptics are not (most
/// checks miss a single hit, so many are made), which means that haptics are turned off in the launcher.
fn until_the_launcher_ends(output: &Output) {
    let (mut ended, mut alone) = (0, 0);
    while wanted() && ended < 5 && alone < 100 {
        rest(200);
        let (loud, theirs) = (loudest(), output.others());
        ended = if theirs.active == 0 { ended + 1 } else { 0 };
        if theirs.peak > NOTHING {
            alone = 0;
        } else if loud > FAINT {
            alone += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests that take what the mixer gave, one at a time.
    static ONE: Mutex<()> = Mutex::new(());
    pub(super) fn one() -> std::sync::MutexGuard<'static, ()> {
        ONE.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The end of a mixer's frame as the title has it, in an image of nothing else.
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
            // SAFETY: memory of our own; what is written lies in it.
            let base = unsafe {
                let base = VirtualAlloc(std::ptr::null(), 0xB07_0000, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) as usize;
                let put = |at: usize, code: &[u8]| std::ptr::copy_nonoverlapping(code.as_ptr(), (base + at) as *mut u8, code.len());
                // push rsi; sub rsp, 0x20; mov rsi, rcx; xor ecx, ecx; the title's own; add rsp, 0x20; pop rsi; ret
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

        /// One frame of the mixer; what its last call was given.
        fn frame(&self) -> usize {
            CALLED.store(0, Relaxed);
            // SAFETY: the code above.
            unsafe { std::mem::transmute::<usize, FrameFn>(self.base + FRAME_CALL - 13)(self.mixer.as_ptr() as usize) };
            CALLED.load(Relaxed)
        }
    }

    impl Drop for Image {
        fn drop(&mut self) {
            use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};
            // SAFETY: ours, and nothing leads to it any more.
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
        loudest();
        for n in 1..=3 {
            assert_eq!((image.frame(), RING.got()), (mixer, taken(n)));
        }
        assert_eq!((loudest(), loudest()), (1.5, 0.0));
        // The mod leaves: the title's own again.
        // SAFETY: only what this module changed.
        assert!(unsafe { crate::loader::undo() });
        assert_eq!((image.frame(), RING.got()), (mixer, taken(3)));
        assert_eq!(crate::loader::peek::<[u8; 5]>(image.base + FRAME_CALL), Some([0xE8, 0xCA, 0xFB, 0xA6, 0x04]));
        // Another mod's call there already: ours goes on to it.
        const THEIRS: usize = 0x1000;
        // SAFETY: the image above; theirs is a jump to where the title's own leads.
        unsafe {
            ((image.base + THEIRS) as *mut [u8; 12]).write(((image.base + FRAME_END) as *const [u8; 12]).read());
            ((image.base + FRAME_CALL + 1) as *mut i32).write_unaligned(THEIRS as i32 - (FRAME_CALL as i32 + 5));
            assert_eq!(hook(image.base), Ok(false));
            assert_eq!((image.frame(), RING.got()), (mixer, taken(4)));
            assert!(crate::loader::undo());
            assert_eq!(crate::title::call(image.base + FRAME_CALL).unwrap().1, image.base + THEIRS);
        }
        // Not two channels, or no such group: nothing is taken.
        LISTENS.store(false, Relaxed);
        BASE.store(0, Relaxed);
        // Other code: nothing is changed.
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
        // The title has not made the group yet, or it has other channels.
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
    fn the_menu_is_told_how_it_goes() {
        let texts = [Is::Off, Is::Looks, Is::Plays, Is::NoOutput, Is::TwoChannels, Is::Launcher, Is::Muted, Is::NotHere].map(|what| {
            now_is(what);
            assert_eq!(plays(), what == Is::Plays);
            note()
        });
        now_is(Is::Off);
        assert_eq!((texts[0], texts[1], texts[2]), (None, None, Some("Playing.")));
        assert!(texts.into_iter().flatten().all(crate::lang::has), "each has its place among the texts");
    }
}
