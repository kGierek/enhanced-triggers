//! Interface to the companion mod Berserk, for the swipes on the touchpad and for its page in the menu (berserk.rs).
//! Berserk creates a page of shared memory named `Local\FireMode.<pid>` (FireMode was the planned name of that mod).
//! The page shows whether Berserk is running and accepts requests for the next or the previous fire rate; its layout is
//! agreed between the two mods. Berserk itself is switched on and off by a key defined in its ini.
//!
//! Berserk may be loaded later than this mod, and may be unloaded and loaded again. As long as no running instance is
//! behind the known page, the page is looked up by its name.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::*};

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Memory::{FILE_MAP_READ, FILE_MAP_WRITE, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;

/// The first number in the page. Berserk writes it when the rest is complete.
const MAGIC: u32 = 0x3144_4D46;
/// Offsets of the counters of requests for the next and for the previous fire rate. Each request adds 1.
const NEXT: usize = 0x08;
const BEFORE: usize = 0x0C;
/// Offset of the time of Berserk's last frame (lower half of the clock, ms); 0: it has been unloaded. The value does
/// not change while the game is paused, as scripts are suspended then, although Berserk is still loaded.
const ALIVE: usize = 0x10;
/// Offsets of the addresses of two functions in this process, one that lists Berserk's options and one that sets one of
/// them (64 bits each, 0: none).
const LENDS: [usize; 2] = [0x28, 0x30];
const SIZE: usize = 4096;
/// After this time without a frame (ms), Berserk counts as not running.
const STILL: u32 = 2000;
/// Interval at which the page is looked up and Berserk's ini is read (ms).
const EVERY: u64 = 2000;

/// Address at which the page is mapped (0: none yet). It stays mapped even after Berserk has been unloaded, as the
/// thread that reads the controller writes to it.
static PAGE: AtomicUsize = AtomicUsize::new(0);
/// Time of the first frame of this mod's script after a pause (lower half of the clock, ms).
static BACK: AtomicU32 = AtomicU32::new(0);

fn cell(page: usize, at: usize) -> &'static AtomicU32 {
    // SAFETY: within the page, which stays mapped, and aligned.
    unsafe { AtomicU32::from_ptr((page + at) as *mut u32) }
}

fn name() -> Vec<u16> {
    // SAFETY: only queries the id of the process.
    format!("Local\\FireMode.{}\0", unsafe { GetCurrentProcessId() }).encode_utf16().collect()
}

/// Whether the mod behind `page` is loaded and running. After a pause, its script may have its first frame slightly
/// later than the script of this mod, so the time since that one counts, too.
fn works(page: usize) -> bool {
    if page == 0 || cell(page, 0).load(Acquire) != MAGIC {
        return false;
    }
    let (alive, back) = (cell(page, ALIVE).load(Relaxed), BACK.load(Relaxed));
    // The clock is read last, so that neither of the two times is later. SAFETY: only reads the clock.
    let now = unsafe { GetTickCount64() } as u32;
    alive != 0 && (crate::paused() || [alive, back].into_iter().any(|at| now.wrapping_sub(at) < STILL))
}

/// The page that has this name at present, if its mod is running.
fn find() -> Option<usize> {
    // SAFETY: a page that is not used is unmapped again, and its address has not been stored anywhere.
    unsafe {
        let map = OpenFileMappingW(FILE_MAP_READ | FILE_MAP_WRITE, 0, name().as_ptr());
        if map.is_null() {
            return None;
        }
        let at = MapViewOfFile(map, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, SIZE);
        // The page stays mapped without this handle. As the handle is closed, the name disappears together with
        // Berserk, and its next instance creates a page of its own.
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

/// Berserk's ini, in the same folder as the one of this mod; and the key defined there that switches berserk on and off
/// (0: none).
static INI: OnceLock<PathBuf> = OnceLock::new();
static SWITCH: AtomicU32 = AtomicU32::new(B);
const B: u32 = 0x42;

/// Sets the folder of the mods.
pub(crate) fn lives_in(dir: &Path) {
    _ = INI.set(dir.join("Berserk.ini"));
}

/// The key defined by `BerserkKey`, read as Berserk does; B if the file does not contain it.
fn switch(ini: &[u8]) -> u32 {
    // Notepad can save the file as UTF-16.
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

/// The key that switches berserk on and off, if the mod is running and has one. Can be called from any thread.
pub(crate) fn key() -> Option<u32> {
    let key = SWITCH.load(Relaxed);
    (key != 0 && runs()).then_some(key)
}

/// Times of the last frame of this mod's script and of the last lookup of the page (ms).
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
        // The ini may be changed while the game is running.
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

/// Called by the script each frame. `swiped`: whether one of the swipes is assigned to Berserk.
pub(crate) fn frame(ms: u64, swiped: bool) {
    static SCRIPT: Mutex<Script> = Mutex::new(Script { frame: 0, looked: 0 });
    SCRIPT.lock().unwrap_or_else(|e| e.into_inner()).step(ms, swiped);
}

/// Whether Berserk is loaded and running.
pub(crate) fn runs() -> bool {
    works(PAGE.load(Acquire))
}

/// The functions that Berserk provides (berserk.rs), while its script is running. They must be queried again before
/// each call and not be stored, as Berserk can be loaded anew at any time.
pub(crate) fn lends() -> Option<[usize; 2]> {
    let page = PAGE.load(Acquire);
    if page == 0 || cell(page, 0).load(Acquire) != MAGIC {
        return None;
    }
    let alive = cell(page, ALIVE).load(Acquire);
    // SAFETY: only reads the clock.
    let now = unsafe { GetTickCount64() } as u32;
    // SAFETY: within the page, which stays mapped, and aligned.
    let lends = LENDS.map(|at| unsafe { AtomicU64::from_ptr((page + at) as *mut u64) }.load(Acquire) as usize);
    (alive != 0 && now.wrapping_sub(alive) < STILL && !lends.contains(&0)).then_some(lends)
}

/// Requests the next or the previous fire rate. Returns whether Berserk is running. Can be called from any thread.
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

    /// The side of Berserk.
    struct Mod {
        map: HANDLE,
        view: MEMORY_MAPPED_VIEW_ADDRESS,
        /// The page existed already, from a previous instance.
        old: bool,
    }

    impl Mod {
        fn comes() -> Self {
            // SAFETY: creates and maps a page of its own.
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
        /// Sets the time of the last frame to `ago` ms ago.
        fn frame(&self, ago: u64) {
            self.cell(ALIVE).store((now() - ago) as u32, Relaxed);
        }
        fn leaves(self) {
            self.cell(ALIVE).store(0, Relaxed);
            // SAFETY: the view and the handle of this instance, which are not used any more.
            unsafe {
                UnmapViewOfFile(self.view);
                CloseHandle(self.map);
            }
        }
    }

    /// Advances the script by `ms`. The clock cannot be changed; instead, the stored times are moved back.
    fn later(s: &mut Script, ms: u64) {
        (s.frame, s.looked) = (s.frame - ms, s.looked - ms);
        BACK.store(BACK.load(Relaxed).wrapping_sub(ms as u32), Relaxed);
    }

    /// Provides a page with these two functions, the last frame being the given number of ms ago. None: Berserk has
    /// been unloaded.
    pub(crate) fn lent(what: Option<(usize, usize, u64)>) {
        static OWN: OnceLock<usize> = OnceLock::new();
        let page = *OWN.get_or_init(|| Box::leak(Box::new([0u64; SIZE / 8])).as_ptr() as usize);
        let (options, choose, ago) = what.unwrap_or((0, 0, 0));
        for (at, is) in LENDS.into_iter().zip([options, choose]) {
            // SAFETY: within the page, and aligned.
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

        // Berserk is loaded later than this mod, and is not ready immediately.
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

        // Berserk stops while the script of this mod continues; then it runs again, with the same page.
        first.frame(3000);
        assert!(!runs() && !rate(true));
        look(&mut s);
        assert!(!runs());
        let known = PAGE.load(Relaxed);
        first.frame(0);
        assert!(runs() && rate(true) && PAGE.load(Relaxed) == known);
        assert_eq!(first.cell(NEXT).load(Relaxed), 43);

        // Berserk is unloaded, and a new instance creates a page of its own: this mod does not keep the name in use.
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

        // The pause menu: neither script has a frame for a minute, and this mod's script has the first one.
        second.frame(60_000);
        assert!(!runs(), "this mod's script runs, only Berserk's has stopped");
        later(&mut s, 60_000);
        s.step(now(), true);
        assert!(runs() && rate(true), "just back from a pause: it is still there");
        let same = PAGE.load(Relaxed);
        // Berserk's own first frame does not follow.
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
