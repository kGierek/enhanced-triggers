//! Enhanced DualSense for GTA VI (Xbox Series build 1.0.2.1), a ViceHook plugin with its own menu: adaptive triggers,
//! haptics and light bar. The trigger effects extend the Enhanced style of the VODKA pull request #2443.
#![allow(non_snake_case)]
#![cfg_attr(test, allow(dead_code))]

mod abs;
mod ammo;
mod animals;
mod art;
mod barrel;
mod beams;
mod behind;
mod berserk;
mod breakin;
mod breath;
mod building_doors;
mod bumps;
mod camera;
mod cardio;
mod footing;
mod case;
mod chute;
mod climb;
mod cost;
mod cover;
mod craft;
mod damage;
mod cycle;
mod dazed;
mod detector;
mod device;
mod doors;
mod drag;
mod early;
mod ends;
mod falls;
mod feel;
mod fight;
mod fire;
mod fishing;
mod fists;
mod flies;
mod fittings;
mod float;
mod fly;
mod focus;
mod frail;
mod grass;
mod grip;
mod ground;
mod gauge;
mod gym;
mod handbrake;
mod hands;
mod haptics;
mod heat;
mod hits;
mod hull;
mod hurt;
mod inputs;
mod inspect;
mod items;
mod jolts;
mod keys;
mod known;
mod lang;
mod light;
mod limiter;
mod loader;
mod loads;
mod looks;
mod love;
mod magic;
mod menu;
mod nitrous;
mod out;
mod models;
mod pace;
mod pad;
mod panel;
mod paddle;
mod passing;
mod pedals;
mod phone;
mod places;
mod presets;
mod profiles;
mod rain;
mod reflectors;
mod rest;
mod revs;
mod ride;
mod roar;
mod sear;
mod second;
mod settings;
mod shop;
mod shot;
mod sinks;
mod slam;
mod small;
mod smoke;
mod snow;
mod stage;
mod steps;
mod stereo;
mod swipe;
mod switches;
mod tackle;
mod tattoo;
mod telemetry;
mod tempo;
mod thumb;
mod title;
mod top;
mod topple;
mod touch;
mod trigger;
mod unload;
mod update;
mod vial;
mod vh;
mod watch;
mod wheels;

/// Tests only: the memory in use by the test program, counted by its allocations.
#[cfg(test)]
pub(crate) mod heap {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};

    pub static LIVE: AtomicIsize = AtomicIsize::new(0);
    struct Counted;
    // SAFETY: forwards to the system allocator.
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
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, FreeLibrary, HMODULE, SYSTEMTIME};
use windows_sys::Win32::System::LibraryLoader::{
    FreeLibraryAndExitThread, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleFileNameW, GetModuleHandleExW, GetModuleHandleW,
};
use windows_sys::Win32::System::SystemInformation::{GetSystemTime, GetTickCount64};
use windows_sys::Win32::System::SystemServices::{DLL_PROCESS_ATTACH, DLL_PROCESS_DETACH};
use windows_sys::Win32::System::Threading::{CreateThread, GetCurrentProcessId};

/// Name of the mod's files and its prefix in the loader's log. This is the former name of the mod, so that an update finds
/// the settings.
const NAME: &str = "EnhancedTriggers";
/// The displayed name.
const DISPLAY_NAME: &str = "Enhanced DualSense";
/// The title's PE timestamp in build 1.0.2.1.
const BUILD: u32 = 1_794_606_036;
/// "pid script key", set by the running copy for a copy that is loaded later (ViceHook's reload): while it is set, the
/// later copy only assigns its place to the running one. A copy that leaves before the reload (unload.rs) removes it,
/// so that the next copy starts normally. A copy that is not notified of reloads (ViceHook before 0.10.0, and every
/// copy before 0.1.100) stays loaded.
const SHARED: &str = "ENHANCED_TRIGGERS";
/// "pid": a copy has already written the log in this process; a later one appends to it.
const LOGGED: &str = "ENHANCED_TRIGGERS_LOG";

/// Reasons for the mod not to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    OtherBuild,
    Failed,
}

/// Time of the script's last run (ms; 0: not run yet). The pause menu, including the map, suspends scripts.
static RAN: AtomicU64 = AtomicU64::new(0);
/// Whether the script is in the middle of one of its frames, however long that takes.
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Time without a script frame (ms) after which the game counts as paused; and that after which the menu is closed for it.
const PAUSE: u64 = 400;
const CLOSES: u64 = 900;

fn paused() -> bool {
    stands_for(PAUSE)
}

/// Whether the script has not run for this long (ms).
fn stands_for(ms: u64) -> bool {
    let ran = RAN.load(Relaxed);
    ran != 0 && !RUNNING.load(Relaxed) && unsafe { GetTickCount64() }.wrapping_sub(ran) > ms
}

/// Whether the pause is long enough to be one of the player's, and not a moment in which the game loads.
fn stands_still() -> bool {
    stands_for(CLOSES)
}

/// Whether a menu of the title itself is open: the pause menu, or the start menu, which stays until the world is loaded and
/// the script runs for the first time.
fn in_a_menu() -> bool {
    RAN.load(Relaxed) == 0 || paused()
}

/// The current state that the trigger effects depend on.
pub(crate) fn now() -> feel::Now {
    let (wheel, pulls) = pad::for_triggers();
    feel::eases(settings::adrenaline_triggers() && watch::adrenaline(), pulls);
    let now = title::now(pulls);
    let o = settings::options();
    let ms = unsafe { GetTickCount64() };
    let (chute, opens) = chute::now();
    let (hands, beat) = hands::now(wheel, pulls);
    let sink = stage::wrench(now.titles[1].is_some_and(|e| e != trigger::Trigger::Off));
    let rest = rest::step(pulls, if paused() { None } else { feel::rests(&now, &o, ride::speed()) }, ms);
    let hot = heat::shown(now.in_vehicle, pulls[0]);
    let sunk = sinks::since(ms).is_some();
    feel::Now { rest, hot, sunk, paused: paused(), wheel, chute, opens, hands, beat, gym: gym::now(now.titles, now.in_vehicle, pulls), hit: gym::hit(), fishing: fishing::now(now.titles, now.in_vehicle, pulls), sink, ..now }
}

static SCRIPT: AtomicUsize = AtomicUsize::new(0);
/// Whether the hooks in the title are installed: without them, the weapon in the player's hand is unknown.
static RUNS: AtomicBool = AtomicBool::new(false);
/// This module's handle; and whether ViceHook was found and the mod has started (once).
static MODULE: AtomicUsize = AtomicUsize::new(0);
static ATTACHED: AtomicBool = AtomicBool::new(false);
static KEY: AtomicUsize = AtomicUsize::new(0);
/// The number of the script instance that is active.
static TURN: AtomicU32 = AtomicU32::new(0);

unsafe extern "C" fn on_key(key: u32, _: u16, _: u8, _: i32, _: i32, was_down: i32, is_up: i32) {
    menu::key(key, was_down != 0, is_up != 0);
}

/// The folder of ViceHook, which loads plugins from copies in another folder.
fn folder(module: HMODULE) -> Option<PathBuf> {
    let mut buf = [0u16; 2048];
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    use std::os::windows::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])).parent()?.to_path_buf())
}

/// Whether the mod was loaded by VISE (its core module is present).
fn under_vise() -> bool {
    // SAFETY: only looks up a loaded module.
    !unsafe { GetModuleHandleW(windows_sys::core::w!("vise_core.dll")) }.is_null()
}

/// The folder of the log and the settings. With ViceHook: its own folder, as it loads plugins from copies elsewhere.
/// With VISE: the folder of this file (plugins\), where VISE keeps mods and their settings; its ViceHook bridge is in
/// the runner's folder. A settings file in ViceHook's folder (VISE's installer copies them there) is taken over once.
fn home(api: &vh::Api) -> Option<PathBuf> {
    let hook = folder(api.module)?;
    // SAFETY: only looks up a loaded module.
    let vise = under_vise();
    let own = folder(MODULE.load(Acquire) as HMODULE);
    let Some(mut own) = own.filter(|_| vise) else { return Some(hook) };
    // A copy that VISE keeps for itself (plugins\.vise-hot\...): the plugins folder above it.
    if own.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
        own = own.parent()?.to_path_buf();
    }
    let ini = format!("{NAME}.ini");
    if own != hook && !own.join(&ini).exists() && hook.join(&ini).exists() {
        let _ = std::fs::copy(hook.join(&ini), own.join(&ini));
    }
    Some(own)
}

/// The parts of the start that need neither a script nor the story, and whether each of them is done: by the script in its
/// first frame, or by the thread of early.rs before that.
struct Begun {
    /// The log and the settings.
    told: bool,
    /// The reports of the controller; the value is whether they are read.
    pads: Option<bool>,
    /// The writes of the layer to the controller, and the end of the program.
    writes: bool,
}

static BEGUN: Mutex<Begun> = Mutex::new(Begun { told: false, pads: None, writes: false });

impl Begun {
    fn tell(&mut self, api: &vh::Api) {
        if !std::mem::replace(&mut self.told, true) {
            opens(api);
        }
    }

    /// The controller's reports come first: the title's effects have no use without them.
    fn pads(&mut self) -> bool {
        *self.pads.get_or_insert_with(|| {
            let read = pad::install();
            keys::install();
            read
        })
    }

    /// False: the layer does not write to the controller in a known way. The next call tries again.
    fn writes(&mut self, base: usize) -> bool {
        if !self.writes && out::install() {
            self.writes = true;
            ends::install(base);
        }
        self.writes
    }
}

/// Whether the script has begun to run.
fn scripted() -> bool {
    TURN.load(Acquire) != 0
}

/// Calls `does` if the script has not begun to run; the script's first frame waits until it has returned.
fn unless_scripted<T>(does: impl FnOnce() -> T) -> Option<T> {
    let _begun = BEGUN.lock().unwrap_or_else(|e| e.into_inner());
    (!scripted()).then(does)
}

/// Starts what the haptics and the light bar need, before the script. False: the script has begun, the haptics are off, or a part
/// is not as expected; the script then does the rest.
fn begin_early(api: &vh::Api) -> bool {
    let mut begun = BEGUN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(base) = vh::title(api).filter(|_| !scripted()) else { return false };
    begun.tell(api);
    let haptics = settings::haptics();
    // The light that runs while the title loads needs the reports to the controller only.
    if haptics && (haptics::unfinished() || !haptics::fits(base)) || !haptics && !settings::loading_light() {
        return false;
    }
    begun.pads();
    begun.writes(base) && title::found(base) && haptics
}

/// The file of the log. A copy of the mod that is unloaded closes it ([`log_ends`]).
static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);

struct Log;

impl std::io::Write for Log {
    fn write(&mut self, line: &[u8]) -> std::io::Result<usize> {
        match &mut *LOG.lock().unwrap_or_else(|e| e.into_inner()) {
            Some(file) => file.write(line),
            None => Ok(line.len()),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Closes the log: the last call before this copy is unloaded.
fn log_ends() {
    *LOG.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Opens the log and reads the settings.
fn opens(api: &vh::Api) {
    if let Some(dir) = home(api) {
        let path = dir.join(format!("{NAME}.log"));
        let pid = unsafe { GetCurrentProcessId() }.to_string();
        let again = std::env::var(LOGGED).is_ok_and(|v| v == pid);
        // Opened for appending only: a copy that leaves writes its last lines after the next one has started.
        let fresh = if again { Ok(()) } else { std::fs::File::create(&path).map(drop) };
        let file = fresh.and_then(|()| std::fs::OpenOptions::new().append(true).open(&path));
        if let Ok(file) = file {
            *LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(file);
            let _ = tracing_subscriber::fmt().with_writer(|| Log).with_ansi(false).with_target(false).try_init();
            // SAFETY: sets a variable in the environment of this process.
            unsafe { std::env::set_var(LOGGED, &pid) };
        }
        if again {
            tracing::info!("reloaded: a new copy continues this log");
        }
        settings::load(dir.join(format!("{NAME}.ini")));
        fire::lives_in(&dir);
    }
    let v = api.hook_version();
    // Diagnostic builds log their name.
    let test = option_env!("ET_TEST").map_or(String::new(), |t| format!(" (test {t})"));
    tracing::info!("{DISPLAY_NAME} {}{test} on ViceHook {}.{}.{}", env!("CARGO_PKG_VERSION"), v >> 16 & 255, v >> 8 & 255, v & 255);
    // The file name of the layer's program, without its path.
    let layer = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
    let name = layer.as_deref().unwrap_or("unknown");
    if loader::native() {
        tracing::info!("layer: {name} (native build, {})", loader::library_name().as_deref().unwrap_or("its library is not known"));
    } else {
        tracing::info!("layer: {name}");
    }
    shot::launcher(layer.as_deref());
    if under_vise() {
        tracing::info!("loader: VISE (its ViceHook)");
    }
    if !api.watches() {
        tracing::info!(
            "ViceHook: no nativeWatch. Not felt: a photograph, an opened safe. Only in part: fishing (no tension of the line, no runs of the fish), \
             the metal detector (from its tones), the workshop (the kind of a part from its sound), switched radios and lights, deeds in the relationship"
        );
    }
}

fn start(api: &vh::Api) {
    let mut begun = BEGUN.lock().unwrap_or_else(|e| e.into_inner());
    begun.tell(api);
    let base = api.game_base();
    let pads = begun.pads();
    if api.game_version() == BUILD {
        places::check(base);
    }
    let problem = if api.game_version() != BUILD {
        Some(Problem::OtherBuild)
    } else if !begun.writes(base) {
        tracing::warn!("the layer does not write to the pad with WriteFile");
        Some(Problem::Failed)
    } else {
        // SAFETY: the base address is that of the title in the build that the offsets belong to, on one of its threads.
        // This module stays loaded while the title's code refers to it (unload.rs).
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
        "{DISPLAY_NAME}{}   {}",
        if problem.is_some() { format!(": {}", lang::tr("NOT running")) } else { String::new() },
        menu::startup_hint(),
    ));
    update::start();
    if problem.is_none() {
        listens(api);
    }
}

/// Registers the parts that are informed about calls of natives. Each registration can stop the game for a moment
/// ([`vh::slow`]), and in the script's first frame the loading screen still covers that. The parts repeat it themselves, as a
/// reload of ViceHook drops the registrations.
fn listens(api: &vh::Api) {
    if settings::haptics() && haptics::is_new() {
        if settings::haptics_things() > 0.0 {
            breakin::listen(api);
            switches::listen(api);
        }
        if settings::haptics_tuning() > 0.0 {
            shop::listen(api);
        }
        let [_, _, _, _, looks, _] = settings::haptics_small();
        if looks > 0.0 {
            looks::listen(api);
        }
    }
    if settings::haptics() || settings::detector_light().is_some() {
        detector::listen(api);
    }
    tackle::listen(api);
}

unsafe extern "C" fn script() {
    let turn = TURN.fetch_add(1, AcqRel) + 1;
    let Some(api) = vh::api() else { return };
    if turn == 1 {
        start(api);
    }
    loop {
        // After a reload the script starts again; an older instance stays idle.
        if TURN.load(Acquire) == turn {
            let _timed = cost::Timed::start(cost::Site::Script);
            RUNNING.store(true, Relaxed);
            RAN.store(unsafe { GetTickCount64() }, Relaxed);
            cost::part("menu", || {
                let _timed = cost::Timed::start(cost::Site::Menu);
                menu::frame(api);
            });
            title::poll(api);
            let (weapon, gun) = title::gun();
            cost::part("ammo", || {
                let _timed = cost::Timed::start(cost::Site::Ammo);
                ammo::poll(api, weapon, gun);
                pace::poll(api, gun);
            });
            cost::part("ride", || {
                let _timed = cost::Timed::start(cost::Site::Ride);
                ride::poll(api, title::driving());
            });
            cost::part("gym", || {
                let _timed = cost::Timed::start(cost::Site::Gym);
                gym::poll(api);
            });
            cost::part("fishing", || {
                let _timed = cost::Timed::start(cost::Site::Fishing);
                fishing::poll(api, weapon);
            });
            cost::part("chute", || chute::poll(api, title::driving()));
            if RUNS.load(Relaxed) {
                cost::part("stage", || stage::poll(api));
                cost::part("hands", || hands::poll(api, weapon, title::driving()));
                haptics::rag::poll(api);
                cost::part("haptics", haptics::poll);
                cost::part("scenes", || haptics::clubs::asks(api));
                cost::part("rain", || rain::poll(api));
                cost::part("climb", || climb::poll(api, title::driving()));
                cost::part("steps", || steps::poll(api, title::driving()));
                cost::part("grass", || grass::poll(api, title::driving()));
                cost::part("passing", || {
                    passing::poll(api);
                    bumps::poll(api);
                });
                cost::part("small", || small::poll(api));
                cost::part("fittings", || fittings::poll(api));
                cost::part("building doors", || building_doors::poll(api));
            }
            cost::part("detector", || detector::poll(api));
            cost::part("beams", || beams::poll(api));
            cost::part("watch", || watch::poll(api));
            cost::part("hits", || hits::poll(api));
            cost::part("swipe", || swipe::poll(api));
            cost::part("phone in hand", || thumb::poll(api));
            cost::part("update", || update::poll(api));
            RAN.store(unsafe { GetTickCount64() }, Relaxed);
            RUNNING.store(false, Relaxed);
        }
        api.wait();
    }
}

/// Called when this copy leaves the game, so that the next copy does not assign its place to it.
pub(crate) fn left() {
    let mine = script as *const () as usize;
    let named = std::env::var(SHARED).is_ok_and(|v| v.split(' ').nth(1).and_then(|p| p.parse::<usize>().ok()) == Some(mine));
    if named {
        // SAFETY: removes a variable from the environment of this process.
        unsafe { std::env::remove_var(SHARED) };
    }
}

/// The script and the key handler of the copy that runs in this process, if there is one.
fn shared() -> Option<(usize, usize)> {
    let v = std::env::var(SHARED).ok()?;
    let mut n = v.split(' ').map(|p| p.parse::<usize>().ok());
    (n.next()?? == std::process::id() as usize).then_some((n.next()??, n.next()??))
}

fn attach(module: HMODULE) -> bool {
    let Some(api) = vh::api() else { return false };
    if ATTACHED.swap(true, AcqRel) {
        return true;
    }
    let (run, key) = shared().unwrap_or_else(|| {
        let mine = (script as *const () as usize, on_key as *const () as usize);
        // SAFETY: sets a variable in the environment of this process.
        unsafe { std::env::set_var(SHARED, format!("{} {} {}", std::process::id(), mine.0, mine.1)) };
        match api.unload_register {
            // ViceHook notifies the copy before a reload, and it leaves then. Until that is complete, the module stays
            // loaded even if it is freed, as the title's code refers to it. SAFETY: calls ViceHook's export with this
            // module and one of its functions.
            Some(register) => unsafe {
                register(module, unload::on_unload);
                unload::hold();
            },
            None => {
                let mut pinned = std::ptr::null_mut();
                // SAFETY: keeps this module loaded, as the title's code will refer to it.
                unsafe {
                    GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, mine.0 as *const u16, &mut pinned);
                }
            }
        }
        mine
    });
    SCRIPT.store(run, Release);
    KEY.store(key, Release);
    // SAFETY: functions of this copy, or of an older one that stays loaded (pinned).
    unsafe {
        let key: vh::KeyHandler = std::mem::transmute(key);
        (api.key_unregister)(key); // prevents a second registration
        (api.script_register)(module, std::mem::transmute::<usize, vh::Script>(run));
        (api.key_register)(key);
    }
    // Not for a copy that hands over to a running one.
    if run == script as *const () as usize {
        early::start(api);
    }
    true
}

/// Starts [`waits`] on a thread of its own, with a reference to this module that the thread releases at its end.
fn await_hook() {
    let mut module = std::ptr::null_mut();
    // SAFETY: an address in this module, and a thread that runs a function of it.
    unsafe {
        if GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, await_hook as *const () as *const u16, &mut module) == 0 {
            return;
        }
        let thread = CreateThread(std::ptr::null(), 0, Some(waits), module, 0, std::ptr::null_mut());
        if thread.is_null() {
            FreeLibrary(module);
        } else {
            CloseHandle(thread);
        }
    }
}

/// Whether the mod registers itself with a ViceHook that has been in the process for `there`, without a call of
/// [`ViceHookOnLoad`]: once ViceHook has started, and with VISE (`vise`) not before VISE has had the time for that call.
fn on_its_own(there: Option<Duration>, vise: bool) -> bool {
    const STARTED: Duration = Duration::from_millis(500);
    const CALLED: Duration = Duration::from_secs(10);
    there.is_some_and(|there| there >= if vise { CALLED } else { STARTED })
}

/// Waits for a ViceHook that is loaded after this module. A layer that loads the folder of the mods itself goes by their
/// names, and ViceHook does not call [`ViceHookOnLoad`] of a mod that is loaded already.
unsafe extern "system" fn waits(module: *mut c_void) -> u32 {
    const LOOKS: Duration = Duration::from_millis(100);
    const PATIENCE: Duration = Duration::from_secs(60);
    const LATEST: Duration = Duration::from_secs(1800);
    let since = Instant::now();
    let (mut found, mut told) = (None, false);
    // Not a second copy beside one that runs.
    while !ATTACHED.load(Acquire) && shared().is_none() && since.elapsed() < LATEST {
        let there = vh::api().map(|_| found.get_or_insert_with(Instant::now).elapsed());
        if on_its_own(there, under_vise()) && attach(module) {
            break;
        }
        if there.is_none() && !told && since.elapsed() >= PATIENCE {
            told = true;
            alone(module);
        }
        std::thread::sleep(LOOKS);
    }
    // SAFETY: the reference taken by `await_hook`; no code of this module runs on this thread after this call.
    unsafe { FreeLibraryAndExitThread(module, 0) }
}

/// Adds the reason why the mod does not run to the log beside this file: without ViceHook there is no other place for it. The log is
/// not begun anew, as it can be that of another process in which the mod runs.
fn alone(module: HMODULE) {
    let Some(dir) = folder(module) else { return };
    let mut at = SYSTEMTIME::default();
    // SAFETY: fills a local variable.
    unsafe { GetSystemTime(&mut at) };
    let text = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z  INFO {DISPLAY_NAME} {}: not running. The file is loaded, but there is no ViceHook in the \
         game that it can use: ViceHook.dll is missing, was not loaded, or is too old.\n",
        at.wYear, at.wMonth, at.wDay, at.wHour, at.wMinute, at.wSecond,
        env!("CARGO_PKG_VERSION")
    );
    let log = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(format!("{NAME}.log")));
    let _ = log.and_then(|mut log| log.write_all(text.as_bytes()));
}

/// Called once by VISE after the mod is loaded, outside the loader lock. The export also identifies the file as a
/// ViceHook mod: VISE then provides its ViceHook (if another ViceHook is present), notifies the mod before a reload,
/// and reloads it with the reload key (VISE repository, `core/src/plugin_binary.cpp`).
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
        // The module stays loaded even if ViceHook is not available yet: VISE provides it only after loading the mod,
        // through `ViceHookOnLoad`.
        DLL_PROCESS_ATTACH => {
            MODULE.store(module as usize, Release);
            if !attach(module) {
                await_hook();
            }
            1
        }
        // Not at the end of the process, nor after the mod has left by itself: ViceHook has already dropped the
        // registrations then.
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
            // At the end of the program, the triggers are released.
            out::end();
            1
        }
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loader_that_comes_later_is_used_once_it_has_started() {
        let there = |ms, vise| on_its_own(Some(Duration::from_millis(ms)), vise);
        assert!(!on_its_own(None, false) && !on_its_own(None, true), "there is none");
        assert!(!there(100, false) && there(500, false));
        assert!(!there(9_900, true) && there(10_000, true), "VISE calls the mod itself");
    }
}
