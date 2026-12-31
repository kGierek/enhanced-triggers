//! Removes the mod from a running game, so that a newer copy can take its place. ViceHook's reload (Insert, or
//! HotReload when an .asi file changes) calls [`on_unload`] first, since ViceHook 0.10.0. The changes that the mod has
//! made to the title and the layer are reverted, so that the new copy finds the same conditions as at a normal start.
//! The module is unloaded once none of its code is running any more. If a change cannot be reverted because another mod
//! has hooked the same place later, this copy stays loaded permanently, and its hooks only pass the calls on.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::*};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    FreeLibraryAndExitThread, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW,
};
use windows_sys::Win32::System::Threading::CreateThread;

/// The mod is inactive: every hook only passes its call on.
static GONE: AtomicBool = AtomicBool::new(false);
/// Number of threads inside a hook at the moment, and number of times that a hook has been entered.
static INSIDE: AtomicUsize = AtomicUsize::new(0);
static ENTERED: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn gone() -> bool {
    GONE.load(Acquire)
}

/// Held while a hook is running: the module is not unloaded during that time.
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

/// The reference to the module taken by [`hold`]; [`janitor`] releases it.
static HELD: AtomicUsize = AtomicUsize::new(0);

/// Keeps this module loaded, even if other references to it are released, until [`janitor`] releases this one.
pub(crate) fn hold() {
    let mut module = std::ptr::null_mut();
    // SAFETY: an address in this module.
    if unsafe { GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, hold as *const () as *const u16, &mut module) } != 0 {
        HELD.store(module as usize, Release);
    }
}

/// Keeps this module loaded permanently.
fn pin() {
    let mut module = std::ptr::null_mut();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN;
    // SAFETY: an address in this module.
    unsafe { GetModuleHandleExW(flags, pin as *const () as *const u16, &mut module) };
}

/// ViceHook's unload handler: called on the script thread, just before the reload unloads the module. It must not
/// block.
pub(crate) unsafe extern "C" fn on_unload() {
    if GONE.swap(true, AcqRel) {
        return;
    }
    crate::left();
    crate::early::leave();
    crate::menu::leave();
    crate::out::leave();
    crate::haptics::leave();
    crate::update::leave();
    // SAFETY: reverts only changes made by this module, each of which is checked first.
    if !unsafe { crate::loader::undo() } {
        tracing::warn!("reload: another mod hooked a place after this one; this copy stays loaded and passes all calls on");
        pin();
        return;
    }
    let module = HELD.load(Acquire);
    // SAFETY: a thread of this module, which receives the reference taken by `hold`.
    let thread = match module {
        0 => std::ptr::null_mut(),
        _ => unsafe { CreateThread(std::ptr::null(), 0, Some(janitor), module as *const c_void, 0, std::ptr::null_mut()) },
    };
    if thread.is_null() {
        pin();
        return;
    }
    // SAFETY: the handle has just been created here; the thread continues without it.
    unsafe { CloseHandle(thread) };
    tracing::info!("reload: the hooks are out");
}

/// Unloads the module once none of its code is running: the sending thread, the haptics and the update check have
/// ended, and no hook has been entered for 100 ms. If the update check does not end within 25 s, or if hooks are still
/// being entered after 10 s, the module stays loaded.
unsafe extern "system" fn janitor(module: *mut c_void) -> u32 {
    crate::early::join();
    crate::out::join();
    crate::haptics::join();
    crate::art::join();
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
    tracing::info!("reload: this copy is unloaded");
    crate::log_ends();
    // SAFETY: the reference taken by `hold`; no code of this module runs after this call.
    unsafe { FreeLibraryAndExitThread(module as HMODULE, 0) }
}
