//! The title's loading screen, for the light that runs over the five player lights meanwhile ([`crate::light::runner`]).
//!
//! The title has a native for it, GET_IS_LOADING_SCREEN_ACTIVE, but scripts do not run during a part of the loading. The native only
//! compares one variable, the kind of the screen that is shown, with 0; it is read here directly, by the sending thread.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::loader::{peek, starts};

/// The kind of the loading screen (0: none).
const SCREEN: usize = 0x0745_3ED0;
/// The title's function behind the native: `cmp dword ptr [SCREEN], 0; setne al; ret`; and where its instructions end.
const ASKS: usize = 0x04F8_62D0;
const CODE: [u8; 11] = [0x83, 0x3D, 0xF9, 0xDB, 0x4C, 0x02, 0x00, 0x0F, 0x95, 0xC0, 0xC3];
/// The film before the title's own start.
const FILM: u32 = 1;
/// The kinds that are shown while the title starts or a save is loaded. The others are known from the story only, and count from its
/// first frame on.
const LOADING: std::ops::RangeInclusive<u32> = 2..=4;
/// Interval between two reads (ms).
const LOOKS: u64 = 50;

/// Whether the screen of this kind means that the title loads. `story`: the script has run already.
fn loads(kind: u32, story: bool) -> bool {
    LOADING.contains(&kind) || story && kind != 0 && kind != FILM
}

struct Screen {
    /// When it was last read, and since when it has been shown without interruption (ms).
    looked: u64,
    since: Option<u64>,
    /// The last kind, for the log.
    kind: u32,
}

impl Screen {
    /// The time for which the title has been loading (ms). `kind`: reads the variable.
    fn step(&mut self, at: u64, story: bool, kind: impl FnOnce() -> u32) -> Option<u64> {
        if at.saturating_sub(self.looked) >= LOOKS {
            self.looked = at;
            let kind = kind();
            self.since = if loads(kind, story) { self.since.or(Some(at)) } else { None };
            tell(self.kind, kind, story);
            self.kind = kind;
        }
        self.since.map(|since| at.saturating_sub(since))
    }
}

/// Called by the sending thread for each report: for how long the title has been loading (ms). None: it is not.
pub(crate) fn since() -> Option<u64> {
    static SCREEN_NOW: Mutex<Screen> = Mutex::new(Screen { looked: 0, since: None, kind: 0 });
    /// 0 not checked yet, 1 the variable is where it is expected, 2 it is not.
    static THERE: AtomicU8 = AtomicU8::new(0);
    let base = crate::title::base();
    if base == 0 || THERE.load(Relaxed) == 2 {
        return None;
    }
    if THERE.load(Relaxed) == 0 {
        let there = starts(base + ASKS, &CODE, &[7, 10, 11]);
        THERE.store(if there { 1 } else { 2 }, Relaxed);
        if !there {
            tracing::info!("loading: not known here, no light runs meanwhile");
            return None;
        }
    }
    let kind = || peek::<u32>(base + SCREEN).unwrap_or(0);
    // SAFETY: no preconditions.
    let at = unsafe { GetTickCount64() };
    SCREEN_NOW.lock().unwrap_or_else(|e| e.into_inner()).step(at, crate::scripted(), kind)
}

/// Diagnostic builds: each change of the kind.
fn tell(was: u32, kind: u32, story: bool) {
    static TOLD: AtomicU8 = AtomicU8::new(0);
    if was != kind && crate::haptics::measure::ON && TOLD.load(Relaxed) < 100 {
        TOLD.fetch_add(1, Relaxed);
        tracing::info!("TEST loading screen: {kind} after {was}, {}", if story { "the script has run" } else { "no script yet" });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The times (ms) from which on and up to which the title loads, for the kinds that `kind` gives.
    fn over(story: impl Fn(u64) -> bool, kind: impl Fn(u64) -> u32) -> Vec<(u64, u64)> {
        let mut screen = Screen { looked: 0, since: None, kind: 0 };
        let mut all: Vec<(u64, u64)> = Vec::new();
        for at in (1000..60_000).step_by(5) {
            if let Some(ms) = screen.step(at, story(at), || kind(at)) {
                match all.last_mut().filter(|last| last.0 == at - ms) {
                    Some(last) => last.1 = at,
                    None => all.push((at - ms, at)),
                }
            }
        }
        all
    }

    #[test]
    fn the_start_of_the_title_and_a_save_are_loading_but_no_film() {
        // The film, the start, the start menu, then the story, whose script begins before its screen is over.
        let kind = |at: u64| match at { 0..5000 => 1, 5000..9000 => 2, 9000..20_000 => 0, 20_000..40_000 => 3, _ => 0 };
        let all = over(|at| at > 37_000, kind);
        let near = |a: u64, b: u64| a.abs_diff(b) <= 55;
        assert!(all.len() == 2 && near(all[0].0, 5000) && near(all[0].1, 9000) && near(all[1].0, 20_000) && near(all[1].1, 40_000), "{all:?}");
    }

    #[test]
    fn an_unknown_kind_counts_only_in_the_story() {
        assert!(over(|_| false, |_| 5).is_empty() && over(|_| true, |_| 1).is_empty() && over(|_| true, |_| 0).is_empty());
        assert_eq!(over(|_| true, |_| 5).len(), 1);
    }
}
