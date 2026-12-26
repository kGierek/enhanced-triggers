//! Jason and Lucia's relationship where its value does not change: at the top of a level, or where the
//! story blocks it. The game still shows the heart with a "+" for a deed there, so the light bar follows
//! the deed itself (observed in game: a hug at 85 showed the heart on screen, but nothing on the light bar).
//! Also observed: each hug is one call of [`DEED`] and adds to the share of the character being played, until
//! that share is full. The last level requires enough of both shares.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};

use crate::loader::peek;
use crate::vh::Api;

/// (which): the relationship takes a deed in, a good one or a bad one.
const DEED: u64 = 0x7242_7670_19B5_5A14;

/// Where the pointer to what the game keeps of it is, from the title's base (Kerosene's
/// relationship.cpp, after oakboat/gta6master), and the first of the six numbers in it: the
/// relationship's own, Jason's and Lucia's share, the most and the least that the story allows,
/// and two flags that shut it.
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
    // Else it is laid out in another way than the one known.
    let whole = [number, jason, lucia, least].iter().all(|v| (0..=100).contains(v)) && most >= least;
    whole.then_some(Kept { number, shares: [jason, lucia], most, least, shut: flags & 0xFFFF != 0 })
}

/// Whether they came closer (or grew apart) by something that the number does not tell. `deed`:
/// the game has taken one in since. None: nothing, or the number tells.
fn unseen(was: Kept, now: Kept, deed: bool) -> Option<bool> {
    if now.number != was.number || now.shut {
        None
    } else if (0..2).any(|i| now.shares[i] > was.shares[i]) {
        Some(true)
    } else if !deed || now.shares != was.shares {
        None
    } else if now.number > now.least {
        // A bad one would have moved the number.
        Some(true)
    } else {
        // At the bottom a good one would have.
        (now.number < now.most.min(100)).then_some(false)
    }
}

/// The deeds heard of, and which the last one was.
static DEEDS: AtomicU32 = AtomicU32::new(0);
static WHICH: AtomicU32 = AtomicU32::new(0);

/// On the game's own threads, just after the call: only noted down.
unsafe extern "C" fn heard(_: u64, cells: *const u64, many: i32, _: *const u64) {
    if many > 0 && !cells.is_null() {
        // SAFETY: that many cells, by contract.
        WHICH.store(unsafe { *cells } as u32, Relaxed);
        DEEDS.fetch_add(1, Release);
    }
}

struct Last {
    kept: Option<Kept>,
    deeds: u32,
    /// When something of it was last seen to move (ms).
    moved: u64,
}

/// Called from the script at each poll; the result is that of [`unseen`]. `settled`: false while a save is
/// loading or directly after a character switch.
pub(crate) fn look(api: &Api, at: u64, settled: bool) -> Option<bool> {
    // A reload forgets who listens; the same one twice is one.
    static ASKED: AtomicU64 = AtomicU64::new(0);
    if at.saturating_sub(ASKED.load(Relaxed)) >= 10_000 {
        let first = ASKED.swap(at, Relaxed) == 0;
        let hears = api.has(DEED) && api.watch(DEED, heard);
        if first {
            tracing::info!("light bar: the relationship's deeds are {}", if hears { "heard" } else { "not heard: its number and shares only" });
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
    // The game tells of a deed just after it: what it moved may have been seen a look sooner.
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

    const HIS: Kept = Kept { number: 85, shares: [6, 0], most: 100, least: 22, shut: false };

    #[test]
    fn a_deed_is_seen_where_the_number_stands_still() {
        // As Lucia, from an in-game log: Lucia's share increases, the relationship value does not.
        assert_eq!(unseen(HIS, Kept { shares: [6, 2], ..HIS }, true), Some(true));
        assert_eq!(unseen(HIS, Kept { shares: [6, 2], ..HIS }, false), Some(true), "not heard, seen all the same");
        // As Jason, observed in game: Jason's share is full; no value changes although a deed occurred.
        assert_eq!((unseen(HIS, HIS, true), unseen(HIS, HIS, false)), (Some(true), None));
        // The number tells: that is shown without this.
        assert_eq!(unseen(HIS, Kept { number: 84, ..HIS }, true), None);
        // Both shares are taken away as the level changes: no deed.
        assert_eq!(unseen(HIS, Kept { shares: [0, 0], ..HIS }, true), None);
        // At the most there is, and at the least the story allows.
        let (top, bottom) = (Kept { number: 100, ..HIS }, Kept { number: 22, ..HIS });
        assert_eq!((unseen(top, top, true), unseen(bottom, bottom, true)), (Some(true), Some(false)));
        let still = Kept { number: 50, most: 50, least: 50, ..HIS };
        assert_eq!(unseen(still, still, true), None, "the story holds it: either way");
        assert_eq!(unseen(HIS, Kept { shut: true, ..HIS }, true), None);
    }

    #[test]
    fn what_the_game_keeps_is_read() {
        // Values observed in game, starting at the relationship value, including the other contents of the flags word.
        let mut keeper = vec![0i32; 0x200 / 4];
        keeper[NUMBERS / 4..NUMBERS / 4 + 6].copy_from_slice(&[85, 6, 0, 100, 22, 0x0847_0000]);
        assert_eq!(kept(keeper.as_ptr() as usize), Some(HIS));
        keeper[NUMBERS / 4 + 5] = 0x0847_0100;
        assert_eq!(kept(keeper.as_ptr() as usize), Some(Kept { shut: true, ..HIS }));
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
        assert_eq!((look(Some(HIS), first), look(Some(HIS), first)), (None, None));
        // Three hugs as Lucia, observed in game; the call of one is registered one poll after the share increase.
        let shares = |lucia| Some(Kept { shares: [6, lucia], ..HIS });
        assert_eq!([look(shares(2), first + 1), look(shares(2), first + 1), look(shares(3), first + 1), look(shares(3), first + 2), look(shares(3), first + 2)], [Some(true), None, Some(true), None, None]);
        // Far from it: one that moves nothing.
        assert_eq!([look(shares(3), first + 2), look(shares(3), first + 2), look(shares(3), first + 3), look(shares(3), first + 3)], [None, None, Some(true), None]);
        // While a save loads: nothing, nor by what was before it.
        assert_eq!([look(None, first + 3), look(shares(6), first + 4), look(shares(6), first + 4)], [None; 3]);
        // The game's scripts call: it is heard.
        let api = crate::vh::fake::api();
        assert!(api.watch(DEED, heard));
        let before = DEEDS.load(Relaxed);
        crate::vh::fake::call(DEED, &[0xFDCB_6D01]);
        assert_eq!((DEEDS.load(Relaxed), WHICH.load(Relaxed)), (before + 1, 0xFDCB_6D01));
    }
}
