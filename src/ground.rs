//! Whether a foot comes down in water: in a puddle, or at a shore. The title keeps what its picture has of puddles around the
//! player in a map of its own, and knows of each kind of ground whether it is water; both are only read here.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::loader::peek;
use crate::vh::Api;

/// The map of puddles: whether there is one, its middle, how wide it is; and its cells, 64 by 64 bytes (all of it: 255).
const PUDDLES: usize = 0x84D_B920;
const MIDDLE: usize = 0x84D_B910;
const WIDE: usize = 0x84D_B930;
const CELLS: usize = 0x84D_B974;
const SIDE: usize = 64;
/// From here on the title has a foot splash.
const PUDDLE: f32 = 0.6;

/// The kinds of ground in the title's collisions, and what each of them is: bit 9 is water.
const GROUNDS: usize = 0xA9B_33C0;
const KINDS: usize = 0x9DC_3C98;
const KINDS_ARE: usize = 0x9DC_3CA0;
const IS_WATER: u32 = 1 << 9;

/// How far the player is submerged in water, 0 to 1: (entity) -> float.
const SUBMERGED: u64 = 0xC026_17CE_B588_3C08;

/// How much of this place in a map is a puddle, between the four cells around it; None: it is not on it.
fn on_map(at: [f32; 2], middle: [f32; 2], wide: [f32; 2], cell: impl Fn(usize) -> Option<u8>) -> Option<f32> {
    let part = |i: usize| (at[i] - middle[i]) / wide[i] + 0.5;
    // The rows begin at the far end.
    let place = [part(0), 1.0 - part(1)];
    if !place.iter().all(|p| (0.0..1.0).contains(p)) {
        return None;
    }
    let place = place.map(|p| (p * SIDE as f32 - 0.5).max(0.0));
    let first = place.map(|p| p as usize);
    let [x, y] = [0, 1].map(|i| place[i] - first[i] as f32);
    let of = |dx: usize, dy: usize| Some(f32::from(cell((first[0] + dx).min(SIDE - 1) + SIDE * (first[1] + dy).min(SIDE - 1))?) / 255.0);
    let row = |dy: usize| Some(of(0, dy)? * (1.0 - x) + of(1, dy)? * x);
    Some(row(0)? * (1.0 - y) + row(1)? * y)
}

fn puddle(base: usize, at: [f32; 3]) -> Option<f32> {
    if peek::<u8>(base + PUDDLES)? != 1 {
        return None;
    }
    let (middle, wide) = (peek::<[f32; 2]>(base + MIDDLE)?, peek::<[f32; 2]>(base + WIDE)?);
    on_map([at[0], at[1]], middle, wide, |i| peek(base + CELLS + i))
}

/// Which kind of ground this one is, and what is said of that kind.
fn kind(base: usize, ground: u32) -> Option<(u32, u32)> {
    let table = peek::<usize>(base + GROUNDS)?;
    let which = ground & u32::from(peek::<u16>(table + 0x10)?);
    let [count, long] = peek::<[u32; 2]>(table + 0x18)?;
    if which >= count {
        return None;
    }
    let kind = peek::<u32>(peek::<usize>(table + 0x20)? + which as usize * long as usize + 0x40)?;
    let (list, mut of) = (peek::<usize>(base + KINDS)?, 0..usize::from(peek::<u16>(base + KINDS_ARE)?));
    // In the order of their numbers.
    while !of.is_empty() {
        let at = of.start + of.len() / 2;
        match peek::<u32>(list + 16 * at)?.cmp(&kind) {
            std::cmp::Ordering::Less => of.start = at + 1,
            std::cmp::Ordering::Greater => of.end = at,
            std::cmp::Ordering::Equal => return Some((kind, peek::<u32>(peek::<usize>(list + 16 * at + 8)? + 0x28)?)),
        }
    }
    Some((kind, 0))
}

/// Whether a foot set down here steps into water. `him`: the player.
pub(crate) fn wet(api: &Api, him: [u64; 2], at: [f32; 3]) -> bool {
    if him == [0; 2] || !at.iter().all(|x| x.is_finite()) {
        return false;
    }
    let base = crate::title::base();
    let puddle = puddle(base, at);
    let deep = if api.has(SUBMERGED) { f32::from_bits(api.ask(SUBMERGED, &him)[0] as u32) } else { 0.0 };
    let ground = crate::cover::ground(api, [at[0], at[1], at[2] + 0.6], at[2] - 0.6, him);
    let kind = ground.and_then(|(ground, _)| kind(base, ground));
    let wet = is_wet(puddle, deep, kind);
    static SAID: AtomicU64 = AtomicU64::new(u64::MAX);
    static LINES: AtomicU64 = AtomicU64::new(0);
    // Said again as the map changes by a fifth.
    let now = u64::from(wet) << 32 | puddle.map_or(9, |p| (p * 5.0) as u64);
    if SAID.swap(now, Relaxed) != now && LINES.fetch_add(1, Relaxed) < 150 {
        tracing::info!("steps: {}: puddle {puddle:.2?}, {deep:.2} in water, ground {:08x?}, kind and what it is {kind:x?}", if wet { "into water" } else { "on the ground" }, ground.map(|g| g.1));
    }
    wet
}

fn is_wet(puddle: Option<f32>, deep: f32, kind: Option<(u32, u32)>) -> bool {
    puddle.is_some_and(|p| p > PUDDLE) || deep > 0.0 || kind.is_some_and(|k| k.1 & IS_WATER != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_puddle_is_where_the_map_has_it() {
        // One wet cell: the 10th from the west, the 5th from the north. The map is 64 m wide around 100, 200.
        let cell = |i: usize| (i < SIDE * SIDE).then(|| if i == 10 + SIDE * 5 { 255 } else { 0 });
        let of = |x: f32, y: f32| on_map([x, y], [100.0, 200.0], [64.0, 64.0], cell);
        assert_eq!(of(68.0 + 10.5, 232.0 - 5.5), Some(1.0));
        assert_eq!(of(68.0 + 11.0, 232.0 - 5.5), Some(0.5));
        assert_eq!(of(68.0 + 12.5, 232.0 - 5.5), Some(0.0));
        assert_eq!((of(67.0, 200.0), of(100.0, 233.0), of(f32::NAN, 200.0)), (None, None, None));
        assert_eq!((of(68.0, 231.99), of(131.99, 168.01)), (Some(0.0), Some(0.0)), "to its very edges");
    }

    #[test]
    fn water_is_told_by_any_of_three() {
        assert!(!is_wet(None, 0.0, None) && !is_wet(Some(0.5), 0.0, Some((3, 0x800))) && !is_wet(None, f32::NAN, None));
        assert!(is_wet(Some(0.7), 0.0, None) && is_wet(None, 0.02, None) && is_wet(None, 0.0, Some((7, 0x200))));
    }
}
