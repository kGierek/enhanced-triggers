//! Diagnostic builds: compares the title's code with that of build 1.0.2.1 wherever this mod calls, patches or checks it,
//! once at the start. The layer, the loader or another mod may have changed it: in a layer's native build the title is
//! patched by the layer's library.

use crate::loader::{before_ours, peek};

/// Each place: its offset, its length, and the FNV-1a hash of its bytes. A function is divided into its start, which a
/// hook replaces, the call that this mod redirects, and the rest.
const CODE: [(usize, usize, u32); 46] = [
    (0x6D_8DA0, 16, 0xA6AD_D3FF), (0x6D_8DB0, 897, 0x18ED_6C57), (0x6D_9131, 5, 0xE00E_F876),
    (0x6D_9136, 62, 0x1473_1CB8), (0xC1_6250, 16, 0x8ED2_10D1), (0xC1_6260, 199, 0x0403_0AFB),
    (0xD1_AB40, 16, 0x91C9_320F), (0xD1_AB50, 26, 0x577D_DA03), (0xD1_AB6A, 5, 0xF416_9C79),
    (0xD1_AB6F, 36, 0x3A53_E61B), (0xD1_AC80, 16, 0x1964_ECF8), (0xD1_AC90, 82, 0xCEF0_3BD7),
    (0xD1_ACE2, 5, 0x0075_9413), (0xD1_ACE7, 802, 0x7A40_9148), (0xD1_B090, 16, 0x91B4_D65A),
    (0xD1_B0A0, 15, 0xBDAE_5B52), (0xD1_B510, 16, 0xB6AD_ED2F), (0xD1_B520, 1420, 0xDC43_95F6),
    (0x213_C320, 16, 0x8641_F3B1), (0x213_C330, 14, 0xB61E_3BE7), (0x37B_7070, 16, 0xF3B6_0ED5),
    (0x37B_7080, 7096, 0xD87E_1044), (0x37B_8C40, 16, 0xE3B5_F5A5), (0x37B_8C50, 6421, 0xE44A_7696),
    (0x37B_A565, 5, 0x9286_636E), (0x37B_A56A, 1499, 0xFCF4_085F), (0x3CC_9670, 16, 0x3EE9_0AE0),
    (0x4DC_C8F0, 16, 0xC3B5_C345), (0x4DC_C900, 269, 0x7A5F_0012), (0x4DC_CA0D, 5, 0x61C4_A36E),
    (0x4DC_CA12, 191, 0x19F5_13DA), (0x4DC_CC10, 16, 0x0990_D41D), (0x4DC_CC20, 425, 0xD1EE_4352),
    (0x4DD_7540, 16, 0x6D75_FA8B), (0x4DD_7550, 59, 0xC5C5_7EA3), (0x4DF_8430, 5, 0x9D35_F4D4),
    (0x505_6860, 16, 0x666B_0E9D), (0x505_6870, 59, 0x1433_FC06), (0x505_72A0, 16, 0x666B_0E9D),
    (0x505_72B0, 59, 0xBC19_B706), (0x514_8D00, 16, 0xA1E3_0AE4), (0x514_8D10, 42, 0x0E85_A4A1),
    (0x515_D910, 16, 0x666B_0E9D), (0x515_D920, 59, 0x6582_2B93), (0x5F4_05F0, 6, 0xB4E8_7227),
    (0x5F4_0680, 6, 0x59CB_20C8),
];

/// Up to this length the bytes at a changed place are written to the log: they are a jump or a call.
const SHORT: usize = 16;

/// Writes one line to the log. `base`: the mapped title of build 1.0.2.1.
pub(crate) fn check(base: usize) {
    if crate::haptics::measure::ON {
        tracing::info!("title: {}", report(base, &CODE));
    }
}

fn report(base: usize, code: &[(usize, usize, u32)]) -> String {
    let changed: Vec<String> = code.iter().filter_map(|&(at, len, known)| changed(base, at, len, known)).collect();
    let known = format!("{} of {} places as known", code.len() - changed.len(), code.len());
    if changed.is_empty() { known } else { format!("{known}, different: {}", changed.join(", ")) }
}

fn changed(base: usize, at: usize, len: usize, known: u32) -> Option<String> {
    let Some(is) = read(base + at, len) else { return Some(format!("{at:x} (not readable)")) };
    let bytes = || is.iter().take(8).map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
    (hash(&is) != known).then(|| if len <= SHORT { format!("{at:x} ({})", bytes()) } else { format!("{at:x} (within {len} bytes)") })
}

fn hash(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811C_9DC5, |h, &b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
}

/// The bytes at `at`, without this mod's own changes: some of its hooks are already installed. None: not all of them are
/// readable.
fn read(at: usize, len: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(len);
    while bytes.len() < len {
        let next = at + bytes.len();
        match len - bytes.len() {
            64.. => bytes.extend(peek::<[u8; 64]>(next)?),
            8.. => bytes.extend(peek::<[u8; 8]>(next)?),
            _ => bytes.push(peek::<u8>(next)?),
        }
    }
    before_ours(at, &mut bytes);
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_listed_once() {
        assert!(CODE.windows(2).all(|two| two[0].0 + two[0].1 <= two[1].0) && CODE.iter().all(|place| place.1 > 0));
        // The calls that the mod redirects.
        for call in [0x6D_9131, 0xD1_AB6A, 0xD1_ACE2, 0x37B_A565, 0x4DC_CA0D] {
            assert!(CODE.iter().any(|place| (place.0, place.1) == (call, 5)), "{call:x}");
        }
    }

    #[test]
    fn what_has_changed_is_named() {
        assert_eq!((hash(b""), hash(b"a")), (0x811C_9DC5, 0xE40C_292C));
        let mut image: Vec<u8> = (0..400).map(|i| (i * 7 + i / 16) as u8).collect();
        let places = [(0x10, 16), (0x20, 150), (0xB6, 5), (0xBB, 77)];
        let code = places.map(|(at, len)| (at, len, hash(&image[at..at + len])));
        assert_eq!(report(image.as_ptr() as usize, &code), "4 of 4 places as known");
        image[0x10..0x15].copy_from_slice(&[0xE9, 0x01, 0xAB, 0, 0xFF]);
        image[0x20 + 149] ^= 1;
        let said = report(image.as_ptr() as usize, &code);
        assert!(said.starts_with("2 of 4 places as known, different: 10 (e9 01 ab 00 ff "), "{said}");
        assert!(said.ends_with("), 20 (within 150 bytes)"), "{said}");
        // Next to it everything is as before, and nothing outside of the places counts.
        (image[0xBB + 77], image[0]) = (0, 0xEE);
        assert_eq!(report(image.as_ptr() as usize, &code), said);
        assert_eq!(report(0x10, &code[..1]), "0 of 1 places as known, different: 10 (not readable)");
    }
}
