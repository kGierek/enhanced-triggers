//! Enhanced Triggers for GTA VI (Xbox Series build 1.0.2.1) with a DualSense,
//! as a ViceHook plugin: the Enhanced trigger style of the VODKA pull request
//! #2443, with a menu of its own.
#![allow(non_snake_case)]
#![cfg_attr(test, allow(dead_code))]

mod abs;
mod ammo;
mod berserk;
mod case;
mod chute;
mod cost;
mod cover;
mod feel;
mod fire;
mod fishing;
mod ground;
mod gym;
mod hands;
mod haptics;
mod hits;
mod inputs;
mod lang;
mod light;
mod loader;
mod love;
mod menu;
mod out;
mod models;
mod pace;
mod pad;
mod rain;
mod ride;
mod settings;
mod steps;
mod swipe;
mod telemetry;
mod title;
mod top;
mod trigger;
mod unload;
mod update;
mod vh;
mod watch;

/// Tests only: how much memory this program has in use, by its allocations.
#[cfg(test)]
pub(crate) mod heap {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};

    pub static LIVE: AtomicIsize = AtomicIsize::new(0);
    struct Counted;
    // SAFETY: the system's own, counted.
    unsafe impl GlobalAlloc for Counted {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            LIVE.fetch_add(layout.size() as isize, Relaxed);
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
            LIVE.fetch_sub(layout.size() as isize, Relaxed);
            unsafe { System.dealloc(at, layout) }
        }
    }
    #[global_allocator]
    static ALL: Counted = Counted;
}

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::*};

use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleFileNameW, GetModuleHandleExW, GetModuleHandleW,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::SystemServices::{DLL_PROCESS_ATTACH, DLL_PROCESS_DETACH};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;

const NAME: &str = "EnhancedTriggers";
/// The title's PE timestamp in build 1.0.2.1.
const BUILD: u32 = 1_794_606_036;
/// "pid script key", set by the copy that runs, for a copy loaded later (ViceHook's
/// reload): while it is set, the later copy only hands the running one its place.
/// A copy that leaves before the reload (unload.rs) takes it away, so the next one
/// starts afresh; one that is never told of reloads (ViceHook before 0.10.0, and
/// every copy before 0.1.100) stays for good.
const SHARED: &str = "ENHANCED_TRIGGERS";
/// "pid": a copy has written the log in this game already; a later one adds to it.
const LOGGED: &str = "ENHANCED_TRIGGERS_LOG";

/// Why the mod does not run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    OtherBuild,
    Failed,
}

/// When the script last ran (ms; 0: not yet). The pause menu, the map in it, holds scripts.
static RAN: AtomicU64 = AtomicU64::new(0);
/// After this long without a frame of the script (ms) the game is paused.
const PAUSE: u64 = 400;

fn paused() -> bool {
    let ran = RAN.load(Relaxed);
    ran != 0 && unsafe { GetTickCount64() }.wrapping_sub(ran) > PAUSE
}

/// What the triggers are to go by now.
pub(crate) fn now() -> feel::Now {
    let (wheel, pulls) = pad::for_triggers();
    let now = title::now(pulls);
    let o = settings::options();
    let zone = match now.kind {
        _ if !now.in_vehicle => None,
        crate::ride::Kind::Other if o.notch > 0 && o.kickdown > 0 => Some(o.notch_zone),
        // A motorcycle: full gas (93%) is past the last zone.
        // With a notch on its grip, past the notch as in a car.
        crate::ride::Kind::Motorcycle if o.bike_kickdown > 0 => Some(if o.bike_notch > 0 { o.bike_zone } else { 8 }),
        _ => None,
    };
    let ms = unsafe { GetTickCount64() };
    let kickdown = feel::KICK.lock().unwrap_or_else(|e| e.into_inner()).step(pulls[1], zone, ms);
    let (chute, opens) = chute::now();
    let (hands, beat) = hands::now(wheel, pulls);
    feel::Now { paused: paused(), wheel, kickdown, chute, opens, hands, beat, gym: gym::now(now.titles, now.in_vehicle, pulls), hit: gym::hit(), fishing: fishing::now(now.titles, now.in_vehicle, pulls), ..now }
}

static SCRIPT: AtomicUsize = AtomicUsize::new(0);
/// Whether the title's own part runs: without it, the weapon in the player's hand is not known.
static RUNS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// This module, and whether it found ViceHook and started (once).
static MODULE: AtomicUsize = AtomicUsize::new(0);
static ATTACHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static KEY: AtomicUsize = AtomicUsize::new(0);
/// Which start of the script is the live one.
static TURN: AtomicU32 = AtomicU32::new(0);

unsafe extern "C" fn on_key(key: u32, _: u16, _: u8, _: i32, _: i32, was_down: i32, is_up: i32) {
    menu::key(key, was_down != 0, is_up != 0);
}

/// ViceHook's own folder: ViceHook loads plugins from copies elsewhere.
fn folder(module: HMODULE) -> Option<PathBuf> {
    let mut buf = [0u16; 2048];
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    use std::os::windows::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])).parent()?.to_path_buf())
}

/// Whether VISE loaded this (its core is there).
fn under_vise() -> bool {
    // SAFETY: a plain lookup of a loaded module.
    !unsafe { GetModuleHandleW(windows_sys::core::w!("vise_core.dll")) }.is_null()
}

/// Where the log and the settings live. With ViceHook, its own folder (it loads
/// plugins from copies elsewhere). Under VISE, this file's own folder (plugins\),
/// where VISE has its mods and their settings; ViceHook's bridge is in the runner's
/// folder there. A settings file left by ViceHook's folder (VISE's installer copies
/// them there) is brought along once.
fn home(api: &vh::Api) -> Option<PathBuf> {
    let hook = folder(api.module)?;
    // SAFETY: a plain lookup of a loaded module.
    let vise = under_vise();
    let own = folder(MODULE.load(Acquire) as HMODULE);
    let Some(mut own) = own.filter(|_| vise) else { return Some(hook) };
    // A copy VISE keeps for itself (plugins\.vise-hot\...): the plugins folder above it.
    if own.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
        own = own.parent()?.to_path_buf();
    }
    let ini = format!("{NAME}.ini");
    if own != hook && !own.join(&ini).exists() && hook.join(&ini).exists() {
        let _ = std::fs::copy(hook.join(&ini), own.join(&ini));
    }
    Some(own)
}

fn start(api: &vh::Api) {
    if let Some(dir) = home(api) {
        let path = dir.join(format!("{NAME}.log"));
        let pid = unsafe { GetCurrentProcessId() }.to_string();
        let again = std::env::var(LOGGED).is_ok_and(|v| v == pid);
        // Always added to at its end: a copy that leaves writes its last lines after the next one began.
        let fresh = if again { Ok(()) } else { std::fs::File::create(&path).map(drop) };
        let file = fresh.and_then(|()| std::fs::OpenOptions::new().append(true).open(&path));
        if let Ok(file) = file {
            let _ = tracing_subscriber::fmt().with_writer(Mutex::new(file)).with_ansi(false).with_target(false).try_init();
            // SAFETY: the process's own environment, as any program sets it.
            unsafe { std::env::set_var(LOGGED, &pid) };
        }
        if again {
            tracing::info!("reloaded: a new copy goes on with this log");
        }
        settings::load(dir.join(format!("{NAME}.ini")));
        fire::lives_in(&dir);
    }
    let v = api.hook_version();
    tracing::info!("{NAME} {} on ViceHook {}.{}.{}", env!("CARGO_PKG_VERSION"), v >> 16 & 255, v >> 8 & 255, v & 255);
    // The layer, for bug reports: its program's name only.
    let layer = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
    tracing::info!("layer: {}", layer.as_deref().unwrap_or("unknown"));
    if under_vise() {
        tracing::info!("loader: VISE (its ViceHook)");
    }
    let base = api.game_base();
    // Reports first: the title's effects mean nothing without them.
    let pads = pad::install();
    let problem = if api.game_version() != BUILD {
        Some(Problem::OtherBuild)
    } else if !out::install() {
        tracing::warn!("the layer does not write to the pad with WriteFile");
        Some(Problem::Failed)
    } else {
        // SAFETY: the mapped title of the build the offsets are for, on one of
        // its threads. This module stays while the title leads to it (unload.rs).
        let title = unsafe { title::install(base) }.map_err(|e| tracing::warn!("title: {e}")).err().map(|()| Problem::Failed);
        if title.is_none() {
            let engine = telemetry::install(base);
            tracing::info!("engine: {}", if engine { "its own numbers are read" } else { "not read here: no rev limiter" });
            if !abs::install(base) {
                tracing::info!("brakes: the wheels are not read here, only how fast a car slows");
            }
        }
        title
    };
    menu::set_problem(problem);
    RUNS.store(problem.is_none(), Relaxed);
    tracing::info!("pad: its buttons {}", if pads { "are read beside the game" } else { "are not seen: no weapon wheel" });
    let state = problem.map_or("running".to_owned(), |p| format!("not running ({p:?})"));
    tracing::info!("{state}");
    api.log(&format!("{NAME} {}: {state}", env!("CARGO_PKG_VERSION")));
    api.notify(&format!(
        "Enhanced Triggers{}   {}",
        if problem.is_some() { format!(": {}", lang::tr("NOT running")) } else { String::new() },
        menu::opened_by(),
    ));
    update::start();
}

unsafe extern "C" fn script() {
    let turn = TURN.fetch_add(1, AcqRel) + 1;
    let Some(api) = vh::api() else { return };
    if turn == 1 {
        start(api);
    }
    loop {
        // After a reload the script runs again; an older one left over idles.
        if TURN.load(Acquire) == turn {
            let _timed = cost::Timed::start(cost::Site::Script);
            RAN.store(unsafe { GetTickCount64() }, Relaxed);
            let part = cost::Timed::start(cost::Site::Menu);
            menu::frame(api);
            drop(part);
            let (weapon, gun) = title::gun();
            let part = cost::Timed::start(cost::Site::Ammo);
            ammo::poll(api, weapon, gun);
            pace::poll(api, gun);
            drop(part);
            let part = cost::Timed::start(cost::Site::Ride);
            ride::poll(api, title::driving());
            drop(part);
            let part = cost::Timed::start(cost::Site::Gym);
            gym::poll(api);
            drop(part);
            let part = cost::Timed::start(cost::Site::Fishing);
            fishing::poll(api, weapon);
            drop(part);
            chute::poll(api, title::driving());
            if RUNS.load(Relaxed) {
                hands::poll(api, weapon, title::driving());
                haptics::poll();
                rain::poll(api);
                steps::poll(api, title::driving());
            }
            watch::poll(api);
            hits::poll(api);
            swipe::poll(api);
            update::poll(api);
        }
        api.wait();
    }
}

/// This copy leaves the game: the next one is not to hand it its place.
pub(crate) fn left() {
    let mine = script as *const () as usize;
    let named = std::env::var(SHARED).is_ok_and(|v| v.split(' ').nth(1).and_then(|p| p.parse::<usize>().ok()) == Some(mine));
    if named {
        // SAFETY: the process's own environment, as any program sets it.
        unsafe { std::env::remove_var(SHARED) };
    }
}

fn attach(module: HMODULE) -> bool {
    let Some(api) = vh::api() else { return false };
    if ATTACHED.swap(true, AcqRel) {
        return true;
    }
    let pid = unsafe { GetCurrentProcessId() };
    let shared = std::env::var(SHARED).ok().and_then(|v| {
        let mut n = v.split(' ').map(|p| p.parse::<usize>().ok());
        (n.next()?? == pid as usize).then_some((n.next()??, n.next()??))
    });
    let (run, key) = shared.unwrap_or_else(|| {
        let mine = (script as *const () as usize, on_key as *const () as usize);
        // SAFETY: the process's own environment, as any program sets it.
        unsafe { std::env::set_var(SHARED, format!("{pid} {} {}", mine.0, mine.1)) };
        match api.unload_register {
            // Told before a reload: the copy leaves then. Until it has, it stays
            // loaded whoever frees it, as the title's code leads into it.
            // SAFETY: ViceHook's export, with this module and a function of it.
            Some(register) => unsafe {
                register(module, unload::on_unload);
                unload::hold();
            },
            None => {
                let mut pinned = std::ptr::null_mut();
                // SAFETY: keeps this module loaded: the title's code will lead into it.
                unsafe {
                    GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, mine.0 as *const u16, &mut pinned);
                }
            }
        }
        mine
    });
    SCRIPT.store(run, Release);
    KEY.store(key, Release);
    // SAFETY: functions of this copy, or of an older one that stays for good (pinned).
    unsafe {
        let key: vh::KeyHandler = std::mem::transmute(key);
        (api.key_unregister)(key); // never twice
        (api.script_register)(module, std::mem::transmute::<usize, vh::Script>(run));
        (api.key_register)(key);
    }
    true
}

/// Under VISE: called once the mod is loaded, outside the loader lock. Exporting it is
/// also how VISE knows this is a ViceHook mod: then it hands it its ViceHook (when
/// another ViceHook is about, otherwise not), tells it before a reload and reloads it
/// with the reload key (the VISE repository, `core/src/plugin_binary.cpp`).
#[unsafe(no_mangle)]
pub extern "C" fn ViceHookOnLoad() {
    let module = MODULE.load(Acquire) as HMODULE;
    if !module.is_null() && !ATTACHED.load(Acquire) && !attach(module) {
        tracing::warn!("no ViceHook found, not even through ViceHookOnLoad");
    }
}

#[unsafe(no_mangle)]
unsafe extern "system" fn DllMain(module: HMODULE, reason: u32, reserved: *mut c_void) -> i32 {
    match reason {
        // Kept loaded even without ViceHook yet: VISE gives it to the mod only after
        // loading it, through `ViceHookOnLoad`.
        DLL_PROCESS_ATTACH => {
            MODULE.store(module as usize, Release);
            attach(module);
            1
        }
        // Not when the process ends, nor after the mod left on its own: ViceHook
        // has dropped what was registered then.
        DLL_PROCESS_DETACH if reserved.is_null() && KEY.load(Acquire) != 0 && !unload::gone() => {
            if let Some(api) = vh::api() {
                unsafe {
                    (api.key_unregister)(std::mem::transmute::<usize, vh::KeyHandler>(KEY.load(Acquire)));
                    (api.script_unregister)(module);
                }
            }
            1
        }
        DLL_PROCESS_DETACH if !reserved.is_null() => {
            // The program ends: no stiff triggers left behind.
            out::end();
            1
        }
        _ => 1,
    }
}
