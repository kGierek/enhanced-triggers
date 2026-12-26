//! Leaving a running game for a newer copy. ViceHook's reload (Insert, or HotReload when
//! an .asi changes) calls `on_unload` first, since ViceHook 0.10.0. What the mod changed
//! in the title and the layer is put back, so that the new copy starts as on a fresh
//! start, and once no thread runs here any more the module goes. Where something cannot
//! be put back (another mod hooked the same place after this one) this copy stays loaded
//! for good and lets everything pass.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::*};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    FreeLibraryAndExitThread, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW,
};
use windows_sys::Win32::System::Threading::CreateThread;

/// The mod has left: every hook passes straight on.
static GONE: AtomicBool = AtomicBool::new(false);
/// Threads in the hooks now, and how often one was entered.
static INSIDE: AtomicUsize = AtomicUsize::new(0);
static ENTERED: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn gone() -> bool {
    GONE.load(Acquire)
}

/// Held while a hook runs: the module does not go while one does.
pub(crate) struct Inside(());

impl Inside {
    #[inline]
    pub(crate) fn enter() -> Self {
        INSIDE.fetch_add(1, AcqRel);
        ENTERED.fetch_add(1, AcqRel);
        Self(())
    }
}

impl Drop for Inside {
    #[inline]
    fn drop(&mut self) {
        INSIDE.fetch_sub(1, AcqRel);
    }
}

/// The reference `hold` took, which `janitor` gives back.
static HELD: AtomicUsize = AtomicUsize::new(0);

/// Keeps this module loaded whoever frees it, until `janitor` lets it go.
pub(crate) fn hold() {
    let mut module = std::ptr::null_mut();
    // SAFETY: an address in this module.
    if unsafe { GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, hold as *const () as *const u16, &mut module) } != 0 {
        HELD.store(module as usize, Release);
    }
}

/// Keeps this module loaded for good.
fn pin() {
    let mut module = std::ptr::null_mut();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN;
    // SAFETY: an address in this module.
    unsafe { GetModuleHandleExW(flags, pin as *const () as *const u16, &mut module) };
}

/// ViceHook's unload handler: on the script thread, just before the reload unloads the
/// module. It must not wait.
pub(crate) unsafe extern "C" fn on_unload() {
    if GONE.swap(true, AcqRel) {
        return;
    }
    crate::left();
    crate::menu::leave();
    crate::out::leave();
    crate::haptics::leave();
    crate::update::leave();
    // SAFETY: only what this module changed, each checked before it is put back.
    if !unsafe { crate::loader::undo() } {
        tracing::warn!("reload: another mod hooked a place after this one; this copy stays loaded and lets everything pass");
        pin();
        return;
    }
    let module = HELD.load(Acquire);
    // SAFETY: a thread of our own, given the reference `hold` took.
    let thread = match module {
        0 => std::ptr::null_mut(),
        _ => unsafe { CreateThread(std::ptr::null(), 0, Some(janitor), module as *const c_void, 0, std::ptr::null_mut()) },
    };
    if thread.is_null() {
        pin();
        return;
    }
    // SAFETY: our own handle; the thread runs on without it.
    unsafe { CloseHandle(thread) };
    tracing::info!("reload: the hooks are out");
}

/// Lets the module go once nothing runs in it: the sending thread has ended and no hook
/// has been entered for a while.
unsafe extern "system" fn janitor(module: *mut c_void) -> u32 {
    crate::out::join();
    crate::haptics::join();
    if !crate::update::join(Duration::from_secs(25)) {
        tracing::warn!("reload: the update check still runs; this copy stays loaded");
        return 0;
    }
    let start = Instant::now();
    let (mut seen, mut quiet) = (ENTERED.load(Acquire), Instant::now());
    loop {
        let entered = ENTERED.load(Acquire);
        if entered != seen || INSIDE.load(Acquire) != 0 {
            (seen, quiet) = (entered, Instant::now());
        } else if quiet.elapsed() >= Duration::from_millis(100) {
            break;
        }
        if start.elapsed() >= Duration::from_secs(10) {
            tracing::warn!("reload: something still calls a hook of this copy; it stays loaded");
            return 0;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    crate::out::close();
    tracing::info!("reload: this copy goes");
    // SAFETY: the reference `hold` took; nothing of this module runs after it.
    unsafe { FreeLibraryAndExitThread(module as HMODULE, 0) }
}
