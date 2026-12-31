//! Detects the end of the program while its threads still run: only then can the haptics restore what they changed in Windows,
//! above all the controller's volume. As soon as Windows ends a program, its other threads have ended, and a library can do
//! very little. Where another program ends it, or it crashes, there is no report: the haptics may still see it by the launcher that
//! lets go of the pad (haptics.rs, `LetGo`), else the next start puts it back.
//!
//! The layer ends it by `TerminateProcess` or `ExitProcess`, from its program or from a library of its own. The title's own
//! way out is the C runtime's `exit`, once its `main` is done; what that calls in the end no import shows.

use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering::*};

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::{GetCurrentProcessId, GetProcessId};

use crate::loader::{import, peek, program, redirect, talkers};

/// What ends a program; the first is told which one.
const WAYS: [&str; 4] = ["TerminateProcess", "ExitProcess", "exit", "_exit"];
/// Who calls it: the program, a library of the layer's own beside it (loader.rs), and the title, where that is not the program.
const WHO: [&str; 3] = ["the program", "the layer's library", "the title"];
/// The title's jumps to `exit` and `_exit`, each by its import's slot. Build 1.0.2.1.
const JUMPS: [(usize, usize); 2] = [(2, 0x5F4_05F0), (3, 0x5F4_0680)];

/// What each of their calls led to.
static WAS: [[AtomicUsize; WHO.len()]; WAYS.len()] = [const { [const { AtomicUsize::new(0) }; WHO.len()] }; WAYS.len()];
/// How it ends, from 1 on: the way and who (0: it goes on), and since when (ms).
static HOW: AtomicU8 = AtomicU8::new(0);
static SINCE: AtomicU64 = AtomicU64::new(0);

/// How the program ends, once it does: for the log.
pub(crate) fn how() -> Option<String> {
    let n = usize::from(HOW.load(Relaxed)).checked_sub(1)?;
    // SAFETY: a plain question.
    let ms = unsafe { GetTickCount64() }.saturating_sub(SINCE.load(Relaxed));
    Some(format!("{} by {}, {ms} ms ago", WAYS[n / WHO.len()], WHO[n % WHO.len()]))
}

/// It ends now. Nothing here may hold it: no log, as another thread may have gone in the middle of a line.
fn now(way: usize, who: usize) {
    // SAFETY: a plain question.
    SINCE.store(unsafe { GetTickCount64() }, Relaxed);
    HOW.store((way * WHO.len() + who + 1) as u8, Relaxed);
    crate::haptics::end();
    crate::out::end();
    // A change that is being written at this moment is not lost.
    crate::settings::finishes(std::time::Duration::from_millis(500));
}

type TerminateFn = unsafe extern "system" fn(HANDLE, u32) -> i32;
unsafe extern "system" fn terminate<const N: usize>(process: HANDLE, code: u32) -> i32 {
    let _inside = crate::unload::Inside::enter();
    // SAFETY: only asked whose it is: the program's own has more than one handle.
    if process as isize == -1 || unsafe { GetProcessId(process) == GetCurrentProcessId() } {
        now(0, N);
    }
    // SAFETY: what the call led to.
    unsafe { std::mem::transmute::<usize, TerminateFn>(WAS[0][N].load(Acquire))(process, code) }
}

type ExitFn = unsafe extern "system" fn(u32);
/// The others never come back.
unsafe extern "system" fn exit<const WAY: usize, const N: usize>(code: u32) {
    let _inside = crate::unload::Inside::enter();
    now(WAY, N);
    // SAFETY: as above.
    unsafe { std::mem::transmute::<usize, ExitFn>(WAS[WAY][N].load(Acquire))(code) }
}

/// In whose place [`WAYS`] each of [`WHO`] calls ours.
fn ours(way: usize, who: usize) -> usize {
    macro_rules! each {
        ($($f:expr),*) => { [$($f as *const () as usize),*] };
    }
    [
        each![terminate::<0>, terminate::<1>, terminate::<2>],
        each![exit::<1, 0>, exit::<1, 1>, exit::<1, 2>],
        each![exit::<2, 0>, exit::<2, 1>, exit::<2, 2>],
        each![exit::<3, 0>, exit::<3, 1>, exit::<3, 2>],
    ][way][who]
}

/// The slot that a `jmp [rip+x]` at `at` goes by; None: that is not what stands there.
fn slot(at: usize) -> Option<usize> {
    let [0xFF, 0x25, far @ ..] = peek::<[u8; 6]>(at)? else { return None };
    let slot = (at + 6).wrapping_add_signed(i32::from_le_bytes(far) as isize);
    peek::<usize>(slot).filter(|&to| to != 0).map(|_| slot)
}

/// Catches it from now on, until the mod leaves. `title`: the mapped title of build 1.0.2.1.
pub(crate) fn install(title: usize) {
    let [_, _, library] = talkers();
    let mut slots = Vec::new();
    for (who, image) in [program(), library].into_iter().enumerate().filter(|(_, image)| *image != 0) {
        for (way, name) in WAYS.iter().enumerate() {
            // SAFETY: a loaded image.
            slots.extend(unsafe { import(image, name.as_bytes()) }.map(|slot| (way, who, slot)));
        }
    }
    slots.extend(JUMPS.iter().filter_map(|&(way, at)| Some((way, 2, slot(title + at)?))));
    for (n, &(way, who, at)) in slots.iter().enumerate() {
        // Where the title is the program its slots are there twice.
        if !slots[..n].iter().any(|s| s.2 == at) {
            // SAFETY: an import's slot; ours takes what it held and stays while the slot leads to it (unload.rs).
            unsafe { redirect(at, ours(way, who), &WAS[way][who]) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_jumps_slot_is_found_and_nothing_else_is_taken_for_one() {
        #[repr(C, align(8))]
        struct Code([u8; 16], usize);
        // jmp [rip+x], to the slot after it.
        let mut code = Box::new(Code([0; 16], 0x1234));
        code.0[..6].copy_from_slice(&[0xFF, 0x25, 10, 0, 0, 0]);
        let at = code.0.as_ptr() as usize;
        assert_eq!(slot(at), Some(&raw const code.1 as usize));
        // Backwards too.
        code.0[8..14].copy_from_slice(&[0xFF, 0x25, 2, 0, 0, 0]);
        assert_eq!(slot(at + 8), Some(at + 16));
        code.1 = 0;
        assert_eq!(slot(at), None, "nothing in it yet");
        code.1 = 0x1234;
        code.0[1] = 0x15;
        assert_eq!((slot(at), slot(0x10)), (None, None), "a call, and nothing");
    }

    #[test]
    fn each_way_and_who_has_a_place_and_a_name() {
        let all: Vec<_> = (0..WAYS.len() * WHO.len()).map(|n| ours(n / WHO.len(), n % WHO.len())).collect();
        assert!(all.iter().enumerate().all(|(i, a)| *a != 0 && !all[..i].contains(a)), "each its own: {all:x?}");
        assert_eq!(how(), None);
        for (n, told) in [(1, "TerminateProcess by the program"), (5, "ExitProcess by the layer's library"), (9, "exit by the title"), (12, "_exit by the title")] {
            HOW.store(n, Relaxed);
            assert!(how().is_some_and(|how| how.starts_with(told)), "{told}: {:?}", how());
        }
        HOW.store(0, Relaxed);
    }
}
