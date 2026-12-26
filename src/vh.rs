//! ViceHook's exports, looked up by name: those of 0.3.3 (the one Kerosene
//! brings) are required, newer ones are used when there.

use std::ffi::{CString, c_char, c_void};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::w;

pub(crate) type KeyHandler = unsafe extern "C" fn(u32, u16, u8, i32, i32, i32, i32);
pub(crate) type Script = unsafe extern "C" fn();

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Pad {
    pub buttons: u16,
    pub triggers: [u8; 2],
    pub sticks: [i16; 4],
}

pub(crate) const BLOCK_KEYBOARD: u32 = 1;
pub(crate) const BLOCK_PAD_NAV: u32 = 2;

/// (id, what it was given, how many cells, what it gave back)
pub(crate) type Watcher = unsafe extern "C" fn(u64, *const u64, i32, *const u64);

pub(crate) struct Api {
    pub module: HMODULE,
    pub script_register: unsafe extern "C" fn(HMODULE, Script),
    pub script_unregister: unsafe extern "C" fn(HMODULE),
    script_wait: unsafe extern "C" fn(u32),
    pub key_register: unsafe extern "C" fn(KeyHandler),
    pub key_unregister: unsafe extern "C" fn(KeyHandler),
    block_input: unsafe extern "C" fn(u32),
    block_key: Option<unsafe extern "C" fn(i32)>,
    pad_state: unsafe extern "C" fn(*mut Pad) -> i32,
    draw_rect: unsafe extern "C" fn(f32, f32, f32, f32, u32),
    draw_text: unsafe extern "C" fn(*const c_char, f32, f32, f32, u32, i32),
    notify: unsafe extern "C" fn(*const c_char),
    log_line: unsafe extern "C" fn(*const c_char),
    game_version: unsafe extern "C" fn() -> u32,
    hook_version: unsafe extern "C" fn() -> u32,
    game_base: unsafe extern "C" fn() -> *mut c_void,
    native: (unsafe extern "C" fn(u64), unsafe extern "C" fn(u64), unsafe extern "C" fn() -> *const u64),
    exists: Option<unsafe extern "C" fn(u64) -> i32>,
    /// Since ViceHook 0.9.1: whether the game is visible to the player.
    in_view: Option<unsafe extern "C" fn() -> i32>,
    /// Since ViceHook 0.10.0: a function to run before a reload unloads the plugin.
    pub unload_register: Option<unsafe extern "C" fn(HMODULE, unsafe extern "C" fn())>,
    /// Since ViceHook 0.10.0: a function that hears of each call of the game's own scripts.
    native_watch: Option<unsafe extern "C" fn(u64, Watcher) -> i32>,
}

// SAFETY: plain function addresses and a module handle.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

/// Kept once found. Not found is not kept: VISE hands its ViceHook to a mod only
/// once the mod is loaded (see `lib.rs`, `ViceHookOnLoad`), so a later look may find it.
static API: OnceLock<Api> = OnceLock::new();

/// The exports; `None` without ViceHook or with one too old.
pub(crate) fn api() -> Option<&'static Api> {
    if let Some(api) = API.get() {
        return Some(api);
    }
    let found = (|| {
        // SAFETY: plain lookups; every type below is the one in ViceHook's main.h.
        unsafe {
            let module = GetModuleHandleW(w!("ViceHook.dll"));
            if module.is_null() {
                return None;
            }
            macro_rules! get {
                ($name:literal) => {
                    std::mem::transmute(GetProcAddress(module, concat!($name, "\0").as_ptr())?)
                };
            }
            Some(Api {
                module,
                script_register: get!("scriptRegister"),
                script_unregister: get!("scriptUnregister"),
                script_wait: get!("scriptWait"),
                key_register: get!("keyboardHandlerRegister"),
                key_unregister: get!("keyboardHandlerUnregister"),
                block_input: get!("blockGameInput"),
                block_key: GetProcAddress(module, c"blockGameKey".as_ptr().cast())
                    .map(|f| std::mem::transmute::<_, unsafe extern "C" fn(i32)>(f)),
                pad_state: get!("getPadState"),
                draw_rect: get!("drawRect"),
                draw_text: get!("drawText"),
                notify: get!("showNotification"),
                log_line: get!("logLine"),
                game_version: get!("getGameVersion"),
                hook_version: get!("getHookVersion"),
                game_base: get!("getGameBase"),
                native: (get!("nativeInit"), get!("nativePush64"), get!("nativeCall")),
                exists: GetProcAddress(module, c"nativeExists".as_ptr().cast())
                    .map(|f| std::mem::transmute::<_, unsafe extern "C" fn(u64) -> i32>(f)),
                in_view: GetProcAddress(module, c"gameInView".as_ptr().cast())
                    .map(|f| std::mem::transmute::<_, unsafe extern "C" fn() -> i32>(f)),
                unload_register: GetProcAddress(module, c"unloadHandlerRegister".as_ptr().cast())
                    .map(|f| std::mem::transmute::<_, unsafe extern "C" fn(HMODULE, unsafe extern "C" fn())>(f)),
                native_watch: GetProcAddress(module, c"nativeWatch".as_ptr().cast())
                    .map(|f| std::mem::transmute::<_, unsafe extern "C" fn(u64, Watcher) -> i32>(f)),
            })
        }
    })()?;
    Some(API.get_or_init(|| found))
}

fn c(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

/// Everything below: from the script (or a key handler) only.
impl Api {
    pub fn wait(&self) {
        unsafe { (self.script_wait)(0) }
    }
    pub fn rect(&self, x: f32, y: f32, w: f32, h: f32, rgba: u32) {
        unsafe { (self.draw_rect)(x, y, w, h, rgba) }
    }
    /// `align`: 0 left, 1 centre, 2 right.
    pub fn text(&self, text: &str, x: f32, y: f32, size: f32, rgba: u32, align: i32) {
        unsafe { (self.draw_text)(c(text).as_ptr(), x, y, size, rgba, align) }
    }
    pub fn notify(&self, text: &str) {
        unsafe { (self.notify)(c(text).as_ptr()) }
    }
    pub fn log(&self, text: &str) {
        unsafe { (self.log_line)(c(text).as_ptr()) }
    }
    /// All its pads as one; None when it has none.
    pub fn pad(&self) -> Option<Pad> {
        let mut pad = Pad::default();
        (unsafe { (self.pad_state)(&mut pad) } != 0).then_some(pad)
    }
    /// Keeps the menu's keys and pad buttons from the game this frame.
    pub fn block(&self, keys: &[i32]) {
        unsafe {
            match self.block_key {
                Some(block_key) => {
                    keys.iter().for_each(|&k| block_key(k));
                    (self.block_input)(BLOCK_PAD_NAV);
                }
                None => (self.block_input)(BLOCK_KEYBOARD | BLOCK_PAD_NAV),
            }
        }
    }
    /// Keeps the pad's d-pad, A and B from the game this frame.
    pub fn block_pad(&self) {
        unsafe { (self.block_input)(BLOCK_PAD_NAV) }
    }
    /// Calls a native that only reads. Every value is 8-byte cells; an entity
    /// (the player's ped) is two of them.
    pub fn ask(&self, id: u64, cells: &[u64]) -> [u64; 2] {
        unsafe {
            (self.native.0)(id);
            cells.iter().for_each(|&c| (self.native.1)(c));
            let ret = (self.native.2)();
            if ret.is_null() { [0; 2] } else { [*ret, *ret.add(1)] }
        }
    }
    /// From now on `by` hears of each call that the game's own scripts make to `id`: on their
    /// thread, just after it. From the script only; a reload forgets it. False: it cannot.
    pub(crate) fn watch(&self, id: u64, by: Watcher) -> bool {
        // SAFETY: ViceHook's export, with a function of this module.
        self.native_watch.is_some_and(|f| unsafe { f(id, by) } != 0)
    }
    pub fn has(&self, id: u64) -> bool {
        self.exists.is_none_or(|f| unsafe { f(id) } != 0)
    }
    /// Whether the game is in front (or in plain view); true where ViceHook does not tell.
    pub fn in_view(&self) -> bool {
        self.in_view.is_none_or(|f| unsafe { f() } != 0)
    }
    pub fn game_version(&self) -> u32 {
        unsafe { (self.game_version)() }
    }
    pub fn hook_version(&self) -> u32 {
        unsafe { (self.hook_version)() }
    }
    pub fn game_base(&self) -> usize {
        unsafe { (self.game_base)() as usize }
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::Mutex;

    /// What was drawn: `R x y w h rgba` and `T x y size rgba align text`.
    pub(crate) static DRAWN: Mutex<Vec<String>> = Mutex::new(Vec::new());

    unsafe extern "C" fn rect(x: f32, y: f32, w: f32, h: f32, c: u32) {
        DRAWN.lock().unwrap().push(format!("R 0 {x} {y} {w} {h} {c:08x}"));
    }
    unsafe extern "C" fn text(t: *const c_char, x: f32, y: f32, s: f32, c: u32, a: i32) {
        let t = unsafe { std::ffi::CStr::from_ptr(t) }.to_str().unwrap();
        DRAWN.lock().unwrap().push(format!("T 0 {x} {y} {s} {c:08x} {a} {t}"));
    }
    unsafe extern "C" fn no_pad(_: *mut Pad) -> i32 {
        0
    }
    unsafe extern "C" fn a(_: HMODULE, _: Script) {}
    unsafe extern "C" fn b(_: HMODULE) {}
    unsafe extern "C" fn u(_: u32) {}
    unsafe extern "C" fn k(_: KeyHandler) {}
    unsafe extern "C" fn t(_: *const c_char) {}
    unsafe extern "C" fn v() -> u32 {
        0
    }
    unsafe extern "C" fn p() -> *mut c_void {
        std::ptr::null_mut()
    }

    unsafe extern "C" fn c64(_: u64) {}
    unsafe extern "C" fn none() -> *const u64 {
        std::ptr::null()
    }

    /// A game that answers: what each native says, by its id and what it was given (None: zeros).
    pub(crate) type Says = Box<dyn Fn(u64, &[u64]) -> Option<[u64; 2]> + Send>;
    static GAME: Mutex<Option<Says>> = Mutex::new(None);
    static ASKED: Mutex<(u64, Vec<u64>)> = Mutex::new((0, Vec::new()));

    unsafe extern "C" fn begins(id: u64) {
        *ASKED.lock().unwrap() = (id, Vec::new());
    }
    unsafe extern "C" fn given(cell: u64) {
        ASKED.lock().unwrap().1.push(cell);
    }
    unsafe extern "C" fn says() -> *const u64 {
        static SAID: Mutex<[u64; 2]> = Mutex::new([0; 2]);
        let (id, cells) = ASKED.lock().unwrap().clone();
        let said = GAME.lock().unwrap().as_ref().and_then(|says| says(id, &cells)).unwrap_or([0; 2]);
        let mut to = SAID.lock().unwrap();
        *to = said;
        to.as_ptr()
    }

    pub(crate) fn game(says_what: Says) -> Api {
        *GAME.lock().unwrap() = Some(says_what);
        Api { native: (begins, given, says), ..api() }
    }

    static WATCHER: Mutex<Option<(u64, Watcher)>> = Mutex::new(None);
    unsafe extern "C" fn watched(id: u64, by: Watcher) -> i32 {
        *WATCHER.lock().unwrap() = Some((id, by));
        1
    }
    /// The game's own scripts call `id`.
    pub(crate) fn call(id: u64, cells: &[u64]) {
        if let Some((_, by)) = WATCHER.lock().unwrap().filter(|w| w.0 == id) {
            // SAFETY: as many cells as it is told.
            unsafe { by(id, cells.as_ptr(), cells.len() as i32, std::ptr::null()) };
        }
    }

    pub(crate) fn with_pad(pad_state: unsafe extern "C" fn(*mut Pad) -> i32) -> Api {
        Api { pad_state, ..api() }
    }

    pub(crate) fn api() -> Api {
        Api {
            module: std::ptr::null_mut(),
            script_register: a,
            script_unregister: b,
            script_wait: u,
            key_register: k,
            key_unregister: k,
            block_input: u,
            block_key: None,
            pad_state: no_pad,
            draw_rect: rect,
            draw_text: text,
            notify: t,
            log_line: t,
            game_version: v,
            hook_version: v,
            game_base: p,
            native: (c64, c64, none),
            exists: None,
            in_view: None,
            unload_register: None,
            native_watch: Some(watched),
        }
    }
}
