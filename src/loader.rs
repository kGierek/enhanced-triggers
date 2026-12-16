//! Hooks and patches in the running title and the program's imports.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering::*};

use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_GUARD, PAGE_NOACCESS, PAGE_READWRITE, VirtualProtect, VirtualQuery,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// Whether `len` bytes at `addr` can be read (they lie in one region).
pub(crate) fn readable(addr: usize, len: usize) -> bool {
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: plain query.
    let got = unsafe { VirtualQuery(addr as *const c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
    got != 0
        && info.State == MEM_COMMIT
        && info.Protect & (PAGE_NOACCESS | PAGE_GUARD) == 0
        && addr.checked_add(len).is_some_and(|end| end <= info.BaseAddress as usize + info.RegionSize)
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
/// # Safety
/// `at` is mapped code and both are the same whole instruction's bytes.
pub(crate) unsafe fn patch(at: usize, old: &[u8], new: &[u8]) -> Result<(), String> {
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

/// # Safety
/// `slot` is an import slot; `to` has the function's signature and stays loaded.
pub(crate) unsafe fn redirect(slot: usize, to: usize, original: &AtomicUsize) -> bool {
    unsafe {
        let mut was = 0;
        if VirtualProtect(slot as *const c_void, 8, PAGE_READWRITE, &mut was) == 0 {
            return false;
        }
        let cell = AtomicUsize::from_ptr(slot as *mut usize);
        original.store(cell.load(Acquire), Release);
        cell.store(to, Release);
        let mut now = 0;
        VirtualProtect(slot as *const c_void, 8, was, &mut now);
    }
    true
}
