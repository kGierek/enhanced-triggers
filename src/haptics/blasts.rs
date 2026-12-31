//! How near an explosion of the title is. The title's effect for the controller has the same level at any distance, and
//! an explosion far away would be mistaken for one that can hurt the player.
//!
//! The title keeps a list of all explosions that are active. One of its sounds that begins belongs to the nearest one in it:
//! it has its full level up to [`NEAR`][0], which is about the radius of the damage, and nothing from [`NEAR`][1] on. The
//! sounds of its later parts, such as the rumble, can begin when the explosion is no longer in the list; the level of the
//! last one applies to them for [`KEEPS`]. The list also contains fires, smoke and gas: one that is farther away does not
//! lower the later parts of a near explosion ([`AFTER`]).

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};

use super::RING;
use super::rain::RATE;
use crate::loader::peek;

/// Addresses of the active explosions (0: free), and the offset of the position (absolute, m) in an explosion.
const ACTIVE: usize = 0x764_5500;
const MANY: usize = 32;
const PLACE: usize = 0x60;
/// Entity type of vehicles.
const VEHICLES: u32 = 2;
/// Distance up to which an explosion has its full level, and from which on it has none (m).
const NEAR: [f32; 2] = [10.0, 17.0];
/// How long the level of an explosion applies to further sounds (samples).
const KEEPS: u64 = 6 * RATE as u64;
/// How long after an explosion a sound with a lower level by the list still belongs to it (samples).
const AFTER: u64 = 2 * RATE as u64;
/// From this level on, an explosion is one that the title's effect stands for (hurt.rs).
const FELT: f32 = 0.3;

/// The last level, and the position in the title's mix at which it was determined, plus 1 (0: never).
static LAST: AtomicU32 = AtomicU32::new(0);
static WHEN: AtomicU64 = AtomicU64::new(0);

/// Distance from `me` to the nearest active explosion (m). None: there is none.
fn nearest(base: usize, me: [f32; 3]) -> Option<f32> {
    let far = |at: usize| {
        let place = peek::<[f32; 3]>(at.wrapping_add(PLACE))?;
        let [x, y, z] = [0, 1, 2].map(|i| place[i] - me[i]);
        Some(x.hypot(y).hypot(z)).filter(|far| *far < 20_000.0)
    };
    peek::<[usize; MANY]>(base + ACTIVE)?.into_iter().filter(|at| *at != 0).filter_map(far).min_by(f32::total_cmp)
}

/// Level of an explosion at this distance.
fn level(far: f32) -> f32 {
    let part = ((far - NEAR[0]) / (NEAR[1] - NEAR[0])).clamp(0.0, 1.0);
    (1.0 - part) * (1.0 - part)
}

/// Level (0 to 1) of a sound of an explosion that begins now. Called on the mixer thread.
pub(super) fn gain() -> f32 {
    if crate::settings::explosions_from_afar() {
        return 1.0;
    }
    let base = crate::title::base();
    // In a vehicle its position counts: that of the ped in it need not be up to date.
    let vehicle = Some(crate::craft::vehicle()).filter(|_| crate::title::driving()).and_then(|at| crate::falls::one(at, VEHICLES));
    let me = vehicle.or_else(|| crate::falls::one(crate::ground::player_ped(base)?, crate::falls::PEOPLE)).map(|me| me.place);
    at(RING.got(), me.and_then(|me| nearest(base, me)))
}

/// Whether the explosion whose sound began last is felt.
pub(super) fn felt() -> bool {
    crate::settings::explosions_from_afar() || WHEN.load(Relaxed) == 0 || f32::from_bits(LAST.load(Relaxed)) >= FELT
}

/// The same for the position `now` in the title's mix and the distance `far`. None: no explosion is active, or the list
/// cannot be read.
fn at(now: u64, far: Option<f32>) -> f32 {
    let last = |within: u64| WHEN.load(Relaxed).checked_sub(1).filter(|then| now.saturating_sub(*then) < within).map(|_| f32::from_bits(LAST.load(Relaxed)));
    let is = match far.map(level) {
        Some(is) => match last(AFTER) {
            Some(last) if last > is => return last,
            _ => is,
        },
        // Unknown: rather one too many.
        None => return last(KEEPS).unwrap_or(1.0),
    };
    LAST.store(is.to_bits(), Relaxed);
    WHEN.store(now + 1, Relaxed);
    if super::measure::ON {
        static LINES: AtomicU32 = AtomicU32::new(0);
        if LINES.fetch_add(1, Relaxed) < 200 {
            tracing::info!("TEST explosion: {:.1} m away, level {is:.2}", far.unwrap_or_default());
        }
    }
    is
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::tests::Title;

    #[test]
    fn the_nearest_active_explosion_counts() {
        let mut t = Title::new();
        let me = [1000.0, -200.0, 12.0];
        assert_eq!(nearest(t.base(), me), None);
        for (n, place) in [(3usize, [1030.0f32, -200.0, 12.0]), (9, [1000.0, -194.0, 20.0]), (31, [1200.0, 0.0, 12.0])] {
            let of = t.lump(0x100);
            (t.put(of + PLACE, place), t.at(ACTIVE + 8 * n, of));
        }
        assert_eq!(nearest(t.base(), me), Some(10.0));
        assert_eq!(nearest(0, me), None);
    }

    #[test]
    fn it_fades_out_beyond_the_radius_of_the_damage() {
        assert_eq!([0.0, 6.0, 10.0].map(level), [1.0; 3]);
        assert!((0.2..0.4).contains(&level(13.5)) && [17.0, 40.0, 300.0].map(level) == [0.0; 3]);
        let _one = super::super::tests::one();
        WHEN.store(0, Relaxed);
        assert_eq!(at(1000, None), 1.0);
        // The rumble of one far away that is no longer active, and the next one, close by.
        assert_eq!([at(5000, Some(40.0)), at(5000 + 100_000, None), at(5000 + KEEPS, None)], [0.0, 0.0, 1.0]);
        assert_eq!([at(900_000, Some(4.0)), at(1_000_000, None)], [1.0; 2]);
        // The later parts of a near one while another one is active far away; and a sound of that one, later.
        assert_eq!([at(2_000_000, Some(4.0)), at(2_020_000, Some(35.0)), at(2_060_000, Some(35.0)), at(2_000_000 + AFTER, Some(35.0))], [1.0, 1.0, 1.0, 0.0]);
        assert!(!felt() && at(3_000_000, Some(8.0)) == 1.0 && felt());
        WHEN.store(0, Relaxed);
    }
}
