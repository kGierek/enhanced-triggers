//! ViceHook's exports, looked up by name. Those of version 0.3.3 (included in Kerosene) are required; newer ones are
//! used if they exist.

use std::ffi::{CString, c_char, c_void};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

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

/// Parameters: id of the native, its arguments, their number (in cells), and its result.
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
    /// Since ViceHook 0.12.0: the kind of the controller used last.
    pad_kind: Option<unsafe extern "C" fn() -> i32>,
    /// Since ViceHook 0.31.0: withholds single buttons of the controllers from the game.
    hold_pad: Option<unsafe extern "C" fn(HMODULE, *const c_char, u32) -> i32>,
    draw_rect: unsafe extern "C" fn(f32, f32, f32, f32, u32),
    draw_text: unsafe extern "C" fn(*const c_char, f32, f32, f32, u32, i32),
    /// Pictures, if they are supported: the number of a file's picture, and one drawn with its corner, size and opacity.
    create_texture: Option<unsafe extern "C" fn(*const c_char) -> i32>,
    draw_image: Option<unsafe extern "C" fn(i32, f32, f32, f32, f32, f32)>,
    /// Fonts from files, since ViceHook 0.15.0: the number of a file's font (its weight, and whether it is slanted), and text in it.
    create_font: Option<unsafe extern "C" fn(*const c_char, i32, i32) -> i32>,
    draw_text_font: Option<unsafe extern "C" fn(*const c_char, f32, f32, f32, u32, i32, i32)>,
    notify: unsafe extern "C" fn(*const c_char),
    log_line: unsafe extern "C" fn(*const c_char),
    game_version: unsafe extern "C" fn() -> u32,
    hook_version: unsafe extern "C" fn() -> u32,
    game_base: unsafe extern "C" fn() -> *mut c_void,
    native: (unsafe extern "C" fn(u64), unsafe extern "C" fn(u64), unsafe extern "C" fn() -> *const u64),
    exists: Option<unsafe extern "C" fn(u64) -> i32>,
    /// Since ViceHook 0.9.1: whether the player can see the game.
    in_view: Option<unsafe extern "C" fn() -> i32>,
    /// Since ViceHook 0.10.0: registers a function that is called before a reload unloads the plugin.
    pub unload_register: Option<unsafe extern "C" fn(HMODULE, unsafe extern "C" fn())>,
    /// Since ViceHook 0.10.0: registers a function that is called for each call of a native by the game's own scripts.
    native_watch: Option<unsafe extern "C" fn(u64, Watcher) -> i32>,
}

// SAFETY: only function addresses and a module handle.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

/// The exports, once they have been found. A failed lookup is not stored: VISE provides its ViceHook only after it has
/// loaded the mod (`ViceHookOnLoad` in lib.rs), so a later lookup can succeed.
static API: OnceLock<Api> = OnceLock::new();
/// A registration for the calls of a native has taken long ([`slow`]).
static SLOW: AtomicBool = AtomicBool::new(false);

/// Whether each new registration for the calls of a native ([`Api::watch`]) stops the game for a moment: ViceHook hooks the
/// native's function and suspends all threads of the process meanwhile (about 60 ms). VISE does not. Only what the effects
/// need is registered then, not what diagnostic builds log.
pub(crate) fn slow() -> bool {
    SLOW.load(Relaxed)
}

/// The exports. None: there is no ViceHook, or it is too old.
pub(crate) fn api() -> Option<&'static Api> {
    if let Some(api) = API.get() {
        return Some(api);
    }
    let found = (|| {
        // SAFETY: only lookups; each type below is that of ViceHook's main.h.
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
                pad_kind: GetProcAddress(module, c"getPadKind".as_ptr().cast())
                    .map(|f| std::mem::transmute::<_, unsafe extern "C" fn() -> i32>(f)),
                hold_pad: GetProcAddress(module, c"holdGamePad".as_ptr().cast())
                    .map(|f| std::mem::transmute::<_, unsafe extern "C" fn(HMODULE, *const c_char, u32) -> i32>(f)),
                draw_rect: get!("drawRect"),
                draw_text: get!("drawText"),
                create_texture: GetProcAddress(module, c"createTexture".as_ptr().cast())
                    .map(|f| std::mem::transmute::<_, unsafe extern "C" fn(*const c_char) -> i32>(f)),
                draw_image: GetProcAddress(module, c"drawImage".as_ptr().cast())
                    .map(|f| std::mem::transmute::<_, unsafe extern "C" fn(i32, f32, f32, f32, f32, f32)>(f)),
                create_font: GetProcAddress(module, c"createFont".as_ptr().cast())
                    .map(|f| std::mem::transmute::<_, unsafe extern "C" fn(*const c_char, i32, i32) -> i32>(f)),
                draw_text_font: GetProcAddress(module, c"drawTextFont".as_ptr().cast())
                    .map(|f| std::mem::transmute::<_, unsafe extern "C" fn(*const c_char, f32, f32, f32, u32, i32, i32)>(f)),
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

/// Address of the title, if it is mapped and is the build that the mod is made for. Both values are constants of the running
/// game, so this can be called from any thread.
pub(crate) fn title(api: &Api) -> Option<usize> {
    let base = api.game_base();
    (base != 0 && api.game_version() == crate::BUILD).then_some(base)
}

fn c(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

/// To be called only from the script or from a key handler.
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
    /// The same in the font with this number, see [`Self::font`].
    pub fn text_in(&self, font: i32, text: &str, x: f32, y: f32, size: f32, rgba: u32, align: i32) {
        match self.draw_text_font {
            Some(f) => unsafe { f(c(text).as_ptr(), x, y, size, rgba, align, font) },
            None => self.text(text, x, y, size, rgba, align),
        }
    }
    /// Whether text can be drawn in a font from a file.
    pub fn has_fonts(&self) -> bool {
        self.create_font.is_some() && self.draw_text_font.is_some()
    }
    /// The number of the font in the file at `path`; negative: there is none.
    pub fn font(&self, path: &str) -> i32 {
        const REGULAR: i32 = 400;
        self.create_font.map_or(-1, |f| unsafe { f(c(path).as_ptr(), REGULAR, 0) })
    }
    pub fn notify(&self, text: &str) {
        unsafe { (self.notify)(c(text).as_ptr()) }
    }
    pub fn log(&self, text: &str) {
        unsafe { (self.log_line)(c(text).as_ptr()) }
    }
    /// Whether pictures can be drawn.
    pub fn has_images(&self) -> bool {
        self.create_texture.is_some() && self.draw_image.is_some()
    }
    /// The number of the picture in the file at `path`; negative: there is none.
    pub fn texture(&self, path: &str) -> i32 {
        self.create_texture.map_or(-1, |f| unsafe { f(c(path).as_ptr()) })
    }
    /// Draws a picture; position and size in fractions of the window, as in [`Self::rect`].
    pub fn image(&self, texture: i32, x: f32, y: f32, w: f32, h: f32) {
        if let Some(f) = self.draw_image {
            unsafe { f(texture, x, y, w, h, 1.0) }
        }
    }
    /// State of all controllers that ViceHook reads, combined into one. None: there is none.
    pub fn pad(&self) -> Option<Pad> {
        let mut pad = Pad::default();
        (unsafe { (self.pad_state)(&mut pad) } != 0).then_some(pad)
    }
    /// Withholds the menu's keys and controller buttons from the game in this frame.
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
    /// Withholds this key from the game in this frame.
    pub fn block_one(&self, key: i32) {
        unsafe {
            match self.block_key {
                Some(block_key) => block_key(key),
                None => (self.block_input)(BLOCK_KEYBOARD),
            }
        }
    }
    /// Withholds the d-pad, A and B of the controller from the game in this frame.
    pub fn block_pad(&self) {
        unsafe { (self.block_input)(BLOCK_PAD_NAV) }
    }
    /// The kind of the controller used last: 1 Xbox, 2 PlayStation, 3 another one. 0: none yet, or not known to this ViceHook.
    pub fn pad_kind(&self) -> i32 {
        self.pad_kind.map_or(0, |f| unsafe { f() })
    }
    /// Whether single buttons of the controllers can be withheld from the game.
    pub fn holds_pad(&self) -> bool {
        self.hold_pad.is_some()
    }
    /// Withholds these buttons (XInput's bits) of the controllers from the game in this frame, if that is supported.
    pub fn hold_pad(&self, buttons: u32) {
        if let Some(f) = self.hold_pad {
            unsafe { f(crate::MODULE.load(std::sync::atomic::Ordering::Acquire) as HMODULE, c"Enhanced DualSense".as_ptr(), buttons) };
        }
    }
    /// Calls a native that only reads. Arguments and results consist of cells of 8 bytes; an entity, such as the
    /// player's ped, takes two of them.
    pub fn ask(&self, id: u64, cells: &[u64]) -> [u64; 2] {
        if crate::haptics::measure::ON {
            crate::cost::NATIVES.fetch_add(1, Relaxed);
        }
        unsafe {
            (self.native.0)(id);
            cells.iter().for_each(|&c| (self.native.1)(c));
            let ret = (self.native.2)();
            if ret.is_null() { [0; 2] } else { [*ret, *ret.add(1)] }
        }
    }
    /// Registers `by`, which is then called for each call of the native `id` by the game's own scripts: on their
    /// thread, directly after it. A reload removes the registration. To be called only from the script. False: not
    /// supported by this ViceHook.
    pub(crate) fn watch(&self, id: u64, by: Watcher) -> bool {
        const LONG: Duration = Duration::from_millis(10);
        let since = Instant::now();
        // SAFETY: ViceHook's export, with a function of this module.
        let watches = self.native_watch.is_some_and(|f| unsafe { f(id, by) } != 0);
        if since.elapsed() >= LONG {
            SLOW.store(true, Relaxed);
        }
        watches
    }
    /// Whether [`Self::watch`] is supported.
    pub(crate) fn watches(&self) -> bool {
        self.native_watch.is_some()
    }
    pub fn has(&self, id: u64) -> bool {
        self.exists.is_none_or(|f| unsafe { f(id) } != 0)
    }
    /// Whether the game is in front or otherwise visible. Also true if this ViceHook does not provide the information.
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

    /// What has been drawn: `R 0 x y w h rgba`, `T font x y size rgba align text` and `I 0 x y w h opacity file`.
    pub(crate) static DRAWN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    /// The files of the pictures, by their numbers.
    pub(crate) static FILES: Mutex<Vec<String>> = Mutex::new(Vec::new());

    unsafe extern "C" fn texture(path: *const c_char) -> i32 {
        let path = unsafe { std::ffi::CStr::from_ptr(path) }.to_str().unwrap().to_owned();
        assert!(std::path::Path::new(&path).exists(), "{path}");
        let mut files = FILES.lock().unwrap();
        files.push(path);
        files.len() as i32 - 1
    }
    unsafe extern "C" fn image(n: i32, x: f32, y: f32, w: f32, h: f32, o: f32) {
        let file = FILES.lock().unwrap()[n as usize].clone();
        DRAWN.lock().unwrap().push(format!("I 0 {x} {y} {w} {h} {o} {file}"));
    }

    /// The buttons withheld from the game, one entry for each call.
    pub(crate) static HOLDS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    unsafe extern "C" fn kind<const K: i32>() -> i32 {
        K
    }
    unsafe extern "C" fn hold(_: HMODULE, _: *const c_char, buttons: u32) -> i32 {
        HOLDS.lock().unwrap().push(buttons);
        1
    }
    /// The same as a newer version: its controller is of the kind `K`, and single buttons of it can be withheld or not.
    pub(crate) fn newer<const K: i32>(api: Api, holds: bool) -> Api {
        Api { pad_kind: Some(kind::<K>), hold_pad: if holds { Some(hold) } else { None }, ..api }
    }
    /// An older version, which draws no pictures.
    pub(crate) fn without_pictures() -> Api {
        Api { create_texture: None, draw_image: None, create_font: None, draw_text_font: None, ..api() }
    }

    unsafe extern "C" fn rect(x: f32, y: f32, w: f32, h: f32, c: u32) {
        DRAWN.lock().unwrap().push(format!("R 0 {x} {y} {w} {h} {c:08x}"));
    }
    unsafe extern "C" fn text(t: *const c_char, x: f32, y: f32, s: f32, c: u32, a: i32) {
        let t = unsafe { std::ffi::CStr::from_ptr(t) }.to_str().unwrap();
        DRAWN.lock().unwrap().push(format!("T 0 {x} {y} {s} {c:08x} {a} {t}"));
    }
    unsafe extern "C" fn font(path: *const c_char, _: i32, _: i32) -> i32 {
        let path = unsafe { std::ffi::CStr::from_ptr(path) }.to_str().unwrap();
        assert!(std::path::Path::new(path).exists(), "{path}");
        64
    }
    unsafe extern "C" fn text_font(t: *const c_char, x: f32, y: f32, s: f32, c: u32, a: i32, font: i32) {
        let t = unsafe { std::ffi::CStr::from_ptr(t) }.to_str().unwrap();
        DRAWN.lock().unwrap().push(format!("T {font} {x} {y} {s} {c:08x} {a} {t}"));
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

    /// Mock title: the result of each native, by its id and its arguments (None: zeros).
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

    static LACKS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    unsafe extern "C" fn exists(id: u64) -> i32 {
        i32::from(!LACKS.lock().unwrap().contains(&id))
    }
    /// The same mock title without these natives.
    pub(crate) fn lacks(api: Api, ids: &[u64]) -> Api {
        *LACKS.lock().unwrap() = ids.to_vec();
        Api { exists: Some(exists), ..api }
    }

    static WATCHER: Mutex<Option<(u64, Watcher)>> = Mutex::new(None);
    unsafe extern "C" fn watched(id: u64, by: Watcher) -> i32 {
        *WATCHER.lock().unwrap() = Some((id, by));
        1
    }
    /// Simulates a call of `id` by the game's own scripts.
    pub(crate) fn call(id: u64, cells: &[u64]) {
        if let Some((_, by)) = WATCHER.lock().unwrap().filter(|w| w.0 == id) {
            // SAFETY: the number passed is that of the cells.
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
            pad_kind: None,
            hold_pad: None,
            draw_rect: rect,
            draw_text: text,
            create_texture: Some(texture),
            draw_image: Some(image),
            create_font: Some(font),
            draw_text_font: Some(text_font),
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
