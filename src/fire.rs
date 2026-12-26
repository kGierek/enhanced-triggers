//! The companion mod Berserk, for the touchpad swipes. It shares a memory page named `Local\FireMode.<pid>`
//! (the mod's originally planned name), which indicates that it is running and accepts a request for the
//! next fire rate. Berserk itself is switched by a key that its ini defines. Berserk creates the page; its
//! layout is agreed between the two mods. Berserk may load after this mod, or unload and load again (a reload):
//! while no instance is active behind the page known here, a page is looked up by its name.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::*};

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Memory::{FILE_MAP_READ, FILE_MAP_WRITE, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;

/// The first number in it, there once the rest is.
const MAGIC: u32 = 0x3144_4D46;
/// How often the next fire rate was asked for, and the one before: anyone adds one.
const NEXT: usize = 0x08;
const BEFORE: usize = 0x0C;
/// The clock's low half (ms) in the mod's last frame; 0: it has left. It stands still while
/// the game is paused: that holds the scripts, and the mod is still there.
const ALIVE: usize = 0x10;
/// Where in this process its functions are that list its options and choose one (64 bits each, 0: none).
const LENDS: [usize; 2] = [0x28, 0x30];
const SIZE: usize = 4096;
/// After this long without a frame (ms) the mod does nothing any more.
const STILL: u32 = 2000;
/// How often its page is looked for (ms).
const EVERY: u64 = 2000;

/// Where the page is mapped here (0: none yet). It stays mapped for good, also once its mod has
/// left: the pad's thread writes to it.
static PAGE: AtomicUsize = AtomicUsize::new(0);
/// The clock's low half at our script's first frame after a pause.
static BACK: AtomicU32 = AtomicU32::new(0);

fn cell(page: usize, at: usize) -> &'static AtomicU32 {
    // SAFETY: inside the page, which stays mapped, and aligned.
    unsafe { AtomicU32::from_ptr((page + at) as *mut u32) }
}

fn name() -> Vec<u16> {
    // SAFETY: a plain query.
    format!("Local\\FireMode.{}\0", unsafe { GetCurrentProcessId() }).encode_utf16().collect()
}

/// Whether the mod behind `page` is there and at work. After a pause its script has its first
/// frame when ours has, or a moment later: the time counts from there.
fn works(page: usize) -> bool {
    if page == 0 || cell(page, 0).load(Acquire) != MAGIC {
        return false;
    }
    let (alive, back) = (cell(page, ALIVE).load(Relaxed), BACK.load(Relaxed));
    // Only now: neither is later than the clock then.
    // SAFETY: only reads the clock.
    let now = unsafe { GetTickCount64() } as u32;
    alive != 0 && (crate::paused() || [alive, back].into_iter().any(|at| now.wrapping_sub(at) < STILL))
}

/// The page that has the name now, if its mod is at work.
fn find() -> Option<usize> {
    // SAFETY: plain calls; a page that is not taken is known to nobody and goes again.
    unsafe {
        let map = OpenFileMappingW(FILE_MAP_READ | FILE_MAP_WRITE, 0, name().as_ptr());
        if map.is_null() {
            return None;
        }
        let at = MapViewOfFile(map, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, SIZE);
        // The page is there without it, and its name goes with its mod: the next copy makes its own.
        CloseHandle(map);
        let page = at.Value as usize;
        if works(page) {
            return Some(page);
        }
        if page != 0 {
            UnmapViewOfFile(at);
        }
        None
    }
}

/// Its ini, beside ours; and the key there that switches berserk on and off (0: none).
static INI: OnceLock<PathBuf> = OnceLock::new();
static SWITCH: AtomicU32 = AtomicU32::new(B);
const B: u32 = 0x42;

/// Where the mods are.
pub(crate) fn lives_in(dir: &Path) {
    _ = INI.set(dir.join("Berserk.ini"));
}

/// `BerserkKey` as it reads it; B where the file does not say.
fn switch(ini: &[u8]) -> u32 {
    // Notepad may have saved it as UTF-16.
    let text = match ini {
        [0xFF, 0xFE, rest @ ..] => String::from_utf16_lossy(&rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        _ => String::from_utf8_lossy(ini).into_owned(),
    };
    let of = |line: &str| {
        let (key, value) = line.split(';').next()?.split_once('=')?;
        key.trim().eq_ignore_ascii_case("BerserkKey").then(|| value.trim().to_owned())
    };
    match text.lines().filter_map(of).next_back() {
        Some(key) if ["off", "0", "none", "no"].iter().any(|n| key.eq_ignore_ascii_case(n)) => 0,
        Some(key) => crate::inputs::code_of(&key).unwrap_or(B),
        None => B,
    }
}

/// The key that switches berserk on and off, where the mod is there and has one. From any thread.
pub(crate) fn key() -> Option<u32> {
    let key = SWITCH.load(Relaxed);
    (key != 0 && runs()).then_some(key)
}

/// When the script had its last frame, and when it last looked for the page (ms).
struct Script {
    frame: u64,
    looked: u64,
}

impl Script {
    fn step(&mut self, ms: u64, swiped: bool) {
        if ms.saturating_sub(std::mem::replace(&mut self.frame, ms)) > crate::PAUSE {
            BACK.store(ms as u32, Relaxed);
        }
        if ms.saturating_sub(self.looked) < EVERY {
            return;
        }
        self.looked = ms;
        // The ini setting may be changed while the game is running.
        if swiped && let Some(ini) = INI.get().and_then(|path| std::fs::read(path).ok()) {
            SWITCH.store(switch(&ini), Relaxed);
        }
        if runs() {
            return;
        }
        if let Some(page) = find() {
            PAGE.store(page, Release);
            tracing::info!("berserk: that mod is in the game");
        }
    }
}

/// From the script, each frame; `swiped`: a swipe is for that mod.
pub(crate) fn frame(ms: u64, swiped: bool) {
    static SCRIPT: Mutex<Script> = Mutex::new(Script { frame: 0, looked: 0 });
    SCRIPT.lock().unwrap_or_else(|e| e.into_inner()).step(ms, swiped);
}

/// Whether the mod is there and at work.
pub(crate) fn runs() -> bool {
    works(PAGE.load(Acquire))
}

/// The functions it lends (berserk.rs), while its script goes on: asked before each call and never kept, as that mod can
/// be loaded anew at any time.
pub(crate) fn lends() -> Option<[usize; 2]> {
    let page = PAGE.load(Acquire);
    if page == 0 || cell(page, 0).load(Acquire) != MAGIC {
        return None;
    }
    let alive = cell(page, ALIVE).load(Acquire);
    // SAFETY: only reads the clock.
    let now = unsafe { GetTickCount64() } as u32;
    // SAFETY: inside the page, which stays mapped, and aligned.
    let lends = LENDS.map(|at| unsafe { AtomicU64::from_ptr((page + at) as *mut u64) }.load(Acquire) as usize);
    (alive != 0 && now.wrapping_sub(alive) < STILL && !lends.contains(&0)).then_some(lends)
}

/// Asks for the next fire rate, or the one before; whether anyone is there to do it. From any thread.
pub(crate) fn rate(next: bool) -> bool {
    let page = PAGE.load(Acquire);
    works(page) && {
        cell(page, if next { NEXT } else { BEFORE }).fetch_add(1, AcqRel);
        true
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Memory::{CreateFileMappingW, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE};

    fn now() -> u64 {
        // SAFETY: only reads the clock.
        unsafe { GetTickCount64() }
    }

    /// The other mod's side.
    struct Mod {
        map: HANDLE,
        view: MEMORY_MAPPED_VIEW_ADDRESS,
        /// Its page was there already, from a copy before it.
        old: bool,
    }

    impl Mod {
        fn comes() -> Self {
            // SAFETY: plain calls.
            unsafe {
                let map = CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, 0, SIZE as u32, name().as_ptr());
                let old = GetLastError() == ERROR_ALREADY_EXISTS;
                assert!(!map.is_null());
                Self { map, view: MapViewOfFile(map, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, SIZE), old }
            }
        }
        fn cell(&self, at: usize) -> &'static AtomicU32 {
            cell(self.view.Value as usize, at)
        }
        /// Its last frame was `ago` ms ago.
        fn frame(&self, ago: u64) {
            self.cell(ALIVE).store((now() - ago) as u32, Relaxed);
        }
        fn leaves(self) {
            self.cell(ALIVE).store(0, Relaxed);
            // SAFETY: its own, used nowhere any more.
            unsafe {
                UnmapViewOfFile(self.view);
                CloseHandle(self.map);
            }
        }
    }

    /// Our script, `ms` after what it did last: only its own state is made older, not the clock.
    fn later(s: &mut Script, ms: u64) {
        (s.frame, s.looked) = (s.frame - ms, s.looked - ms);
        BACK.store(BACK.load(Relaxed).wrapping_sub(ms as u32), Relaxed);
    }

    /// Its page as it is with these two functions lent, and its last frame so many ms ago; None: it has left.
    pub(crate) fn lent(what: Option<(usize, usize, u64)>) {
        static OWN: OnceLock<usize> = OnceLock::new();
        let page = *OWN.get_or_init(|| Box::leak(Box::new([0u64; SIZE / 8])).as_ptr() as usize);
        let (options, choose, ago) = what.unwrap_or((0, 0, 0));
        for (at, is) in LENDS.into_iter().zip([options, choose]) {
            // SAFETY: inside the page, and aligned.
            unsafe { AtomicU64::from_ptr((page + at) as *mut u64) }.store(is as u64, Relaxed);
        }
        cell(page, 0).store(MAGIC, Relaxed);
        cell(page, ALIVE).store(if what.is_some() { ((now() - ago) as u32).max(1) } else { 0 }, Relaxed);
        PAGE.store(if what.is_some() { page } else { 0 }, Release);
    }

    #[test]
    fn its_key_is_the_one_in_its_ini() {
        let of = |ini: &str| switch(ini.as_bytes());
        assert_eq!([of(""), of("[Berserk]\r\nBerserk = on\r\nBerserkKey = B\r\n"), of("BerserkKey=F8 ; mine"), of("berserkkey = Num 3"), of("BerserkKey = 0xDC"), of("BerserkKey = off"), of("; BerserkKey = K"), of("BerserkKey = what")], [B, B, 0x77, 0x63, 0xDC, 0, B, B]);
        let wide: Vec<u8> = [0xFF, 0xFE].into_iter().chain("BerserkKey = K\r\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(switch(&wide), 0x4B);
    }

    #[test]
    fn it_is_asked_only_while_it_runs_and_found_again_when_it_comes_back() {
        PAGE.store(0, Relaxed);
        let mut s = Script { frame: now(), looked: 0 };
        BACK.store((now() - 60_000) as u32, Relaxed);
        s.step(now(), false);
        assert!(s.looked != 0 && !runs() && !rate(true), "nobody there");

        // It comes later than this one, and is not ready at once.
        let first = Mod::comes();
        first.cell(NEXT).store(41, Relaxed);
        first.frame(0);
        later(&mut s, 300);
        s.step(now(), true);
        assert_eq!(PAGE.load(Relaxed), 0, "looked just now");
        let look = |s: &mut Script| {
            for _ in 0..7 {
                later(s, 300);
                s.step(now(), true);
            }
        };
        look(&mut s);
        assert_eq!(PAGE.load(Relaxed), 0, "not ready yet");
        first.cell(0).store(MAGIC, Release);
        first.frame(0);
        look(&mut s);
        assert!(runs() && rate(true) && rate(false) && rate(false));
        assert_eq!([NEXT, BEFORE].map(|at| first.cell(at).load(Relaxed)), [42, 2]);

        // It does nothing any more while our script goes on; then it does again, on the same page.
        first.frame(3000);
        assert!(!runs() && !rate(true));
        look(&mut s);
        assert!(!runs());
        let known = PAGE.load(Relaxed);
        first.frame(0);
        assert!(runs() && rate(true) && PAGE.load(Relaxed) == known);
        assert_eq!(first.cell(NEXT).load(Relaxed), 43);

        // It leaves, and a newer copy makes a page of its own: the name is not held here.
        first.leaves();
        assert!(!runs() && !rate(true));
        look(&mut s);
        assert!(!runs());
        let second = Mod::comes();
        assert!(!second.old, "the name was free");
        second.frame(0);
        second.cell(0).store(MAGIC, Release);
        look(&mut s);
        assert!(runs() && rate(true) && PAGE.load(Relaxed) != known);
        assert_eq!((second.cell(NEXT).load(Relaxed), cell(known, NEXT).load(Relaxed)), (1, 43), "only the new one is asked");

        // The pause menu: neither script has a frame for a minute, and ours has the first one.
        second.frame(60_000);
        assert!(!runs(), "our script went on: it stands still by itself");
        later(&mut s, 60_000);
        s.step(now(), true);
        assert!(runs() && rate(true), "just back from a pause: it is still there");
        let same = PAGE.load(Relaxed);
        // Its own first frame never comes.
        for _ in 0..8 {
            later(&mut s, 300);
            s.step(now(), true);
        }
        assert!(!runs() && !rate(true));
        second.frame(0);
        assert!(runs() && PAGE.load(Relaxed) == same);

        second.leaves();
        PAGE.store(0, Relaxed);
        BACK.store(0, Relaxed);
    }
}
