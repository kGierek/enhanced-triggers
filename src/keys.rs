//! Hides the menu's keys from the game where a library of the layer queries the keyboard from Windows directly.
//! ViceHook's own suppression does not cover such queries, and the arrow keys would control the player's phone while
//! the menu is open. A key pressed while the menu is open remains hidden until it is released. The release is always
//! passed on.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::*};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_BACK, VK_DELETE, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_UP};
use windows_sys::Win32::UI::Input::{HRAWINPUT, RAWINPUT, RIM_TYPEKEYBOARD};

use crate::loader::{import, redirect, talkers};

/// The keys for the previous and the next section of the menu, and for its slow motion.
pub(crate) const Q: u16 = 0x51;
pub(crate) const E: u16 = 0x45;
pub(crate) const S: u16 = 0x53;
/// The keys with which the title opens its pause menu: they close this menu instead.
pub(crate) const PAUSES: [u16; 2] = [VK_ESCAPE, 0x50];
/// The keys that control the menu.
pub(crate) const MENU: [u16; 12] = [VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_RETURN, VK_BACK, VK_DELETE, Q, E, S, PAUSES[0], PAUSES[1]];
/// The hidden keys. The key that opens the menu has its own entry.
static KEPT: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];

/// Whether the key has to appear as not pressed, now that it is `down` or up. `menu`: the menu is open; `all`: the menu
/// waits for a key to assign to a swipe.
fn hides(kept: &[AtomicU32; 8], key: u16, down: bool, menu: bool, all: bool) -> bool {
    let Some(cell) = kept.get(usize::from(key / 32)) else { return false };
    let bit = 1 << (key % 32);
    if !down {
        cell.fetch_and(!bit, Relaxed);
        return false;
    }
    if all || menu && MENU.contains(&key) {
        cell.fetch_or(bit, Relaxed);
    }
    cell.load(Relaxed) & bit != 0
}

fn hidden(key: u16, down: bool) -> bool {
    let (menu, all) = crate::pad::menu();
    !crate::unload::gone() && hides(&KEPT, key, down, menu, all)
}

type StateFn = unsafe extern "system" fn(i32) -> i16;
/// GetAsyncKeyState and GetKeyState.
static STATES: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

unsafe extern "system" fn state<const N: usize>(key: i32) -> i16 {
    let _inside = crate::unload::Inside::enter();
    // SAFETY: calls the function that the import slot contained before.
    let is = unsafe { std::mem::transmute::<usize, StateFn>(STATES[N].load(Acquire))(key) };
    if u16::try_from(key).is_ok_and(|k| k < 256 && hidden(k, is < 0)) { 0 } else { is }
}

type RawFn = unsafe extern "system" fn(HRAWINPUT, u32, *mut core::ffi::c_void, *mut u32, u32) -> u32;
static RAW: AtomicUsize = AtomicUsize::new(0);
/// GetRawInputData: requests the whole input, not only its header.
const ALL_OF_IT: u32 = 0x1000_0003;
/// Key flag for a release; and the code that keyboards send without a key.
const UP: u16 = 1;
const NO_KEY: u16 = 0xFF;

unsafe extern "system" fn raw(input: HRAWINPUT, what: u32, to: *mut core::ffi::c_void, size: *mut u32, head: u32) -> u32 {
    let _inside = crate::unload::Inside::enter();
    // SAFETY: calls the function that the import slot contained before, and changes what it has written: the message of
    // a key is shorter than the largest one.
    unsafe {
        let got = std::mem::transmute::<usize, RawFn>(RAW.load(Acquire))(input, what, to, size, head);
        let least = size_of::<windows_sys::Win32::UI::Input::RAWINPUTHEADER>() + size_of::<windows_sys::Win32::UI::Input::RAWKEYBOARD>();
        if what == ALL_OF_IT && !to.is_null() && got != u32::MAX && got as usize >= least {
            let told = to.cast::<RAWINPUT>();
            if (&raw const (*told).header.dwType).read_unaligned() == RIM_TYPEKEYBOARD {
                let at = &raw mut (*told).data.keyboard;
                let mut key = at.read_unaligned();
                if hidden(key.VKey, key.Flags & UP == 0) {
                    (key.VKey, key.MakeCode, key.Flags) = (NO_KEY, NO_KEY, UP);
                    at.write_unaligned(key);
                }
            }
        }
        got
    }
}

/// Installs the hooks. No effect where the layer is the program itself, as ViceHook's suppression is sufficient there.
pub(crate) fn install() {
    let [_, _, own] = talkers();
    if own == 0 {
        return;
    }
    let states = [state::<0> as *const () as usize, state::<1> as *const () as usize];
    // SAFETY: a loaded image; each replacement has the signature of its function, and this module stays loaded while a
    // slot refers to it.
    unsafe {
        for (i, name) in [&b"GetAsyncKeyState"[..], b"GetKeyState"].into_iter().enumerate() {
            if let Some(slot) = import(own, name) {
                redirect(slot, states[i], &STATES[i]);
            }
        }
        if let Some(slot) = import(own, b"GetRawInputData") {
            redirect(slot, raw as *const () as usize, &RAW);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menus_keys_are_the_menus_until_they_are_let_go() {
        let kept = [const { AtomicU32::new(0) }; 8];
        let hides = |key, down, menu| hides(&kept, key, down, menu, false);
        assert!(!hides(VK_UP, true, false), "no menu");
        assert!(!hides(VK_UP, false, false) && !hides(b'W'.into(), true, true), "not one of the menu's");
        assert!(hides(VK_BACK, true, true) && hides(VK_BACK, true, false), "it closed the menu, and is still held");
        assert!(!hides(VK_BACK, false, false) && !hides(VK_BACK, true, false), "let go, and pressed again");
        // Held while the menu opens: the release is passed on.
        assert!(!hides(VK_DOWN, true, false) && hides(VK_DOWN, true, true) && !hides(VK_DOWN, false, true));
    }

    #[test]
    fn any_key_is_the_menus_while_it_waits_for_one() {
        let kept = [const { AtomicU32::new(0) }; 8];
        assert!(super::hides(&kept, b'H'.into(), true, true, true) && super::hides(&kept, b'H'.into(), true, true, false));
        assert!(!super::hides(&kept, b'H'.into(), false, true, false) && !super::hides(&kept, b'H'.into(), true, true, false));
        assert!(!super::hides(&kept, 256, true, true, true), "no key");
    }

    /// The raw input of a hidden key, with a replacement for the Windows function.
    #[test]
    fn a_hidden_key_is_none_in_the_raw_input() {
        static VK: AtomicU32 = AtomicU32::new(0);
        unsafe extern "system" fn windows(_: HRAWINPUT, _: u32, to: *mut core::ffi::c_void, _: *mut u32, _: u32) -> u32 {
            let vk = VK.load(Relaxed);
            // SAFETY: the test's own data.
            unsafe {
                let mut is: RAWINPUT = std::mem::zeroed();
                is.header.dwType = RIM_TYPEKEYBOARD;
                (is.data.keyboard.VKey, is.data.keyboard.MakeCode, is.data.keyboard.Flags) = (vk as u16, 72, (vk >> 16) as u16);
                to.cast::<RAWINPUT>().write_unaligned(is);
            }
            40
        }
        RAW.store(windows as *const () as usize, Release);
        let told = |vk: u16, flags: u16| {
            VK.store(u32::from(vk) | u32::from(flags) << 16, Relaxed);
            let (mut to, mut size) = ([0u64; 8], 64);
            // SAFETY: the buffer is large enough.
            unsafe {
                assert_eq!(raw(std::ptr::null_mut(), ALL_OF_IT, to.as_mut_ptr().cast(), &mut size, 24), 40);
                let key = (*to.as_ptr().cast::<RAWINPUT>()).data.keyboard;
                (key.VKey, key.Flags)
            }
        };
        assert_eq!(told(VK_UP, 0), (VK_UP, 0));
        crate::pad::set(true, (0, 0));
        assert_eq!((told(VK_UP, 0), told(u16::from(b'W'), 0)), ((NO_KEY, UP), (u16::from(b'W'), 0)));
        crate::pad::set(false, (0, 0));
        assert_eq!((told(VK_UP, 0), told(VK_UP, UP), told(VK_UP, 0)), ((NO_KEY, UP), (VK_UP, UP), (VK_UP, 0)));
    }
}
