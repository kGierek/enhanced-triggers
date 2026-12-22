//! Hooks and patches in the running title and the program's imports.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::*};

use windows_sys::Win32::System::Diagnostics::Debug::{FlushInstructionCache, ReadProcessMemory};
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// A copy of the plain data at `at` (a type any bytes are valid for); `None` where it
/// cannot be read: an error, not a fault. It takes under a microsecond. Asking
/// `VirtualQuery` first does not do here: it walks a region's pages to its end, about
/// 11 ms in the title's 1 GB heap, and most reads are on the title's own threads.
pub(crate) fn read<T: Copy>(at: usize) -> Option<T> {
    // Nothing is ever mapped there: a null pointer, or a field of one.
    if at <= 0xFFFF {
        return None;
    }
    let (mut to, mut got) = (std::mem::MaybeUninit::<T>::uninit(), 0);
    // SAFETY: writes at most a `T`'s size into `to`; used only when all of it was written.
    unsafe {
        let ok = ReadProcessMemory(GetCurrentProcess(), at as *const c_void, to.as_mut_ptr().cast(), size_of::<T>(), &mut got);
        (ok != 0 && got == size_of::<T>()).then(|| to.assume_init())
    }
}

/// The size of the mapped image at `base`, from its header (0: none).
pub(crate) fn image_size(base: usize) -> usize {
    let size = || {
        read::<u16>(base).filter(|&magic| magic == 0x5A4D)?;
        let nt = base + read::<u32>(base + 0x3C)? as usize;
        read::<u32>(nt).filter(|&magic| magic == 0x4550)?;
        read::<u32>(nt + 0x50)
    };
    size().unwrap_or(0) as usize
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
    fn a_read_is_the_data_or_nothing() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_GUARD, PAGE_NOACCESS, VirtualAlloc, VirtualFree};
        const PAGE: usize = 0x1000;
        // Three pages: data, one to protect, one never committed.
        // SAFETY: memory of its own, freed at the end.
        unsafe {
            let p = VirtualAlloc(std::ptr::null(), 3 * PAGE, MEM_RESERVE, PAGE_READWRITE);
            assert!(!p.is_null() && !VirtualAlloc(p, 2 * PAGE, MEM_COMMIT, PAGE_READWRITE).is_null());
            let at = p as usize;
            let edge = at + PAGE - 4;
            (edge as *mut [u8; 8]).write_unaligned([1, 2, 3, 4, 5, 6, 7, 8]);
            assert_eq!((read(edge), read(edge + 1)), (Some([1u8, 2, 3, 4]), Some(0x0302u16)), "aligned or not");
            assert_eq!(read(edge), Some([1u8, 2, 3, 4, 5, 6, 7, 8]), "over a page's end");
            for protect in [PAGE_NOACCESS, PAGE_READWRITE | PAGE_GUARD] {
                let mut was = 0;
                assert!(VirtualProtect((at + PAGE) as *const c_void, PAGE, protect, &mut was) != 0);
                // Twice: looking at a guarded page must not take its guard away.
                assert_eq!([read::<u8>(at + PAGE), read::<u8>(at + PAGE)], [None; 2]);
                assert_eq!(read::<[u8; 8]>(edge), None, "no half of it");
                assert_eq!(read(edge), Some([1u8, 2, 3, 4]), "what lies before it still is");
            }
            assert_eq!(read::<u8>(at + 2 * PAGE), None, "not committed");
            VirtualFree(p, 0, MEM_RELEASE);
        }
        assert_eq!([0, 0x28, 0xFFFF, usize::MAX - 8].map(read::<u8>), [None; 4], "null, a field of it, and no address");
    }

    #[test]
    fn an_image_tells_its_size() {
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        // SAFETY: the test's own program.
        let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
        let size = image_size(exe);
        assert!(size > 0x1000 && read::<u8>(exe + size - 1).is_some(), "{size:#x}");
        let data = [0u8; 64];
        assert_eq!([image_size(0), image_size(data.as_ptr() as usize)], [0; 2], "none there");
    }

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
