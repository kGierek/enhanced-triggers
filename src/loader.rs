//! Hooks and patches in the running title and the program's imports.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::*};

use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_GUARD, PAGE_NOACCESS, PAGE_READWRITE, VirtualProtect, VirtualQuery,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// The plain data at `at`, read so that unmapped memory results in an error, not a fault.
/// Querying first where memory is readable costs ~5 ms each time under VODKA (from a 0.2.3
/// log); this read costs only a copy.
pub(crate) fn peek<T: Copy>(at: usize) -> Option<T> {
    if at <= 0xFFFF {
        return None;
    }
    crate::cost::CHECKS.fetch_add(1, Relaxed);
    let _timed = crate::cost::Timed::start(crate::cost::Site::Check);
    let mut to = std::mem::MaybeUninit::<T>::uninit();
    let mut got = 0;
    // SAFETY: the process's own memory into a value of that size; Windows checks the
    // source and fails the copy where it is not readable.
    let ok = unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory(
            GetCurrentProcess(),
            at as *const c_void,
            to.as_mut_ptr().cast(),
            size_of::<T>(),
            &mut got,
        )
    };
    // SAFETY: filled whole, and T is plain data.
    (ok != 0 && got == size_of::<T>()).then(|| unsafe { to.assume_init() })
}

/// Whether `len` bytes at `addr` can be read (they lie in one region).
pub(crate) fn readable(addr: usize, len: usize) -> bool {
    addr.checked_add(len).is_some_and(|end| region(addr).is_some_and(|(_, hi)| end <= hi))
}

/// How long the result of a memory region query stays valid. Querying Windows costs about
/// 1.5 ms each time in some layers (from a 0.2.3 log under VODKA: ~3 per frame on foot, 5 ms),
/// so a region is queried again only after this time; the title's heaps and image
/// stay mapped far longer.
const KNOWN_MS: u64 = 1000;

thread_local! {
    /// Regions found readable lately on this thread: `[start, end)` and when.
    static KNOWN: std::cell::Cell<[(usize, usize, u64); 8]> = const { std::cell::Cell::new([(0, 0, 0); 8]) };
    static NEXT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The readable region around `addr`: committed and accessible, `[start, end)`.
pub(crate) fn region(addr: usize) -> Option<(usize, usize)> {
    // SAFETY: a plain query.
    let ms = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    let known = KNOWN.get();
    if let Some(&(lo, hi, _)) = known.iter().find(|&&(lo, hi, at)| lo <= addr && addr < hi && ms.wrapping_sub(at) < KNOWN_MS) {
        return Some((lo, hi));
    }
    crate::cost::CHECKS.fetch_add(1, Relaxed);
    let timed = crate::cost::Timed::start(crate::cost::Site::Check);
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: plain query.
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

/// The size of the mapped image at `base`, from its header (0: none).
pub(crate) fn image_size(base: usize) -> usize {
    // SAFETY: each read is checked first.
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

/// Writes `new` over `old` in one store (a thread may run by it meanwhile).
///
/// What this module changed, to put back when it leaves a running game.
enum Change {
    /// A function slot: where, what we put there, what it held.
    Slot { at: usize, ours: usize, was: usize },
    /// Code: where, the title's bytes, ours.
    Code { at: usize, old: Vec<u8>, new: Vec<u8> },
}

static CHANGES: Mutex<Vec<Change>> = Mutex::new(Vec::new());

fn note(change: Change) {
    CHANGES.lock().unwrap_or_else(|e| e.into_inner()).push(change);
}

/// Puts back what this module changed, the newest first. False where another mod has
/// changed it again since (its hook over ours): that stays as it is.
///
/// # Safety
/// Nothing else of this module changes code or slots meanwhile.
pub(crate) unsafe fn undo() -> bool {
    let Ok(mut changes) = CHANGES.try_lock() else { return false };
    let mut clean = true;
    while let Some(change) = changes.pop() {
        clean &= match change {
            // SAFETY: a slot this module wrote.
            Change::Slot { at, ours, was } => unsafe { put(at, ours, was) },
            // SAFETY: code this module wrote, the same instruction.
            Change::Code { at, old, new } => unsafe { swap(at, &new, &old) }.is_ok(),
        };
    }
    clean
}

/// Writes `new` over `old` in one store and notes it, to be put back when the mod leaves.
///
/// # Safety
/// `at` is mapped code and both are the same whole instruction's bytes.
pub(crate) unsafe fn patch(at: usize, old: &[u8], new: &[u8]) -> Result<(), String> {
    unsafe { swap(at, old, new) }?;
    note(Change::Code { at, old: old.to_vec(), new: new.to_vec() });
    Ok(())
}

/// # Safety
/// `at` is mapped code and both are the same whole instruction's bytes.
unsafe fn swap(at: usize, old: &[u8], new: &[u8]) -> Result<(), String> {
    // The aligned 8 bytes around it, so the store is one the processor does whole.
    let word = at & !7;
    let shift = at - word;
    if old.is_empty() || old.len() != new.len() || shift + old.len() > 8 {
        return Err("the bytes do not fit one store".to_owned());
    }
    // SAFETY: mapped, by contract; made writable and given its protection back.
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

/// The slot of the image at `base` that holds the import `name`, from any DLL.
///
/// # Safety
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

/// Points `slot` at `to` and notes it, to be put back when the mod leaves.
///
/// # Safety
/// `slot` is an import slot; `to` has the function's signature and stays loaded
/// while the slot leads to it.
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

/// Puts `was` back in `slot` if it still holds `ours`.
///
/// # Safety
/// `slot` is a function slot this module wrote.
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
        // A slot, and a call in code: changed, then put back.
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
            // Another mod's hook over ours stays, and says so.
            assert!(redirect(at, 0x2222, &WAS));
            *(at as *mut usize) = 0x3333;
            assert!(!undo());
            assert_eq!(*(at as *const usize), 0x3333);
            assert!(undo(), "nothing left to put back");
        }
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
        // One question to Windows for all three.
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
