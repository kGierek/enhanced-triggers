//! The police case against the player, in the title's memory. While a crime is only reported, the
//! wanted level is still 0 for every native, but the case already has its stars: those that the
//! screen shows dim. The layout is from VISE's docs/re-deep/law-peds-world-1.0.2.1.md and was
//! confirmed by an in-game log (2 in the case when the crime was reported, 2 stars when the police
//! arrived 39 s later).

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use crate::loader::peek;

/// Where the pool of all cases is told, from the title's base: where they begin, how large one
/// is and how many there may be.
const POOL: usize = 0x0A02_CEB8;
const SIZE: usize = 0xB2C0;
const MOST: usize = 256;
/// In a case: its kind (1: the police's), its number and its stars.
const KIND: usize = 0x2B58;
const NUMBER: usize = 0x2C2C;
const STARS: usize = 0xB224;

/// The stars (0 to 6) of case `number`; None: not found.
pub(crate) fn stars(number: i32) -> Option<i32> {
    stars_in(crate::title::base() + POOL, number)
}

fn stars_in(pool: usize, number: i32) -> Option<i32> {
    static AT: AtomicUsize = AtomicUsize::new(0);
    let is = |at: &usize| *at != 0 && peek::<i32>(at + NUMBER) == Some(number) && peek::<i32>(at + KIND) == Some(1);
    let at = Some(AT.load(Relaxed)).filter(is).or_else(|| find(pool, is))?;
    AT.store(at, Relaxed);
    peek::<i32>(at + STARS).filter(|stars| (0..=6).contains(stars))
}

fn find(pool: usize, is: impl Fn(&usize) -> bool) -> Option<usize> {
    let [first, sizes] = peek::<[u64; 2]>(peek::<usize>(pool)?)?;
    let (size, many) = (sizes as u32 as usize, (sizes >> 32) as usize);
    // Another layout than the one known.
    if size != SIZE || many > MOST {
        return None;
    }
    (0..many).map(|n| first as usize + n * SIZE).find(is)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_case_is_found_by_its_number() {
        let mut cases = vec![0u64; 3 * SIZE / 8];
        let mut put = |n: usize, off: usize, value: i32| {
            let at = n * SIZE + off;
            let shift = at % 8 * 8;
            cases[at / 8] = cases[at / 8] & !(0xFFFF_FFFF << shift) | u64::from(value as u32) << shift;
        };
        // The first entry is the ambulance's, with the same number; the second is the player's.
        for (n, off, value) in [(0, KIND, 2), (0, NUMBER, 70_007), (0, STARS, 5), (1, KIND, 1), (1, NUMBER, 70_007), (1, STARS, 2), (2, KIND, 1), (2, NUMBER, 70_008)] {
            put(n, off, value);
        }
        let begin = cases.as_ptr() as usize;
        let is = |number: i32| move |at: &usize| peek::<i32>(at + NUMBER) == Some(number) && peek::<i32>(at + KIND) == Some(1);
        let within = |head: [u64; 2], look: &dyn Fn(usize)| {
            let head = Box::new(head);
            let told = Box::new(&*head as *const [u64; 2] as usize);
            look(&*told as *const usize as usize);
        };
        let look = |head: [u64; 2], number: i32| {
            let at = std::cell::Cell::new(None);
            within(head, &|pool| at.set(find(pool, is(number))));
            at.get()
        };
        let head = [begin as u64, SIZE as u64 | 3 << 32];
        assert_eq!([70_007, 70_008, 9].map(|n| look(head, n)), [Some(begin + SIZE), Some(begin + 2 * SIZE), None]);
        // One without stars is not one that is not found; and the next is looked up anew.
        within(head, &|pool| assert_eq!([70_007, 70_008, 9, 70_007].map(|n| stars_in(pool, n)), [Some(2), Some(0), None, Some(2)]));
        assert_eq!(look([begin as u64, 0x100 | 3 << 32], 70_007), None, "another layout");
        assert_eq!(look([0x10, SIZE as u64 | 3 << 32], 70_007), None, "nothing there");
        assert_eq!(find(0x10, is(70_007)), None);
    }
}
