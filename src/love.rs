//! Changes of the relationship between Jason and Lucia that do not change its value: at the top of a level, or where
//! the story blocks it. The game still displays the heart with a "+" for an action there, so the light bar reacts to
//! the action itself.
//!
//! Each action, such as a hug, is one call of [`DEED`] and increases the share of the character that is being played,
//! until that share is full. The last level requires enough of both shares.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};

use crate::loader::peek;
use crate::vh::Api;

/// (action): the title's native that applies an action to the relationship, good or bad.
const DEED: u64 = 0x7242_7670_19B5_5A14;

/// Offset of the pointer to the title's data on the relationship, from the title's base (Kerosene's relationship.cpp,
/// after oakboat/gta6master); and offset of the first of six numbers in that data: the value of the relationship,
/// Jason's and Lucia's shares, the maximum and the minimum that the story allows, and two flags that block it.
const KEEPER: usize = 0x0A94_B7A8;
const NUMBERS: usize = 0x17C;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Kept {
    number: i32,
    shares: [i32; 2],
    most: i32,
    least: i32,
    shut: bool,
}

fn kept(keeper: usize) -> Option<Kept> {
    let [number, jason, lucia, most, least, flags] = peek::<[i32; 6]>(keeper + NUMBERS)?;
    // Otherwise the data has an unknown layout.
    let whole = [number, jason, lucia, least].iter().all(|v| (0..=100).contains(v)) && most >= least;
    whole.then_some(Kept { number, shares: [jason, lucia], most, least, shut: flags & 0xFFFF != 0 })
}

/// Whether an action has improved (true) or worsened (false) the relationship without changing its value. `deed`: the
/// game has applied an action since `was`. None: there was no such action, or the value has changed.
fn unseen(was: Kept, now: Kept, deed: bool) -> Option<bool> {
    if now.number != was.number || now.shut {
        None
    } else if (0..2).any(|i| now.shares[i] > was.shares[i]) {
        Some(true)
    } else if !deed || now.shares != was.shares {
        None
    } else if now.number > now.least {
        // A bad action would have reduced the value.
        Some(true)
    } else {
        // At the minimum, a good action would have increased the value.
        (now.number < now.most.min(100)).then_some(false)
    }
}

/// Number of actions so far, and the last one.
static DEEDS: AtomicU32 = AtomicU32::new(0);
static WHICH: AtomicU32 = AtomicU32::new(0);

/// Called on the game's own threads, directly after the native. Only stores the action.
unsafe extern "C" fn heard(_: u64, cells: *const u64, many: i32, _: *const u64) {
    if many > 0 && !cells.is_null() {
        // SAFETY: `cells` has `many` cells, as guaranteed by the caller.
        WHICH.store(unsafe { *cells } as u32, Relaxed);
        DEEDS.fetch_add(1, Release);
    }
}

struct Last {
    kept: Option<Kept>,
    deeds: u32,
    /// When the value or a share last changed (ms).
    moved: u64,
}

/// Called by the script at each poll; returns the result of [`unseen`]. `settled`: false while a save is loading or
/// directly after a character switch.
pub(crate) fn look(api: &Api, at: u64, settled: bool) -> Option<bool> {
    // Repeated every 10 s, as a reload removes the registration. Registering the same function twice has no further
    // effect.
    static ASKED: AtomicU64 = AtomicU64::new(0);
    if at.saturating_sub(ASKED.load(Relaxed)) >= 10_000 {
        let first = ASKED.swap(at, Relaxed) == 0;
        let hears = api.has(DEED) && api.watch(DEED, heard);
        if first {
            tracing::info!("light bar: the relationship's actions are {}", if hears { "reported" } else { "not reported: its value and shares only" });
        }
    }
    let base = crate::title::base();
    let now = (base != 0).then(|| peek::<usize>(base + KEEPER)).flatten().filter(|&k| k != 0).and_then(kept);
    step(now.filter(|_| settled), DEEDS.load(Acquire), at)
}

fn step(now: Option<Kept>, deeds: u32, at: u64) -> Option<bool> {
    static LAST: Mutex<Last> = Mutex::new(Last { kept: None, deeds: 0, moved: 0 });
    static SAID: AtomicU32 = AtomicU32::new(0);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let (was, deed) = (std::mem::replace(&mut last.kept, now), std::mem::replace(&mut last.deeds, deeds) != deeds);
    let (Some(was), Some(now)) = (was, now) else { return None };
    // The call is reported after the action, so its effect may already have been detected in the previous poll.
    let up = unseen(was, now, deed && at.saturating_sub(last.moved) >= 300);
    if (was.number, was.shares) != (now.number, now.shares) {
        last.moved = at;
    }
    if (deed || was != now) && SAID.fetch_add(1, Relaxed) < 200 {
        tracing::info!(
            "light bar: relationship {} -> {}, Jason's share {} -> {}, Lucia's {} -> {}, the story allows {} to {}{}{}",
            was.number, now.number, was.shares[0], now.shares[0], was.shares[1], now.shares[1], now.least, now.most,
            if now.shut { ", shut now" } else { "" },
            if deed { format!(", by the deed 0x{:08X}", WHICH.load(Relaxed)) } else { String::new() },
        );
    }
    up
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEPT: Kept = Kept { number: 85, shares: [6, 0], most: 100, least: 22, shut: false };

    #[test]
    fn a_deed_is_seen_where_the_number_stands_still() {
        // Lucia is played: Lucia's share increases, the value does not.
        assert_eq!(unseen(KEPT, Kept { shares: [6, 2], ..KEPT }, true), Some(true));
        assert_eq!(unseen(KEPT, Kept { shares: [6, 2], ..KEPT }, false), Some(true), "detected without a report");
        // Jason is played and Jason's share is full: nothing changes, although there was an action.
        assert_eq!((unseen(KEPT, KEPT, true), unseen(KEPT, KEPT, false)), (Some(true), None));
        // The value has changed, which is shown independently of this module.
        assert_eq!(unseen(KEPT, Kept { number: 84, ..KEPT }, true), None);
        // Both shares are reset when the level changes: not an action.
        assert_eq!(unseen(KEPT, Kept { shares: [0, 0], ..KEPT }, true), None);
        // At the overall maximum, and at the minimum that the story allows.
        let (top, bottom) = (Kept { number: 100, ..KEPT }, Kept { number: 22, ..KEPT });
        assert_eq!((unseen(top, top, true), unseen(bottom, bottom, true)), (Some(true), Some(false)));
        let still = Kept { number: 50, most: 50, least: 50, ..KEPT };
        assert_eq!(unseen(still, still, true), None, "the story fixes the value: the direction is not known");
        assert_eq!(unseen(KEPT, Kept { shut: true, ..KEPT }, true), None);
    }

    #[test]
    fn what_the_game_keeps_is_read() {
        // Measured data, beginning with the value of the relationship. The word with the flags contains other data,
        // too.
        let mut keeper = vec![0i32; 0x200 / 4];
        keeper[NUMBERS / 4..NUMBERS / 4 + 6].copy_from_slice(&[85, 6, 0, 100, 22, 0x0847_0000]);
        assert_eq!(kept(keeper.as_ptr() as usize), Some(KEPT));
        keeper[NUMBERS / 4 + 5] = 0x0847_0100;
        assert_eq!(kept(keeper.as_ptr() as usize), Some(Kept { shut: true, ..KEPT }));
        keeper[NUMBERS / 4 + 1] = 0x4220_0000;
        assert_eq!(kept(keeper.as_ptr() as usize), None, "something else is there");
    }

    #[test]
    fn each_deed_once() {
        let mut at = 10_000;
        let mut look = |now, deeds| {
            at += 100;
            step(now, deeds, at)
        };
        let first = DEEDS.load(Relaxed);
        assert_eq!((look(Some(KEPT), first), look(Some(KEPT), first)), (None, None));
        // Measured sequence of three hugs while Lucia is played. One of the calls is detected one poll after the share
        // has increased.
        let shares = |lucia| Some(Kept { shares: [6, lucia], ..KEPT });
        assert_eq!([look(shares(2), first + 1), look(shares(2), first + 1), look(shares(3), first + 1), look(shares(3), first + 2), look(shares(3), first + 2)], [Some(true), None, Some(true), None, None]);
        // Some time later: an action that does not change anything.
        assert_eq!([look(shares(3), first + 2), look(shares(3), first + 2), look(shares(3), first + 3), look(shares(3), first + 3)], [None, None, Some(true), None]);
        // While a save is loading: no result, nor from a comparison with the state before.
        assert_eq!([look(None, first + 3), look(shares(6), first + 4), look(shares(6), first + 4)], [None; 3]);
        // A call by the game's scripts is detected.
        let api = crate::vh::fake::api();
        assert!(api.watch(DEED, heard));
        let before = DEEDS.load(Relaxed);
        crate::vh::fake::call(DEED, &[0xFDCB_6D01]);
        assert_eq!((DEEDS.load(Relaxed), WHICH.load(Relaxed)), (before + 1, 0xFDCB_6D01));
    }
}
