//! Hooks and patches in the running title and in the program's imports, and reads of memory that may not be mapped.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::*};

use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_GUARD, PAGE_NOACCESS, PAGE_READWRITE, VirtualProtect, VirtualQuery,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
use windows_sys::Win32::System::ProcessStatus::K32EnumProcessModules;
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::core::w;

/// Reads the plain data at `at`. Memory that is not mapped results in None, not in a fault. Querying its region first
/// (VirtualQuery) takes 1.5 to 5 ms per call on some layers; this read costs only a copy.
pub(crate) fn peek<T: Copy>(at: usize) -> Option<T> {
    if at <= 0xFFFF {
        return None;
    }
    crate::cost::CHECKS.fetch_add(1, Relaxed);
    let _timed = crate::cost::Timed::start(crate::cost::Site::Check);
    let mut to = std::mem::MaybeUninit::<T>::uninit();
    let mut got = 0;
    // SAFETY: this process's own memory, copied into a value of that size; Windows checks the source, and the copy
    // fails where it is not readable.
    let ok = unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory(
            GetCurrentProcess(),
            at as *const c_void,
            to.as_mut_ptr().cast(),
            size_of::<T>(),
            &mut got,
        )
    };
    // SAFETY: completely filled, and T is plain data.
    (ok != 0 && got == size_of::<T>()).then(|| unsafe { to.assume_init() })
}

/// Whether the title's function at `at` begins with `code`; `ends`: where the instructions in it end, ascending. A layer
/// may have hooked the function: a jump then takes the place of its first instructions, up to one of these ends, and only
/// the bytes after them are compared. A hooked function is called like any other.
pub(crate) fn starts<const N: usize>(at: usize, code: &[u8; N], ends: &[usize]) -> bool {
    let Some(is) = peek::<[u8; N]>(at) else { return false };
    let hooked = || jump(&is).and_then(|long| ends.iter().find(|&&end| end >= long)).is_some_and(|&end| end < N && is[end..] == code[end..]);
    is == *code || hooked()
}

/// Length of the jump that `code` begins with, in the usual forms of a hook: relative; through an address that follows
/// it, or through one elsewhere; and through a register.
fn jump(code: &[u8]) -> Option<usize> {
    match code {
        [0xE9, ..] => Some(5),
        [0xFF, 0x25, 0, 0, 0, 0, ..] => Some(14),
        [0xFF, 0x25, ..] => Some(6),
        [0x48, 0xB8, _, _, _, _, _, _, _, _, 0xFF, 0xE0, ..] => Some(12),
        _ => None,
    }
}

/// Whether `len` bytes at `addr` are readable. They must lie within one region.
pub(crate) fn readable(addr: usize, len: usize) -> bool {
    addr.checked_add(len).is_some_and(|end| region(addr).is_some_and(|(_, hi)| end <= hi))
}

/// How long the result of a memory region query stays valid (ms). On some layers a query takes about 1.5 ms, and on
/// foot three of them per frame about 5 ms; a region is therefore queried again only after this time. The title's heaps
/// and image stay mapped far longer.
const KNOWN_MS: u64 = 1000;

thread_local! {
    /// Regions that this thread has recently found readable: `[start, end)`, and when (ms).
    static KNOWN: std::cell::Cell<[(usize, usize, u64); 8]> = const { std::cell::Cell::new([(0, 0, 0); 8]) };
    static NEXT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The region around `addr`, as `[start, end)`, if it is committed and accessible.
pub(crate) fn region(addr: usize) -> Option<(usize, usize)> {
    // SAFETY: only reads the clock.
    let ms = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    let known = KNOWN.get();
    if let Some(&(lo, hi, _)) = known.iter().find(|&&(lo, hi, at)| lo <= addr && addr < hi && ms.wrapping_sub(at) < KNOWN_MS) {
        return Some((lo, hi));
    }
    crate::cost::CHECKS.fetch_add(1, Relaxed);
    let timed = crate::cost::Timed::start(crate::cost::Site::Check);
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: only a query, into a structure of the stated size.
    let got = unsafe { VirtualQuery(addr as *const c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
    drop(timed);
    let found = (got != 0 && info.State == MEM_COMMIT && info.Protect & (PAGE_NOACCESS | PAGE_GUARD) == 0)
        .then(|| (info.BaseAddress as usize, info.BaseAddress as usize + info.RegionSize))?;
    let mut known = known;
    let next = NEXT.get();
    known[next % known.len()] = (found.0, found.1, ms);
    KNOWN.set(known);
    NEXT.set(next.wrapping_add(1));
    Some(found)
}

/// Size of the mapped image at `base`, from its header; 0: no image.
pub(crate) fn image_size(base: usize) -> usize {
    // SAFETY: each address is checked for readability first.
    unsafe {
        if !readable(base, 0x40) || *(base as *const u16) != 0x5A4D {
            return 0;
        }
        let nt = base + *((base + 0x3C) as *const u32) as usize;
        if !readable(nt, 0x54) || *(nt as *const u32) != 0x4550 {
            return 0;
        }
        *((nt + 0x50) as *const u32) as usize
    }
}

/// A change made by this module, kept so that [`undo`] can reverse it while the game continues to run.
enum Change {
    /// A function slot: its address, the address written by this module, and the previous one.
    Slot { at: usize, ours: usize, was: usize },
    /// Code: its address, the title's bytes, and the bytes written by this module.
    Code { at: usize, old: Vec<u8>, new: Vec<u8> },
}

static CHANGES: Mutex<Vec<Change>> = Mutex::new(Vec::new());

fn note(change: Change) {
    CHANGES.lock().unwrap_or_else(|e| e.into_inner()).push(change);
}

/// Reverses the changes of this module, the newest first. False: another mod has changed one of these places since
/// then, for example with a hook of its own, and that place is left as it is; or the list of changes is in use, and
/// nothing is reversed.
///
/// # Safety
///
/// No other thread changes code or slots through this module at the same time.
pub(crate) unsafe fn undo() -> bool {
    let Ok(mut changes) = CHANGES.try_lock() else { return false };
    let mut clean = true;
    while let Some(change) = changes.pop() {
        clean &= match change {
            // SAFETY: a slot that this module has written.
            Change::Slot { at, ours, was } => unsafe { put(at, ours, was) },
            // SAFETY: code that this module has written, the same instruction.
            Change::Code { at, old, new } => unsafe { swap(at, &new, &old) }.is_ok(),
        };
    }
    clean
}

/// Puts into `bytes`, which were read at `at`, what was there before this module changed the code.
pub(crate) fn before_ours(at: usize, bytes: &mut [u8]) {
    restore(&CHANGES.lock().unwrap_or_else(|e| e.into_inner()), at, bytes);
}

fn restore(changes: &[Change], at: usize, bytes: &mut [u8]) {
    // The newest first, as in `undo`.
    for change in changes.iter().rev() {
        let Change::Code { at: ours, old, .. } = change else { continue };
        for (i, &was) in old.iter().enumerate() {
            if let Some(to) = (ours + i).checked_sub(at).and_then(|k| bytes.get_mut(k)) {
                *to = was;
            }
        }
    }
}

/// Replaces `old` at `at` by `new` in a single store and records the change for [`undo`].
///
/// # Safety
///
/// `at` is mapped code, and `old` and `new` are the bytes of the same complete instruction.
pub(crate) unsafe fn patch(at: usize, old: &[u8], new: &[u8]) -> Result<(), String> {
    unsafe { swap(at, old, new) }?;
    note(Change::Code { at, old: old.to_vec(), new: new.to_vec() });
    Ok(())
}

/// Replaces `old` at `at` by `new` in a single store, as another thread may execute this code at the same time.
///
/// # Safety
///
/// `at` is mapped code, and `old` and `new` are the bytes of the same complete instruction.
unsafe fn swap(at: usize, old: &[u8], new: &[u8]) -> Result<(), String> {
    // The aligned 8 bytes that contain it: the processor writes these as a unit.
    let word = at & !7;
    let shift = at - word;
    if old.is_empty() || old.len() != new.len() || shift + old.len() > 8 {
        return Err("the bytes do not fit one store".to_owned());
    }
    // SAFETY: mapped, as required of the caller; made writable, and afterwards given its previous protection again.
    unsafe {
        let mut was = 0;
        if VirtualProtect(word as *const c_void, 8, PAGE_EXECUTE_READWRITE, &mut was) == 0 {
            return Err("the code cannot be made writable".to_owned());
        }
        let cell = std::sync::atomic::AtomicU64::from_ptr(word as *mut u64);
        let mut bytes = cell.load(std::sync::atomic::Ordering::Acquire).to_ne_bytes();
        let same = bytes[shift..shift + old.len()] == *old;
        if same {
            bytes[shift..shift + new.len()].copy_from_slice(new);
            cell.store(u64::from_ne_bytes(bytes), std::sync::atomic::Ordering::Release);
        }
        let mut now = 0;
        VirtualProtect(word as *const c_void, 8, was, &mut now);
        FlushInstructionCache(GetCurrentProcess(), word as *const c_void, 8);
        if same { Ok(()) } else { Err("other code there".to_owned()) }
    }
}

/// Address of the slot in the image at `base` that holds the import `name`, from any DLL.
///
/// # Safety
///
/// `base` is a loaded image.
pub(crate) unsafe fn import(base: usize, name: &[u8]) -> Option<usize> {
    let u32_at = |a: usize| unsafe { (a as *const u32).read_unaligned() } as usize;
    if image_size(base) == 0 {
        return None;
    }
    let nt = base + u32_at(base + 0x3C);
    let directory = u32_at(nt + 24 + 120);
    if directory == 0 {
        return None;
    }
    let mut entry = base + directory;
    while u32_at(entry + 12) != 0 {
        let (names, slots) = (u32_at(entry), u32_at(entry + 16));
        let mut i = 0;
        while names != 0 {
            let thunk = unsafe { ((base + names + i * 8) as *const u64).read_unaligned() };
            if thunk == 0 {
                break;
            }
            if thunk >> 63 == 0 {
                let text = base + thunk as usize + 2;
                let same = name.iter().chain(&[0]).enumerate().all(|(k, &c)| unsafe { *((text + k) as *const u8) } == c);
                if same {
                    return Some(base + slots + i * 8);
                }
            }
            i += 1;
        }
        entry += 20;
    }
    None
}

/// Whether this thread holds the loader lock, as in the `DllMain` of a library. If so, it must not wait for another
/// thread, which may need that lock to proceed.
pub(crate) fn locked() -> bool {
    let block: usize;
    // SAFETY: in a 64-bit program, each thread has the address of the process environment block there.
    unsafe { std::arch::asm!("mov {}, gs:[0x60]", out(reg) block, options(nostack, readonly, preserves_flags)) };
    // That block points to the loader lock, a critical section, which contains the id of the owning thread (0: none).
    let owner = peek::<usize>(block + 0x110).and_then(|lock| peek::<usize>(lock + 0x10));
    // SAFETY: only queries the id of the current thread.
    owner == Some(unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() } as usize)
}

/// The running program.
pub(crate) fn program() -> usize {
    // SAFETY: only looks up a loaded module.
    unsafe { GetModuleHandleW(std::ptr::null()) as usize }
}

/// Whether the running program is the title itself, as in a layer's native build: a library then does the layer's work.
/// Known once the title is mapped.
pub(crate) fn native() -> bool {
    crate::vh::api().is_some_and(|api| api.game_base() == program())
}

/// The libraries of the native builds that are known.
const LIBRARIES: [windows_sys::core::PCWSTR; 4] = [w!("larp_runtime.dll"), w!("tequila_native.dll"), w!("darner_native.dll"), w!("suspect_native.dll")];

/// The one of them that is loaded, from whichever folder.
fn library() -> Option<usize> {
    // SAFETY: only looks up loaded modules.
    LIBRARIES.iter().map(|&name| unsafe { GetModuleHandleW(name) } as usize).find(|&m| m != 0)
}

/// Its file name.
pub(crate) fn library_name() -> Option<String> {
    library().and_then(file)
}

/// The modules that may communicate with the controller: the program; SDL, which some layers use; and a library of the
/// layer, on layers where the program is only the title. 0: not present, or it does not communicate with it.
pub(crate) fn talkers() -> [usize; 3] {
    static ALL: std::sync::OnceLock<[usize; 3]> = std::sync::OnceLock::new();
    *ALL.get_or_init(|| {
        // SAFETY: only looks up a loaded module.
        let (exe, sdl) = (program(), unsafe { GetModuleHandleW(w!("SDL3.dll")) } as usize);
        // SAFETY: a loaded image.
        let imports = |m: usize, names: &[&[u8]]| names.iter().all(|name| unsafe { import(m, name) }.is_some());
        let own = library().filter(|&m| imports(m, &[b"WriteFile", b"ReadFile"])).or_else(|| {
            let beside = path(exe).and_then(|p| p.parent().map(std::path::Path::to_path_buf));
            loaded().into_iter().find(|&m| {
                m != exe && m != sdl && path(m).is_some_and(|p| p.parent().map(std::path::Path::to_path_buf) == beside && layers(&p))
                    && imports(m, &[b"HidD_GetAttributes", b"WriteFile", b"ReadFile"])
            })
        });
        if let Some(name) = own.and_then(file) {
            tracing::info!("pad: the layer's own {name} talks to it");
        }
        let all = talk([exe, sdl, own.unwrap_or(0)], native());
        if all[0] != 0 && native() {
            tracing::warn!("pad: a native build, and no library is known that talks to it: the triggers may not change");
        }
        all
    })
}

/// In a native build the program is the title. It imports the same functions, but only for its files, so it is left out if
/// there is another module.
fn talk(all @ [_, sdl, own]: [usize; 3], native: bool) -> [usize; 3] {
    if native && (sdl != 0 || own != 0) { [0, sdl, own] } else { all }
}

/// All loaded modules.
fn loaded() -> Vec<usize> {
    let mut all = [std::ptr::null_mut(); 1024];
    let mut got = 0;
    // SAFETY: at most as many handles as there is room for.
    unsafe { K32EnumProcessModules(GetCurrentProcess(), all.as_mut_ptr(), size_of_val(&all) as u32, &mut got) };
    all[..(got as usize / size_of_val(&all[0])).min(all.len())].iter().map(|m| *m as usize).collect()
}

/// Whether a library with this name may belong to the layer. Mod loaders and mods are excluded, as they may read the
/// controller themselves.
fn layers(path: &std::path::Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    name.ends_with(".dll") && !["vice", "vise", "xinput", "dinput", "sdl"].iter().any(|theirs| name.starts_with(theirs))
}

fn path(module: usize) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut to = [0u16; 2048];
    // SAFETY: writes no more characters than there is room for.
    let n = unsafe { GetModuleFileNameW(module as _, to.as_mut_ptr(), to.len() as u32) } as usize;
    (module != 0 && n != 0 && n < to.len()).then(|| std::ffi::OsString::from_wide(&to[..n]).into())
}

/// The file name of a module.
fn file(module: usize) -> Option<String> {
    path(module)?.file_name().map(|name| name.to_string_lossy().into_owned())
}

/// Points `slot` to `to`, stores the previous address in `original`, and records the change for [`undo`].
///
/// # Safety
///
/// `slot` is an import slot; `to` has the signature of the function and stays loaded as long as the slot points to it.
pub(crate) unsafe fn redirect(slot: usize, to: usize, original: &AtomicUsize) -> bool {
    unsafe {
        let mut was = 0;
        if VirtualProtect(slot as *const c_void, 8, PAGE_READWRITE, &mut was) == 0 {
            return false;
        }
        let cell = AtomicUsize::from_ptr(slot as *mut usize);
        let held = cell.load(Acquire);
        original.store(held, Release);
        cell.store(to, Release);
        let mut now = 0;
        VirtualProtect(slot as *const c_void, 8, was, &mut now);
        note(Change::Slot { at: slot, ours: to, was: held });
    }
    true
}

/// Restores `was` in `slot` if it still contains `ours`.
///
/// # Safety
///
/// `slot` is a function slot that this module has written.
unsafe fn put(slot: usize, ours: usize, was: usize) -> bool {
    unsafe {
        let mut old = 0;
        if VirtualProtect(slot as *const c_void, 8, PAGE_READWRITE, &mut old) == 0 {
            return false;
        }
        let back = AtomicUsize::from_ptr(slot as *mut usize).compare_exchange(ours, was, AcqRel, Acquire).is_ok();
        let mut now = 0;
        VirtualProtect(slot as *const c_void, 8, old, &mut now);
        back
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_changed_goes_back_unless_changed_again() {
        // A slot and a call instruction: both are changed, then restored.
        let slot: &'static mut usize = Box::leak(Box::new(0x1111));
        let at = slot as *mut usize as usize;
        let code: &'static mut u64 = Box::leak(Box::new(u64::from_le_bytes([0xE8, 1, 2, 3, 4, 0x90, 0x90, 0x90])));
        let code_at = code as *mut u64 as usize;
        static WAS: AtomicUsize = AtomicUsize::new(0);
        unsafe {
            assert!(redirect(at, 0x2222, &WAS));
            patch(code_at, &[0xE8, 1, 2, 3, 4], &[0xE8, 9, 9, 9, 9]).unwrap();
            assert_eq!((*(at as *const usize), WAS.load(Acquire)), (0x2222, 0x1111));
            assert_eq!(*(code_at as *const [u8; 5]), [0xE8, 9, 9, 9, 9]);
            assert!(undo());
            assert_eq!(*(at as *const usize), 0x1111);
            assert_eq!(*(code_at as *const [u8; 8]), [0xE8, 1, 2, 3, 4, 0x90, 0x90, 0x90]);
            // A hook that another mod has placed over this one stays, and `undo` returns false.
            assert!(redirect(at, 0x2222, &WAS));
            *(at as *mut usize) = 0x3333;
            assert!(!undo());
            assert_eq!(*(at as *const usize), 0x3333);
            assert!(undo(), "nothing left to put back");
        }
    }
}

#[cfg(test)]
mod native_tests {
    use super::*;

    /// A made-up function: mov eax, ecx; add eax, x; cmp eax, y; je; xor eax, eax.
    const CODE: [u8; 16] = [0x8B, 0xC1, 0x05, 1, 2, 3, 4, 0x3D, 5, 6, 7, 8, 0x74, 9, 0x33, 0xC0];
    const ENDS: [usize; 4] = [2, 7, 12, 14];

    /// That function with `with` in place of its first bytes.
    fn begins(with: &[u8]) -> bool {
        let mut code = Box::new(CODE);
        code[..with.len()].copy_from_slice(with);
        starts(code.as_ptr() as usize, &CODE, &ENDS)
    }

    #[test]
    fn a_function_is_known_behind_a_hook() {
        assert!(begins(&[]));
        // A relative jump, with and without filling up to the end of the replaced instructions.
        assert!(begins(&[0xE9, 1, 2, 3, 4]) && begins(&[0xE9, 1, 2, 3, 4, 0x90, 0x90]) && begins(&[0xE9, 1, 2, 3, 4, 0xCC, 0xCC]));
        // Through an address elsewhere, behind the jump, and in rax.
        assert!(begins(&[0xFF, 0x25, 1, 2, 3, 4, 0x90]));
        assert!(begins(&[0xFF, 0x25, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]));
        assert!(begins(&[0x48, 0xB8, 1, 2, 3, 4, 5, 6, 7, 8, 0xFF, 0xE0]));
    }

    #[test]
    fn other_code_is_not_that_function() {
        assert!(!begins(&[0x8B, 0xC2]) && !begins(&[0xE8, 1, 2, 3, 4]) && !begins(&[0xEB, 5]));
        // A jump, but other code behind the replaced instructions; and one that leaves nothing to compare.
        assert!(!begins(&[0xE9, 1, 2, 3, 4, 0x90, 0x90, 0x3C]));
        assert!(!starts([0xFFu8, 0x25, 0, 0, 0, 0, 1, 2].as_ptr() as usize, &[0x8B, 0xC1, 0x05, 1, 2, 3, 4, 0x3D], &[2, 7]));
        assert!(!starts(0x10, &CODE, &ENDS), "nothing is mapped there");
    }

    #[test]
    fn code_is_shown_without_the_changes_of_this_module() {
        let code = |at: usize, old: &[u8]| Change::Code { at, old: old.to_vec(), new: vec![0; old.len()] };
        let changes = [code(103, &[1, 2]), Change::Slot { at: 100, ours: 5, was: 6 }, code(103, &[7, 8]), code(98, &[3, 4, 5]), code(109, &[9, 9])];
        let mut bytes = [0xEE; 10];
        restore(&changes, 100, &mut bytes);
        assert_eq!(bytes, [5, 0xEE, 0xEE, 1, 2, 0xEE, 0xEE, 0xEE, 0xEE, 9], "the first change of a place had the original");
    }

    #[test]
    fn the_title_is_excluded_where_a_library_accesses_the_controller() {
        assert_eq!((talk([1, 0, 3], true), talk([1, 2, 0], true), talk([1, 2, 3], true)), ([0, 0, 3], [0, 2, 0], [0, 2, 3]));
        assert_eq!(talk([1, 0, 0], true), [1, 0, 0], "the last resort");
        assert_eq!(talk([1, 2, 3], false), [1, 2, 3], "a layer that is the program itself");
    }
}

#[cfg(test)]
mod lock_tests {
    #[test]
    fn the_holder_of_the_loader_lock_is_detected() {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        type Lock = unsafe extern "system" fn(u32, *mut u32, *mut usize) -> i32;
        type Unlock = unsafe extern "system" fn(u32, usize) -> i32;
        // A second thread, started in advance: no thread can start while the lock is held.
        let ((ask, asked), (tell, told)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel());
        let other = std::thread::spawn(move || asked.iter().for_each(|()| tell.send(super::locked()).unwrap()));
        let the_other = || {
            ask.send(()).unwrap();
            told.recv().unwrap()
        };
        assert_eq!((super::locked(), the_other()), (false, false));
        // SAFETY: a matching pair of ntdll's functions; the lock is taken and released on this thread.
        unsafe {
            let ntdll = GetModuleHandleW(windows_sys::core::w!("ntdll.dll"));
            let find = |name: &std::ffi::CStr| GetProcAddress(ntdll, name.as_ptr().cast()).unwrap() as *const ();
            let lock = std::mem::transmute::<*const (), Lock>(find(c"LdrLockLoaderLock"));
            let unlock = std::mem::transmute::<*const (), Unlock>(find(c"LdrUnlockLoaderLock"));
            let mut cookie = 0;
            assert_eq!(lock(0, std::ptr::null_mut(), &mut cookie), 0);
            let held = (super::locked(), the_other());
            assert_eq!(unlock(0, cookie), 0);
            assert_eq!((held, super::locked()), ((true, false), false));
        }
        drop(ask);
        other.join().unwrap();
    }
}

#[cfg(test)]
mod known_tests {
    use super::*;

    #[test]
    fn a_region_asked_about_is_known_for_a_while() {
        let data = Box::new([7u8; 64]);
        let at = data.as_ptr() as usize;
        let before = crate::cost::CHECKS.load(Relaxed);
        assert!(readable(at, 64) && readable(at + 8, 8));
        let (lo, hi) = region(at).unwrap();
        assert!(lo <= at && at + 64 <= hi);
        // A single query for all three.
        assert_eq!(crate::cost::CHECKS.load(Relaxed) - before, 1);
        assert!(!readable(0x10, 8) && !readable(usize::MAX - 2, 8));
    }
}

#[cfg(test)]
mod peek_tests {
    use super::*;

    #[test]
    fn peek_reads_what_is_there_and_nothing_where_nothing_is() {
        let data = Box::new(0x1122_3344_5566_7788u64);
        assert_eq!(peek::<u64>(&*data as *const u64 as usize), Some(0x1122_3344_5566_7788));
        assert_eq!(peek::<u32>(0x10), None);
        assert_eq!(peek::<u64>(0x7FFF_FFFF_0000), None);
    }
}
