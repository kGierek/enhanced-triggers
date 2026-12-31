//! The player on foot runs into something: a wall, an object, a vehicle, another person (src/bumps.rs). This is not felt.
//!
//! The title has no sound for a wall and for most objects. For persons it has one, up to 0.1 s after the contact, and gives it to the
//! controller as well: that copy is muted ([`muted`]).

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::RING;
use super::heard::What;

/// Banks of the title's sounds of bodies that meet and of their clothes, and the time after a bump within which they belong to it (frames).
const BODIES: [u32; 6] = [13, 14, 436, 1483, 1627, 1631];
const BELONGS: u64 = 12_000;
/// Position of the last bump in the title's mix (0: none yet).
static LAST: AtomicU64 = AtomicU64::new(0);

/// Called by the script at each bump.
pub(crate) fn tell() {
    LAST.store(RING.got().max(1), Relaxed);
}

/// For level.rs, when a sound of the title begins: whether it is that of the last bump.
pub(super) fn muted(what: What) -> bool {
    let last = LAST.load(Relaxed);
    last != 0 && matches!(what, What::Bank(bank) if BODIES.contains(&bank)) && RING.got().saturating_sub(last) < BELONGS
}

#[cfg(test)]
mod tests {
    use super::super::FRAME;
    use super::*;

    #[test]
    fn the_sounds_of_bodies_are_muted_right_after_a_bump() {
        let _one = super::super::tests::one();
        LAST.store(0, Relaxed);
        let is = |bank: u32| muted(What::Bank(bank));
        assert!(!BODIES.into_iter().any(is), "no bump yet");
        tell();
        assert!(BODIES.into_iter().all(is) && !is(35));
        (0..BELONGS as usize / FRAME + 1).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
        assert!(!BODIES.into_iter().any(is));
    }
}
