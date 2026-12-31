//! The haptics in the title's start menu. ViceHook runs scripts only once the world of the story is loaded, long after it
//! has loaded this module. Until then the launcher would play the title's ordinary rumble. A thread therefore starts the
//! part of the mod that the haptics need, keeps them running, and leaves everything to the script from its first frame on.
//!
//! The start of the game must not depend on this: whatever does not fit is left to the script, which then starts all parts
//! itself. The haptics store the volumes that they change in Windows in a file, which is deleted at a normal end. If it is
//! still there, the last run ended unexpectedly, and the thread leaves the start menu as it is this time.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClientRect, GetWindowThreadProcessId, IsWindowVisible};

use crate::vh::Api;

/// Interval between two checks before the start, and between two calls of [`crate::haptics::poll`].
const CHECKS: Duration = Duration::from_millis(100);
const FRAMES: Duration = Duration::from_millis(33);
/// Minimum time since the module was loaded: the launcher, the loader and other mods change the title during the first
/// seconds. Minimum time for which the game's window has been visible, as the launcher opens the controller together with
/// it. The time after which the window is no longer required, and after which the thread gives up.
const LOADED: Duration = Duration::from_secs(4);
const SHOWN: Duration = Duration::from_secs(2);
const NO_WINDOW: Duration = Duration::from_secs(20);
const LATEST: Duration = Duration::from_secs(1800);
/// Minimum size of the game's window (pixels). A launcher's splash screen is smaller.
const LARGE: [i32; 2] = [800, 450];

static LEAVES: AtomicBool = AtomicBool::new(false);
static THREAD: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

/// What the start depends on, at one check.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sees {
    /// The script has run, or the mod is being unloaded.
    over: bool,
    /// Time since the module was loaded.
    since: Duration,
    /// The title is mapped, and it is the build that the mod is made for.
    title: bool,
    /// The game's window is visible.
    window: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Do {
    Wait,
    Begin,
    /// Everything is left to the script.
    Leave,
}

/// The decision when to begin. `shown`: since when the window has been visible, relative to the loading of the module.
#[derive(Default)]
struct Waits {
    shown: Option<Duration>,
}

impl Waits {
    fn step(&mut self, sees: Sees) -> Do {
        if sees.over || sees.since >= LATEST {
            return Do::Leave;
        }
        self.shown = if sees.window { Some(self.shown.unwrap_or(sees.since)) } else { None };
        let shown = self.shown.is_some_and(|from| sees.since - from >= SHOWN) || sees.since >= NO_WINDOW;
        if sees.title && sees.since >= LOADED && shown { Do::Begin } else { Do::Wait }
    }
}

/// Whether this process has a visible window of the size of a game.
fn window() -> bool {
    unsafe extern "system" fn look(window: HWND, found: LPARAM) -> i32 {
        let (mut pid, mut size) = (0, RECT { left: 0, top: 0, right: 0, bottom: 0 });
        // SAFETY: a window that is being enumerated, and local variables of the caller.
        unsafe {
            let ours = GetWindowThreadProcessId(window, &mut pid) != 0 && pid == GetCurrentProcessId() && IsWindowVisible(window) != 0;
            if ours && GetClientRect(window, &mut size) != 0 && size.right >= LARGE[0] && size.bottom >= LARGE[1] {
                *(found as *mut bool) = true;
                return 0;
            }
        }
        1
    }
    let mut found = false;
    // SAFETY: `look` has the required signature, and `found` outlives the call.
    unsafe { EnumWindows(Some(look), &raw mut found as LPARAM) };
    found
}

/// Starts the thread; called once, when the mod has registered its script. The caller may hold the loader lock: the
/// thread then starts to run as soon as it is released.
pub(crate) fn start(api: &'static Api) {
    let thread = std::thread::Builder::new().name("start menu".into()).spawn(move || run(api));
    *THREAD.lock().unwrap_or_else(|e| e.into_inner()) = thread.ok();
}

/// Ends the thread, as the mod is being unloaded.
pub(crate) fn leave() {
    LEAVES.store(true, Release);
}

/// Waits until the thread has ended, after [`leave`].
pub(crate) fn join() {
    let thread = THREAD.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(thread) = thread {
        let _ = thread.join();
    }
}

fn over() -> bool {
    LEAVES.load(Acquire) || crate::scripted()
}

fn run(api: &Api) {
    let (loaded, mut waits) = (Instant::now(), Waits::default());
    loop {
        std::thread::sleep(CHECKS);
        // ViceHook itself may still be starting before that.
        let title = loaded.elapsed() >= LOADED && crate::vh::title(api).is_some();
        match waits.step(Sees { over: over(), since: loaded.elapsed(), title, window: title && window() }) {
            Do::Wait => {}
            Do::Begin => break,
            Do::Leave => return,
        }
    }
    if !crate::begin_early(api) {
        return;
    }
    tracing::info!("start menu: the haptics began {:.1} s after the mod was loaded", loaded.elapsed().as_secs_f32());
    // The lock is held during each call: the script's first frame waits for it, so the two never overlap.
    while crate::unless_scripted(|| !LEAVES.load(Acquire) && { crate::haptics::poll(); true }) == Some(true) {
        std::thread::sleep(FRAMES);
    }
    tracing::info!("start menu: over after {:.0} s", loaded.elapsed().as_secs_f32());
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEES: Sees = Sees { over: false, since: Duration::ZERO, title: true, window: true };

    /// The first decision other than waiting, and its time (s), with a check every 100 ms.
    fn decides(sees: impl Fn(f32) -> Sees) -> (f32, Do) {
        let mut waits = Waits::default();
        (1..30_000).map(|n| n as f32 / 10.0).map(|t| (t, waits.step(Sees { since: Duration::from_secs_f32(t), ..sees(t) }))).find(|(_, does)| *does != Do::Wait).unwrap()
    }

    #[test]
    fn it_begins_once_the_title_shows_its_window() {
        let near = |(t, does): (f32, Do), at: f32| does == Do::Begin && (t - at).abs() < 0.15;
        // The title and its window are there from the beginning; the window appears after 6 s; the title is mapped after 9 s.
        assert!(near(decides(|_| SEES), 4.0));
        assert!(near(decides(|t| Sees { window: t >= 6.0, ..SEES }), 8.0));
        assert!(near(decides(|t| Sees { title: t >= 9.0, window: t >= 9.0, ..SEES }), 11.0));
        // A window that closes again does not count; without any window it begins later.
        assert!(near(decides(|t| Sees { window: (3.0..4.5).contains(&t) || t >= 7.0, ..SEES }), 9.0));
        assert!(near(decides(|_| Sees { window: false, ..SEES }), 20.0));
    }

    #[test]
    fn otherwise_everything_is_left_to_the_script() {
        assert_eq!(decides(|t| Sees { over: t >= 3.0, ..SEES }).1, Do::Leave);
        assert_eq!(decides(|t| Sees { over: t >= 15.0, window: false, ..SEES }), (15.0, Do::Leave));
        // Another build of the title: it waits, but not for ever.
        assert_eq!(decides(|_| Sees { title: false, ..SEES }), (1800.0, Do::Leave));
    }
}
