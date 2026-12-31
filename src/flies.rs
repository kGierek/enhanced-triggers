//! Glass that other peds throw and that breaks near the player. The natives used for the player's own throws (small.rs)
//! do not report those of others, but the title keeps a list of everything that has been thrown or launched and is in
//! flight. This list is only read here (loader::peek). An object that disappears at speed has broken, and generates the
//! same splinters as one of the player's own (haptics/small.rs), depending on its distance. Explosions of grenades and
//! rockets mask them.

use std::sync::Mutex;

use crate::falls::{One, Sort, THINGS, far, one};
use crate::haptics::small::Does;
use crate::loader::peek;

/// List of all objects in flight: address of the first entry, size of an entry and number of entries, a mark per entry,
/// and the bits of a mark that are set while the entry is in use. The title's other lists have the same layout
/// (passing.rs).
const LIST: usize = 0x99A_AF70;
/// Maximum number of entries accepted, and number of marks read at once.
const PLACES: usize = 256;
const AT_ONCE: usize = 8;
/// Indices in an entry, in units of 8 bytes: the address of the object (the lowest four bits are flags), and the handle
/// of its owner in the upper half.
const THING: usize = 1;
const WHOSE: usize = 5;

/// Maximum distance from the player at which an object is tracked (m).
const REACH: f32 = 25.0;
/// An object that disappears at more than this recent top speed (m/s) has broken, and the time constant with which that
/// speed decays (s). The object can be stationary for one frame before it disappears (small.rs).
const BREAKS: f32 = 4.0;
const FORGETS: f32 = 0.15;

/// Distance from the player up to which the splinters have their full level, and from which on there are none (m). The
/// range is shorter than for the player's own throws, as those of others are less relevant to the player.
const ALL: f32 = 2.0;
const NOTHING: f32 = 8.0;

/// The event for glass thrown by another ped that breaks at this distance (m). It is scaled to the distance range of
/// `Does::Breaks`, which is that of the player's own throws. None: out of range.
pub(crate) fn breaks(away: f32) -> Option<Does> {
    use crate::haptics::small::{BREAKS_ALL, BREAKS_NOTHING};
    let part = if away < ALL { 0.0 } else { (away - ALL) / (NOTHING - ALL) };
    (part < 1.0).then(|| Does::Breaks((10.0 * (BREAKS_ALL + part * (BREAKS_NOTHING - BREAKS_ALL))) as u8))
}

/// An object in flight.
struct Flying {
    of: u32,
    seen: f64,
    place: [f32; 3],
    fast: f32,
}

/// The objects in flight near the player that other peds have thrown.
struct Flies(Vec<Flying>);

/// The objects on the title's list that do not belong to `player`, the player's ped.
fn under_way(base: usize, player: u32) -> Option<Vec<One>> {
    let list = peek::<[usize; 7]>(peek::<usize>(base + LIST).filter(|at| *at != 0)?)?;
    let (first, [long, many], marks, must) = (list[0], [0, 32].map(|by| (list[1] >> by) as u32 as usize), list[5], list[6] as u32);
    if first == 0 || many > PLACES {
        return None;
    }
    let mut all = Vec::new();
    for from in (0..many).step_by(AT_ONCE) {
        let marks = peek::<[u32; AT_ONCE]>(marks.wrapping_add(4 * from))?;
        for (i, _) in marks.iter().enumerate().filter(|(i, mark)| from + i < many && **mark & must == must) {
            let is = peek::<[usize; WHOSE + 1]>(first.wrapping_add((from + i) * long))?;
            if (is[WHOSE] >> 32) as u32 != player {
                all.extend(one(is[THING] & !0xF, THINGS));
            }
        }
    }
    Some(all)
}

impl Flies {
    /// One frame, at `at` (s). `now`: the objects in flight; `me`: the player's position; `there`: whether an object
    /// still exists. Returns the distance from the player at which each broken object has disappeared (m).
    fn step(&mut self, at: f64, me: [f32; 3], now: Vec<One>, there: impl Fn(u32) -> bool) -> Vec<f32> {
        let mut broke = Vec::new();
        self.0.retain_mut(|f| {
            let Some(one) = now.iter().find(|one| one.of == f.of) else {
                // An object that sticks in something or lies on the ground still exists.
                if f.fast > BREAKS && !there(f.of) {
                    broke.push(far(f.place, me).hypot(f.place[2] - me[2]));
                }
                return false;
            };
            let took = (at - f.seen) as f32;
            if took > 0.0 {
                let pace = far(one.place, f.place).hypot(one.place[2] - f.place[2]) / took;
                (f.fast, f.seen, f.place) = (pace.max(f.fast * (-took / FORGETS).exp()), at, one.place);
            }
            true
        });
        for one in now.iter().filter(|one| far(one.place, me) < REACH) {
            if self.0.len() < 16 && self.0.iter().all(|f| f.of != one.of) {
                self.0.push(Flying { of: one.of, seen: at, place: one.place, fast: 0.0 });
            }
        }
        broke
    }
}

/// Called by the script once per frame while the player is on foot. `at`: the title's clock (s); `me`: the player.
pub(crate) fn poll(base: usize, at: f64, me: &One) -> Vec<Does> {
    static FLIES: Mutex<Flies> = Mutex::new(Flies(Vec::new()));
    let mut flies = FLIES.lock().unwrap_or_else(|e| e.into_inner());
    let Some(now) = under_way(base, me.of) else { return Vec::new() };
    if now.is_empty() && flies.0.is_empty() {
        return Vec::new();
    }
    let things = Sort::new(base, THINGS);
    let broke = flies.step(at, me.place, now, |of| things.as_ref().is_none_or(|t| t.find(of).is_some()));
    broke.iter().for_each(|away| crate::small::tell(format_args!("an object thrown by another ped is gone, {away:.1} m from the player")));
    broke.into_iter().filter_map(breaks).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::falls::tests::{Street, number};

    #[test]
    fn a_bottle_of_another_ped_breaks_beside_the_player() {
        let one = |of, place| One { of, place, made: 0 };
        let mut flies = Flies(Vec::new());
        let me = [100.0, 50.0, 1.0];
        // One object approaches at 12 m/s, is stationary for one frame and disappears 1.5 m from the player; one sticks
        // in something; and one is out of range.
        let at = |s: f64| [100.0, 61.5 - 12.0 * (s as f32).min(0.8333), 1.0];
        let mut broke = Vec::new();
        for n in 0..60 {
            let s = f64::from(n) / 30.0;
            let mut now = Vec::new();
            if s < 0.87 {
                now.push(one(7, at(s)));
            }
            if s < 0.5 {
                now.extend([one(8, at(s)), one(9, [140.0, 50.0 + 12.0 * s as f32, 1.0])]);
            }
            broke.extend(flies.step(s, me, now, |of| of == 8).into_iter().map(|away| (n, away)));
        }
        assert!(matches!(broke[..], [(27, away)] if (1.3..1.7).contains(&away)), "{broke:?}");
        // An object at rest that is removed has not broken.
        let mut flies = Flies(Vec::new());
        assert!((0..30).all(|n| flies.step(f64::from(n) / 30.0, me, if n < 20 { vec![one(3, [101.0, 50.0, 0.0])] } else { vec![] }, |_| false).is_empty()));
    }

    #[test]
    fn the_nearer_it_breaks_the_stronger_it_is() {
        let far = |away: f32| breaks(away).map(|d| if let Does::Breaks(far) = d { far } else { 0 });
        assert_eq!([0.0, 2.0, 5.0, 8.0, 30.0, f32::NAN].map(far), [Some(30), Some(30), Some(115), None, None, None]);
    }

    /// A simulated list with three entries: an object of the player, one of another ped, and one in an unused entry.
    #[test]
    fn what_is_under_way_is_read_from_the_titles_list() {
        let mut street = Street::new();
        let base = street.title.base();
        assert!(under_way(base, 1).is_none(), "there is no list");
        let (list, places, marks) = (street.title.lump(0x40), street.title.lump(0x240 * 10), street.title.lump(4 * 16));
        street.title.at(LIST, list);
        street.title.put(list, [places, 0x240 | 10 << 32, 0, 0, 0, marks, 0x10_0000]);
        for (place, thing, whose, taken) in [(2usize, 4, 1u32, true), (3, 5, 2, true), (9, 6, 2, false)] {
            street.title.put(places + 0x240 * place + 8 * THING, street.at(THINGS, thing) | 0x5);
            street.title.put(places + 0x240 * place + 8 * WHOSE + 4, whose);
            street.title.put(marks + 4 * place, if taken { 0x10_0003u32 } else { 3 });
        }
        street.stands(street.at(THINGS, 5), [3.0, 4.0, 1.0]);
        let all = under_way(base, 1).unwrap();
        assert!(all.len() == 1 && all[0].of == number(THINGS, 5) && all[0].place[2] == 13.0, "{all:?}");
        assert_eq!(under_way(base, 2).unwrap()[0].of, number(THINGS, 4));
        // Too many entries, and an invalid address.
        street.title.put(list + 0xC, 1000u32);
        assert!(under_way(base, 1).is_none());
        street.title.put(list + 0xC, 10u32);
        street.title.put(list + 0x28, 0x7FFF_FFFF_0000usize);
        assert!(under_way(base, 1).is_none() && under_way(0, 1).is_none());
    }
}
