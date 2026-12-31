//! The title's damage history of the player's ped: who or what caused the latest damage, with which weapon, and how much of
//! it.
//!
//! No native returns the last attacker: the one for the source of a damage returns the entity that has caused the most
//! damage in total since the history was cleared, and the others need a handle of the attacker. The history itself is a
//! list in a component of the ped (ground.rs), with up to ten records, the newest one last.

use crate::falls::{One, PEOPLE, THINGS, one};
use crate::ground::{clock, number, ped_typed, player_ped};
use crate::loader::peek;

/// Offset in the component table of peds at which the type of that component is stored; offset of the address of the list
/// in the component; offset of the number of records in the list, and their maximum number.
const WHICH: usize = 0x4E;
const LIST: usize = 0x10;
const MANY: usize = 0x370;
const MOST: u32 = 10;
/// Size of a record, and offsets in it: address of the entity that caused the damage (0: none), hash of the weapon, time
/// (ms of the title's clock), and amount.
const LONG: usize = 0x58;
const BY: usize = 0x08;
const WEAPON: usize = 0x1C;
const AT: usize = 0x30;
const AMOUNT: usize = 0x34;
/// Entity type of vehicles.
const VEHICLES: u32 = 2;

/// The entity that caused a damage.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct By {
    pub place: [f32; 3],
    /// It is a ped; and it is the player's own.
    pub ped: bool,
    pub mine: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Record {
    /// None: nobody, or an entity that no longer exists.
    pub by: Option<By>,
    pub weapon: u32,
    /// Age (ms), and amount.
    pub ago: u32,
    pub amount: f32,
}

/// The records of the player's ped that are at most `within` ms old, the newest one first. Empty if there are none, or if the
/// history cannot be read.
pub(crate) fn lately(base: usize, within: u32) -> Vec<Record> {
    all(base).unwrap_or_default().into_iter().rev().take_while(|record| record.ago <= within).collect()
}

fn all(base: usize) -> Option<Vec<Record>> {
    let me = number(player_ped(base)?)?;
    let list = peek::<usize>(ped_typed(base, me, WHICH)?.wrapping_add(LIST))?;
    let many = peek::<u32>(list.wrapping_add(MANY)).filter(|many| (1..=MOST).contains(many))?;
    let now = clock(base)?;
    (0..many as usize).map(|n| record(list.wrapping_add(LONG * n), now, me)).collect()
}

fn record(at: usize, now: u32, me: u32) -> Option<Record> {
    let is = peek::<[u32; LONG / 4]>(at)?;
    let amount = f32::from_bits(is[AMOUNT / 4]);
    let source = u64::from(is[BY / 4]) | u64::from(is[BY / 4 + 1]) << 32;
    let find = |sort: u32| one(source as usize, sort).map(|One { of, place, .. }| By { place, ped: sort == PEOPLE, mine: of == me });
    let by = [PEOPLE, VEHICLES, THINGS].into_iter().find_map(find);
    // A list of something else has no plausible amounts and times.
    let ago = now.wrapping_sub(is[AT / 4]);
    ((0.0..100_000.0).contains(&amount) && ago < u32::MAX / 2).then_some(Record { by, weapon: is[WEAPON / 4], ago, amount })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ground::tests::Title;

    const NOW: u32 = 100_000;

    /// The title with this history: type and handle number of the source, its position, weapon, age (ms) and amount.
    pub(crate) fn with(records: &[(u8, u32, [f32; 3], u32, u32, f32)]) -> Title {
        let mut t = Title::new();
        let part = t.history(WHICH);
        let list = t.lump(0x400);
        t.put(part + LIST, list);
        for (n, &(sort, number, place, weapon, ago, amount)) in records.iter().enumerate() {
            let source = if sort == 0 { 0 } else { t.entity(sort, number, place) };
            let at = list + LONG * n;
            (t.put(at + BY, source), t.put(at + WEAPON, weapon), t.put(at + AT, NOW - ago), t.put(at + AMOUNT, amount));
        }
        t.put(list + MANY, records.len() as u32);
        t
    }

    #[test]
    fn the_latest_records_are_read_with_their_sources() {
        let me = Title::ME;
        let t = with(&[(3, 0x6_0011, [90.0, 10.0, 2.0], 7, 9000, 20.0), (0, 0, [0.0; 3], 5, 200, 3.0), (2, 0x4_0012, [50.0, 1.0, 2.0], 8, 120, 9.0), (3, me, [1.0; 3], 9, 60, 4.0), (3, 0x6_0013, [40.0, -20.0, 2.0], 6, 10, 12.0)]);
        let is = lately(t.base(), 250);
        assert_eq!(is.iter().map(|r| (r.weapon, r.ago, r.amount)).collect::<Vec<_>>(), [(6, 10, 12.0), (9, 60, 4.0), (8, 120, 9.0), (5, 200, 3.0)]);
        assert_eq!(is[0].by, Some(By { place: [40.0, -20.0, 2.0], ped: true, mine: false }));
        assert_eq!((is[1].by.map(|by| by.mine), is[2].by.map(|by| by.ped), is[3].by), (Some(true), Some(false), None));
    }

    #[test]
    fn a_history_that_cannot_be_read_is_empty() {
        assert!(lately(0, 250).is_empty() && lately(with(&[]).base(), 250).is_empty() && lately(Title::new().base(), 250).is_empty());
        for (ago, amount) in [(10, f32::NAN), (10, -3.0)] {
            assert!(lately(with(&[(0, 0, [0.0; 3], 6, ago, amount)]).base(), 250).is_empty(), "{amount}");
        }
        // Eleven records.
        assert!(lately(with(&[(0, 0, [0.0; 3], 6, 10, 1.0); 11]).base(), 250).is_empty());
    }
}
